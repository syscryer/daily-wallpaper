use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::config::{
    AppConfig, AppState, MultiMonitorMode, SortOrder, SourceCategory, SourceMode, WallpaperEntry,
    effective_images_dir, ensure_dirs_for, save_state, today_string,
};
use crate::net::{
    RemoteWallpaper, download_image_atomic, download_image_atomic_with_headers,
    download_thumb_atomic_with_headers, download_thumb_resized_atomic, fetch_bing_list,
    fetch_himawari_earth, fetch_nasa_list, fetch_netbian_list, fetch_palace_museum_list,
    fetch_spotlight_list, fetch_unsplash_list, fetch_wallhaven_list, fetch_wikimedia_list,
    is_valid_image, prune_old_images, resolve_dpm_full_url, resolve_netbian_full_url,
};
use crate::wallpaper;

#[derive(Debug, Clone)]
pub struct UpdateOutcome {
    pub state: AppState,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct PreviewOutcome {
    pub state: AppState,
    pub entry: WallpaperEntry,
    pub message: String,
}

fn remote_to_entry(r: &RemoteWallpaper) -> WallpaperEntry {
    let path_str = r.file_path.to_string_lossy().to_string();
    let thumb_str = if r.thumb_path.as_os_str().is_empty() {
        String::new()
    } else {
        r.thumb_path.to_string_lossy().to_string()
    };
    WallpaperEntry {
        id: path_str.clone(),
        source: r.source.clone(),
        title: r.title.clone(),
        copyright: r.copyright.clone(),
        detail_url: r.detail_url.clone(),
        image_url: r.image_url.clone(),
        thumb_url: r.thumb_url.clone(),
        file_path: path_str,
        thumb_path: thumb_str,
        width: r.width,
        height: r.height,
        date: r.date.clone(),
    }
}

fn record_entry(state: &mut AppState, entry: &WallpaperEntry) {
    state.history.retain(|e| e.file_path != entry.file_path);
    state.history.insert(0, entry.clone());
    if state.history.len() > 60 {
        state.history.truncate(60);
    }
}

fn download_remote_or_entry(
    image_url: &str,
    detail_url: &str,
    thumb_url: &str,
    dest: &Path,
) -> Result<(), String> {
    if image_url.starts_with("himawari://") {
        if dest.is_file() {
            Ok(())
        } else {
            Err("实时地球缓存已被清理，请重新拉取".to_string())
        }
    } else if image_url.starts_with("dpm://") {
        let resolved = resolve_dpm_full_url(detail_url, thumb_url)?;
        download_image_atomic_with_headers(
            &resolved,
            dest,
            Some("Referer: https://www.dpm.org.cn/\r\n"),
        )
    } else if image_url.starts_with("netbian://") {
        let resolved = resolve_netbian_full_url(detail_url, thumb_url)?;
        download_image_atomic_with_headers(
            &resolved,
            dest,
            Some("Referer: https://pic.netbian.com/\r\n"),
        )
    } else {
        if image_url.is_empty() {
            return Err("壁纸下载地址为空".to_string());
        }
        download_image_atomic(image_url, dest)
    }
}

fn thumb_referer_for(url: &str) -> Option<&'static str> {
    if url.contains("pic.netbian.com") {
        Some("Referer: https://pic.netbian.com/\r\n")
    } else if url.contains("dpm.org.cn") {
        Some("Referer: https://www.dpm.org.cn/\r\n")
    } else {
        None
    }
}

fn fetch_candidates(
    cfg: &AppConfig,
    dir: &Path,
    mode: SourceMode,
    sort: SortOrder,
    category: SourceCategory,
    page: u32,
    count: usize,
) -> Result<Vec<RemoteWallpaper>, String> {
    match mode {
        SourceMode::Bing => fetch_bing_list(dir)
            .or_else(|_| fetch_spotlight_list(dir, count.max(6))),
        SourceMode::Spotlight => fetch_spotlight_list(dir, count.max(8))
            .or_else(|_| fetch_bing_list(dir)),
        SourceMode::Nasa => fetch_nasa_list(dir, category, page),
        SourceMode::Himawari => fetch_himawari_earth(dir),
        SourceMode::Wallhaven => fetch_wallhaven_list(dir, sort, category, page),
        SourceMode::Unsplash => fetch_unsplash_list(dir, page),
        SourceMode::Netbian => fetch_netbian_list(dir, category, page),
        SourceMode::PalaceMuseum => fetch_palace_museum_list(dir, page),
        SourceMode::Wikimedia => fetch_wikimedia_list(dir, page),
        SourceMode::Mixed => {
            let candidates = [
                SourceMode::Spotlight,
                SourceMode::Bing,
                SourceMode::Wallhaven,
                SourceMode::Unsplash,
                SourceMode::PalaceMuseum,
                SourceMode::Nasa,
            ];
            let active: Vec<SourceMode> = candidates
                .into_iter()
                .filter(|&m| cfg.is_source_enabled(m))
                .collect();
            let lists: Vec<Vec<RemoteWallpaper>> = std::thread::scope(|s| {
                let handles: Vec<_> = active
                    .iter()
                    .map(|&m| {
                        s.spawn(move || match m {
                            SourceMode::Spotlight => fetch_spotlight_list(dir, 6).unwrap_or_default(),
                            SourceMode::Bing => fetch_bing_list(dir).unwrap_or_default(),
                            SourceMode::Wallhaven => {
                                fetch_wallhaven_list(dir, sort, category, page).unwrap_or_default()
                            }
                            SourceMode::Unsplash => fetch_unsplash_list(dir, page).unwrap_or_default(),
                            SourceMode::PalaceMuseum => {
                                fetch_palace_museum_list(dir, page).unwrap_or_default()
                            }
                            SourceMode::Nasa => {
                                fetch_nasa_list(dir, category, page).unwrap_or_default()
                            }
                            _ => Vec::new(),
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_default())
                    .collect()
            });
            let max_len = lists.iter().map(Vec::len).max().unwrap_or(0);
            let mut out = Vec::new();
            for i in 0..max_len {
                for list in &lists {
                    if let Some(x) = list.get(i) {
                        out.push(x.clone());
                    }
                }
            }
            if out.is_empty() {
                return Err("所有已启用的在线图源均不可用".to_string());
            }
            Ok(out)
        }
    }
}

pub fn fetch_gallery_meta(
    cfg: &AppConfig,
    source: SourceMode,
    sort: SortOrder,
    category: SourceCategory,
    page: u32,
    disliked: &[String],
) -> Result<Vec<WallpaperEntry>, String> {
    ensure_dirs_for(cfg)?;
    let img_dir = effective_images_dir(cfg);
    let mut candidates = fetch_candidates(cfg, &img_dir, source, sort, category, page, 16)?;
    candidates.retain(|r| {
        let p = r.file_path.to_string_lossy();
        !disliked
            .iter()
            .any(|d| (!r.image_url.is_empty() && d == &r.image_url) || d == p.as_ref())
    });

    // Limit to 24 items per waterfall batch for fast loading and low memory.
    candidates.truncate(24);
    Ok(candidates.iter().map(remote_to_entry).collect())
}

pub fn download_entry_thumb(entry: &WallpaperEntry) -> bool {
    if entry.thumb_path.is_empty() || entry.thumb_url.is_empty() {
        return false;
    }
    let tp = Path::new(&entry.thumb_path);
    if tp.is_file() {
        return false;
    }
    if entry.source == "Spotlight" {
        download_thumb_resized_atomic(&entry.thumb_url, tp, 640, 360).is_ok()
    } else {
        download_thumb_atomic_with_headers(
            &entry.thumb_url,
            tp,
            thumb_referer_for(&entry.thumb_url),
        )
        .is_ok()
    }
}

pub fn ensure_full_image(entry: &WallpaperEntry) -> Result<PathBuf, String> {
    let dest = PathBuf::from(&entry.file_path);
    if is_valid_image(&dest) {
        return Ok(dest);
    }
    download_remote_or_entry(&entry.image_url, &entry.detail_url, &entry.thumb_url, &dest)?;
    Ok(dest)
}

fn ensure_distinct_downloads(
    candidates: &[RemoteWallpaper],
    start_idx: usize,
    needed: usize,
) -> Result<(Vec<RemoteWallpaper>, usize), String> {
    let mut picked = Vec::new();
    let total = candidates.len();
    let mut last_idx = start_idx % total;
    let mut last_err = String::new();

    for offset in 0..total {
        if picked.len() >= needed {
            break;
        }
        let idx = (start_idx + offset) % total;
        let item = &candidates[idx];
        let dl = download_remote_or_entry(
            &item.image_url,
            &item.detail_url,
            &item.thumb_url,
            &item.file_path,
        );
        match dl {
            Ok(()) => {
                if !item.thumb_url.is_empty() && !item.thumb_path.as_os_str().is_empty() {
                    if item.source == "Spotlight" {
                        let _ = download_thumb_resized_atomic(
                            &item.thumb_url,
                            &item.thumb_path,
                            640,
                            360,
                        );
                    } else {
                        let hdrs = thumb_referer_for(&item.thumb_url);
                        let _ = download_thumb_atomic_with_headers(
                            &item.thumb_url,
                            &item.thumb_path,
                            hdrs,
                        );
                    }
                }
                picked.push(item.clone());
                last_idx = idx;
            }
            Err(e) => {
                last_err = e;
            }
        }
    }
    if picked.is_empty() {
        return Err(if last_err.is_empty() {
            "下载壁纸失败".to_string()
        } else {
            last_err
        });
    }
    Ok((picked, last_idx))
}

pub fn update_daily(
    cfg: &AppConfig,
    mut state: AppState,
    force: bool,
) -> Result<UpdateOutcome, String> {
    ensure_dirs_for(cfg)?;
    let img_dir = effective_images_dir(cfg);
    let today = today_string();
    let monitor_count = wallpaper::list_monitors().len().max(1);
    let needed = if cfg.multi_monitor == MultiMonitorMode::PerMonitor {
        monitor_count
    } else {
        1
    };

    let desktop_ok = !force
        && state.last_date == today
        && state.active_paths.len() >= needed
        && state
            .active_paths
            .iter()
            .take(needed)
            .all(|p| is_valid_image(Path::new(p)));

    let lock_ok = !cfg.lock_auto || (!force && state.last_lock_date == today);

    if desktop_ok && lock_ok {
        return Ok(UpdateOutcome {
            state,
            message: "今日壁纸已是最新".to_string(),
        });
    }

    let mut msg = "今日壁纸已是最新".to_string();

    if !desktop_ok {
        let mut candidates = fetch_candidates(
            cfg,
            &img_dir,
            cfg.source,
            cfg.sort_order,
            cfg.category,
            1,
            needed + 4,
        )?;
        candidates.retain(|r| {
            !state.is_disliked(&r.image_url, &r.file_path.to_string_lossy())
        });
        if candidates.is_empty() {
            return Err("没有可用的未屏蔽壁纸".to_string());
        }
        let (picked, last_idx) = ensure_distinct_downloads(&candidates, 0, needed)?;
        let paths: Vec<PathBuf> = picked.iter().map(|r| r.file_path.clone()).collect();

        if cfg.multi_monitor == MultiMonitorMode::PerMonitor {
            wallpaper::apply_per_monitor_wallpapers(&paths)?;
        } else {
            wallpaper::apply_same_wallpaper(&paths[0])?;
        }

        let mut active_paths = Vec::new();
        for item in picked.iter().rev() {
            let entry = remote_to_entry(item);
            record_entry(&mut state, &entry);
        }
        for item in &picked {
            active_paths.push(item.file_path.to_string_lossy().to_string());
        }
        let primary = remote_to_entry(&picked[0]);
        msg = format!("已更新：{}", primary.title);
        state.last_date = today.clone();
        state.bing_idx = last_idx;
        state.active_paths = active_paths;
        state.current_entry = Some(primary);
    }

    if !lock_ok {
        let lock_cands = fetch_candidates(
            cfg,
            &img_dir,
            cfg.lock_source,
            cfg.sort_order,
            cfg.category,
            1,
            6,
        );
        if let Ok(mut list) = lock_cands {
            list.retain(|r| !state.is_disliked(&r.image_url, &r.file_path.to_string_lossy()));
            if let Ok((picked, _)) = ensure_distinct_downloads(&list, 0, 1) {
                if wallpaper::set_lock_screen(&picked[0].file_path).is_ok() {
                    let entry = remote_to_entry(&picked[0]);
                    record_entry(&mut state, &entry);
                    state.active_lock_path = entry.file_path;
                    state.last_lock_date = today;
                }
            }
        }
    }

    save_state(&state)?;
    prune_old_images(&img_dir, cfg.retention_days, &state.protected_paths());

    Ok(UpdateOutcome { state, message: msg })
}

pub fn switch_next(cfg: &AppConfig, mut state: AppState) -> Result<UpdateOutcome, String> {
    ensure_dirs_for(cfg)?;
    let img_dir = effective_images_dir(cfg);
    let monitor_count = wallpaper::list_monitors().len().max(1);
    let needed = if cfg.multi_monitor == MultiMonitorMode::PerMonitor {
        monitor_count
    } else {
        1
    };

    let mut candidates = fetch_candidates(
        cfg,
        &img_dir,
        cfg.source,
        cfg.sort_order,
        cfg.category,
        1,
        needed + 6,
    )?;
    candidates.retain(|r| !state.is_disliked(&r.image_url, &r.file_path.to_string_lossy()));
    if candidates.is_empty() {
        return Err("没有可用的壁纸".to_string());
    }
    let start_idx = (state.bing_idx + 1) % candidates.len();
    let (picked, last_idx) = ensure_distinct_downloads(&candidates, start_idx, needed)?;
    let paths: Vec<PathBuf> = picked.iter().map(|r| r.file_path.clone()).collect();

    if cfg.multi_monitor == MultiMonitorMode::PerMonitor {
        wallpaper::apply_per_monitor_wallpapers(&paths)?;
    } else {
        wallpaper::apply_same_wallpaper(&paths[0])?;
    }

    for item in picked.iter().rev() {
        let entry = remote_to_entry(item);
        record_entry(&mut state, &entry);
    }
    let active_paths: Vec<String> = picked
        .iter()
        .map(|i| i.file_path.to_string_lossy().to_string())
        .collect();
    let primary = remote_to_entry(&picked[0]);
    let title = primary.title.clone();
    state.last_date = today_string();
    state.bing_idx = last_idx;
    state.active_paths = active_paths;
    state.current_entry = Some(primary);
    save_state(&state)?;
    prune_old_images(&img_dir, cfg.retention_days, &state.protected_paths());

    Ok(UpdateOutcome {
        state,
        message: format!("已切换：{title}"),
    })
}

pub fn fetch_preview_next(
    cfg: &AppConfig,
    mut state: AppState,
) -> Result<PreviewOutcome, String> {
    ensure_dirs_for(cfg)?;
    let img_dir = effective_images_dir(cfg);
    let mut candidates = fetch_candidates(
        cfg,
        &img_dir,
        cfg.source,
        cfg.sort_order,
        cfg.category,
        1,
        8,
    )?;
    candidates.retain(|r| !state.is_disliked(&r.image_url, &r.file_path.to_string_lossy()));
    if candidates.is_empty() {
        return Err("当前图源没有可用的未屏蔽壁纸".to_string());
    }
    let existing_paths: HashSet<String> = state
        .history
        .iter()
        .map(|e| e.file_path.to_ascii_lowercase())
        .collect();

    let mut chosen_idx = None;
    for offset in 0..candidates.len() {
        let idx = (state.bing_idx + 1 + offset) % candidates.len();
        let key = candidates[idx].file_path.to_string_lossy().to_ascii_lowercase();
        if !existing_paths.contains(&key) {
            chosen_idx = Some(idx);
            break;
        }
    }
    let start_idx = chosen_idx.unwrap_or_else(|| (state.bing_idx + 1) % candidates.len());
    let (picked, last_idx) = ensure_distinct_downloads(&candidates, start_idx, 1)?;
    let entry = remote_to_entry(&picked[0]);
    let title = entry.title.clone();

    record_entry(&mut state, &entry);
    state.bing_idx = last_idx;
    save_state(&state)?;
    prune_old_images(&img_dir, cfg.retention_days, &state.protected_paths());

    Ok(PreviewOutcome {
        state,
        entry,
        message: format!("已加载预览：{title}"),
    })
}

pub fn open_entry_in_preview(
    mut state: AppState,
    entry: WallpaperEntry,
) -> Result<PreviewOutcome, String> {
    ensure_full_image(&entry)?;
    record_entry(&mut state, &entry);
    save_state(&state)?;
    let title = entry.title.clone();
    Ok(PreviewOutcome {
        state,
        entry,
        message: format!("预览：{title}"),
    })
}

pub fn apply_lock_screen_entry(
    mut state: AppState,
    entry: WallpaperEntry,
) -> Result<UpdateOutcome, String> {
    let path = ensure_full_image(&entry)?;
    wallpaper::set_lock_screen(&path)?;
    let title = entry.title.clone();
    state.active_lock_path = entry.file_path.clone();
    state.last_lock_date = today_string();
    record_entry(&mut state, &entry);
    save_state(&state)?;

    Ok(UpdateOutcome {
        state,
        message: format!("已设为锁屏界面：{title}"),
    })
}

pub fn apply_all_monitors(
    _cfg: &AppConfig,
    mut state: AppState,
    entry: WallpaperEntry,
) -> Result<UpdateOutcome, String> {
    let path = ensure_full_image(&entry)?;
    wallpaper::apply_same_wallpaper(&path)?;
    let title = entry.title.clone();
    state.active_paths = vec![entry.file_path.clone()];
    state.current_entry = Some(entry.clone());
    record_entry(&mut state, &entry);
    save_state(&state)?;

    Ok(UpdateOutcome {
        state,
        message: format!("已设为所有屏幕背景：{title}"),
    })
}

pub fn apply_history_entry(
    cfg: &AppConfig,
    mut state: AppState,
    entry: WallpaperEntry,
    monitor_slot: usize,
) -> Result<UpdateOutcome, String> {
    let path = ensure_full_image(&entry)?;

    if cfg.multi_monitor == MultiMonitorMode::PerMonitor {
        let mon_count = wallpaper::list_monitors().len().max(1);
        let mut paths: Vec<PathBuf> = state
            .active_paths
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        while paths.len() < mon_count {
            paths.push(path.clone());
        }
        let slot = monitor_slot.min(paths.len() - 1);
        paths[slot] = path;
        wallpaper::apply_per_monitor_wallpapers(&paths)?;
        state.active_paths = paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
    } else {
        wallpaper::apply_same_wallpaper(&path)?;
        state.active_paths = vec![entry.file_path.clone()];
    }

    let title = entry.title.clone();
    state.current_entry = Some(entry.clone());
    record_entry(&mut state, &entry);
    save_state(&state)?;

    Ok(UpdateOutcome {
        state,
        message: format!("已设为桌面背景：{title}"),
    })
}

pub fn reapply_for_monitor_mode(
    cfg: &AppConfig,
    mut state: AppState,
) -> Result<UpdateOutcome, String> {
    let mon_count = wallpaper::list_monitors().len().max(1);
    if cfg.multi_monitor == MultiMonitorMode::PerMonitor && mon_count > 1 {
        let mut paths: Vec<PathBuf> = Vec::new();
        for p in &state.active_paths {
            let pb = PathBuf::from(p);
            if pb.is_file() && !paths.contains(&pb) {
                paths.push(pb);
            }
        }
        for e in &state.history {
            if paths.len() >= mon_count {
                break;
            }
            let pb = PathBuf::from(&e.file_path);
            if pb.is_file() && !paths.contains(&pb) {
                paths.push(pb);
            }
        }
        if paths.len() >= mon_count {
            wallpaper::apply_per_monitor_wallpapers(&paths)?;
            state.active_paths = paths
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
            save_state(&state)?;
            return Ok(UpdateOutcome {
                state,
                message: format!("已启用各屏独立壁纸 ({mon_count} 屏)"),
            });
        }
        return switch_next(cfg, state);
    }

    let first = state
        .active_paths
        .first()
        .or_else(|| state.current_entry.as_ref().map(|e| &e.file_path))
        .cloned();
    if let Some(p) = first {
        let pb = PathBuf::from(&p);
        if pb.is_file() {
            wallpaper::apply_same_wallpaper(&pb)?;
            state.active_paths = vec![p];
            save_state(&state)?;
            return Ok(UpdateOutcome {
                state,
                message: "已同步所有屏幕壁纸".to_string(),
            });
        }
    }
    update_daily(cfg, state, true)
}

pub fn switch_storage_dir(
    _cfg: &AppConfig,
    mut state: AppState,
    new_dir: &Path,
) -> Result<UpdateOutcome, String> {
    std::fs::create_dir_all(new_dir).map_err(|e| format!("创建目录失败: {e}"))?;
    let mut added = 0usize;
    if let Ok(read_dir) = std::fs::read_dir(new_dir) {
        let existing: HashSet<String> = state
            .history
            .iter()
            .map(|e| e.file_path.to_ascii_lowercase())
            .collect();
        for dir_entry in read_dir.flatten() {
            let path = dir_entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
                continue;
            }
            let path_str = path.to_string_lossy().to_string();
            if existing.contains(&path_str.to_ascii_lowercase()) {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("本地壁纸")
                .to_string();
            let entry = WallpaperEntry {
                id: path_str.clone(),
                source: if stem.starts_with("spotlight_") {
                    "Spotlight".to_string()
                } else if stem.starts_with("wallhaven_") {
                    "Wallhaven".to_string()
                } else if stem.starts_with("unsplash_") {
                    "Unsplash".to_string()
                } else if stem.starts_with("nasa_") {
                    "NASA".to_string()
                } else if stem.starts_with("himawari_") {
                    "Himawari".to_string()
                } else if stem.starts_with("dpm_") {
                    "PalaceMuseum".to_string()
                } else if stem.starts_with("netbian_") {
                    "Netbian".to_string()
                } else if stem.starts_with("wiki_") {
                    "Wikimedia".to_string()
                } else {
                    "Bing".to_string()
                },
                title: stem,
                copyright: String::new(),
                detail_url: String::new(),
                image_url: String::new(),
                thumb_url: String::new(),
                file_path: path_str,
                thumb_path: String::new(),
                width: 0,
                height: 0,
                date: today_string(),
            };
            record_entry(&mut state, &entry);
            added += 1;
        }
    }
    save_state(&state)?;
    let msg = if added > 0 {
        format!("保存位置已更新，并导入 {added} 张本地图片")
    } else {
        format!("保存位置已更新：{}", new_dir.display())
    };
    Ok(UpdateOutcome {
        state,
        message: msg,
    })
}
