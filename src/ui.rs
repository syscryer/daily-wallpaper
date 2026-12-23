use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    BoxShadow, Context, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ObjectFit, ParentElement, Pixels, Point, Render,
    ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, StyledImage,
    Window, WindowControlArea, div, hsla, img, point, px, rgb, rgba,
};

use crate::config::{
    AppConfig, AppState, MultiMonitorMode, PreviewFit, ProxyMode, SortOrder, SourceCategory,
    SourceMode, WallpaperEntry, cache_stats, clear_thumbs_cache, clear_unused_cache, data_dir,
    default_images_dir, effective_images_dir, save_config, save_state, thumbs_dir,
};
use crate::net::{fetch_hitokoto, set_proxy_mode};
use crate::service;
use crate::theme::{ThemeMode, ThemePalette};
use crate::tray;
use crate::wallpaper;

#[cfg(target_os = "windows")]
const UI_FONT: &str = "Microsoft YaHei UI";
#[cfg(target_os = "macos")]
const UI_FONT: &str = "PingFang SC";
#[cfg(all(unix, not(target_os = "macos")))]
const UI_FONT: &str = "Noto Sans CJK SC";

#[cfg(target_os = "macos")]
const SHORTCUT_DESKTOP: &str = "⌘B";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_DESKTOP: &str = "Ctrl+B";

#[cfg(target_os = "macos")]
const SHORTCUT_LOCK: &str = "⌘L";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_LOCK: &str = "Ctrl+L";

#[cfg(target_os = "macos")]
const SHORTCUT_FAV: &str = "⌘S";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_FAV: &str = "Ctrl+S";

#[cfg(target_os = "macos")]
const SHORTCUT_DISLIKE: &str = "⌫";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_DISLIKE: &str = "Backspace";

#[cfg(target_os = "macos")]
const SHORTCUT_SETTINGS: &str = "⌘,";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_SETTINGS: &str = "Ctrl+,";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivePage {
    Preview,
    Waterfall,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GalleryFilter {
    Online(SourceMode),
    LocalLibrary,
    Favorites,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Display,
    Sources,
    Storage,
    About,
}

pub struct SharedCore {
    pub config: AppConfig,
    pub state: AppState,
    pub monitor_count: usize,
}

pub struct WallpaperView {
    core: Arc<Mutex<SharedCore>>,
    config: AppConfig,
    state: AppState,
    monitor_count: usize,
    selected_monitor: usize,
    sidebar_collapsed: bool,
    active_page: ActivePage,
    settings_tab: SettingsTab,
    gallery_filter: GalleryFilter,
    gallery_items: Vec<WallpaperEntry>,
    gallery_page: u32,
    gallery_loading: bool,
    gallery_exhausted: bool,
    gallery_gen: Arc<AtomicU64>,
    thumbs_pending: usize,
    wf_scroll_handle: ScrollHandle,
    last_auto_load: Option<Instant>,
    hitokoto: String,
    cache_count: usize,
    cache_bytes: u64,
    thumb_count: usize,
    thumb_bytes: u64,
    preview_file: Option<String>,
    context_menu: Option<Point<Pixels>>,
    last_scroll: Option<Instant>,
    busy: bool,
    status: String,
    status_is_error: bool,
    focus_handle: FocusHandle,
}

impl Focusable for WallpaperView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WallpaperView {
    pub fn new(
        core: Arc<Mutex<SharedCore>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (config, state, monitor_count) = {
            let guard = core.lock().unwrap_or_else(|e| e.into_inner());
            (guard.config.clone(), guard.state.clone(), guard.monitor_count)
        };
        let (cache_count, cache_bytes) = cache_stats(&effective_images_dir(&config));
        let (thumb_count, thumb_bytes) = cache_stats(&thumbs_dir());
        let preview_file = state
            .active_paths
            .first()
            .cloned()
            .or_else(|| state.current_entry.as_ref().map(|e| e.file_path.clone()))
            .or_else(|| state.history.first().map(|e| e.file_path.clone()));
        let status = if preview_file.is_some() {
            "滚轮切图 · 右键菜单 · G 切换瀑布流".to_string()
        } else {
            "正在准备首次壁纸…".to_string()
        };
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let view = Self {
            core,
            config,
            state,
            monitor_count,
            selected_monitor: 0,
            sidebar_collapsed: false,
            active_page: ActivePage::Preview,
            settings_tab: SettingsTab::General,
            gallery_filter: GalleryFilter::Online(SourceMode::Bing),
            gallery_items: Vec::new(),
            gallery_page: 1,
            gallery_loading: false,
            gallery_exhausted: false,
            gallery_gen: Arc::new(AtomicU64::new(0)),
            thumbs_pending: 0,
            wf_scroll_handle: ScrollHandle::new(),
            last_auto_load: None,
            hitokoto: "我有所念人，隔在远远乡。".to_string(),
            cache_count,
            cache_bytes,
            thumb_count,
            thumb_bytes,
            preview_file,
            context_menu: None,
            last_scroll: None,
            busy: false,
            status,
            status_is_error: false,
            focus_handle,
        };

        // Fetch fresh Hitokoto quote asynchronously on window open.
        cx.spawn(async move |this, cx| {
            let quote = cx
                .background_executor()
                .spawn(async move { fetch_hitokoto() })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.hitokoto = quote;
                cx.notify();
            });
        })
        .detach();

        view
    }

    fn palette(&self) -> ThemePalette {
        ThemePalette::for_mode(self.config.theme)
    }

    fn refresh_cache_stats(&mut self) {
        let (count, bytes) = cache_stats(&effective_images_dir(&self.config));
        self.cache_count = count;
        self.cache_bytes = bytes;
        let (tc, tb) = cache_stats(&thumbs_dir());
        self.thumb_count = tc;
        self.thumb_bytes = tb;
    }

    fn refresh_hitokoto(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let quote = cx
                .background_executor()
                .spawn(async move { fetch_hitokoto() })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.hitokoto = quote;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sync_from_core(&mut self, status: Option<(String, bool)>, cx: &mut Context<Self>) {
        let (config, state, monitor_count) = {
            let guard = self.core.lock().unwrap_or_else(|e| e.into_inner());
            (guard.config.clone(), guard.state.clone(), guard.monitor_count)
        };
        self.config = config;
        self.state = state;
        self.monitor_count = monitor_count;
        self.refresh_cache_stats();
        if self
            .preview_file
            .as_ref()
            .is_none_or(|p| !PathBuf::from(p).is_file())
        {
            self.preview_file = self
                .state
                .active_paths
                .first()
                .cloned()
                .or_else(|| self.state.history.first().map(|e| e.file_path.clone()));
        }
        if let Some((msg, is_err)) = status {
            self.status = msg;
            self.status_is_error = is_err;
        }
        cx.notify();
    }

    fn persist_config(&self) {
        if let Ok(mut guard) = self.core.lock() {
            guard.config = self.config.clone();
        }
        let _ = save_config(&self.config);
    }

    fn persist_state(&self) {
        if let Ok(mut guard) = self.core.lock() {
            guard.state = self.state.clone();
        }
        let _ = save_state(&self.state);
    }

    fn run_bg_task<F>(&mut self, start_msg: &str, cx: &mut Context<Self>, job: F)
    where
        F: FnOnce(AppConfig, AppState) -> Result<service::UpdateOutcome, String> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = start_msg.to_string();
        self.status_is_error = false;
        cx.notify();

        let cfg = self.config.clone();
        let st = self.state.clone();
        let core = Arc::clone(&self.core);

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { job(cfg, st) })
                .await;

            if let Ok(outcome) = &result {
                if let Ok(mut guard) = core.lock() {
                    guard.state = outcome.state.clone();
                }
                if let Some(entry) = &outcome.state.current_entry {
                    tray::update_tooltip(&format!("每日壁纸 · {}", entry.title));
                }
            }

            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(outcome) => {
                        view.state = outcome.state;
                        view.status = outcome.message;
                        view.status_is_error = false;
                        view.refresh_cache_stats();
                        if view.selected_monitor >= view.monitor_count.max(1) {
                            view.selected_monitor = 0;
                        }
                        if view
                            .preview_file
                            .as_ref()
                            .is_none_or(|p| !PathBuf::from(p).is_file())
                        {
                            view.preview_file = view.state.active_paths.first().cloned();
                        }
                    }
                    Err(err) => {
                        view.status = err;
                        view.status_is_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_gallery(&mut self, filter: GalleryFilter, reset: bool, cx: &mut Context<Self>) {
        self.gallery_filter = filter;
        self.active_page = ActivePage::Waterfall;
        self.context_menu = None;

        match filter {
            GalleryFilter::LocalLibrary => {
                self.gallery_gen.fetch_add(1, Ordering::Relaxed);
                self.gallery_loading = false;
                self.gallery_exhausted = false;
                self.thumbs_pending = 0;
                self.wf_scroll_handle.set_offset(point(px(0.0), px(0.0)));
                self.gallery_items = self.state.history.clone();
                self.status = format!("本地图库：共 {} 张壁纸", self.gallery_items.len());
                self.status_is_error = false;
                cx.notify();
                return;
            }
            GalleryFilter::Favorites => {
                self.gallery_gen.fetch_add(1, Ordering::Relaxed);
                self.gallery_loading = false;
                self.gallery_exhausted = false;
                self.thumbs_pending = 0;
                self.wf_scroll_handle.set_offset(point(px(0.0), px(0.0)));
                self.gallery_items = self.state.favorites.clone();
                self.status = format!("我的收藏：共 {} 张壁纸", self.gallery_items.len());
                self.status_is_error = false;
                cx.notify();
                return;
            }
            GalleryFilter::Online(src) => {
                if !reset && self.gallery_loading {
                    return;
                }
                let req_gen = self.gallery_gen.fetch_add(1, Ordering::Relaxed) + 1;
                if reset {
                    self.gallery_page = 1;
                    self.gallery_items.clear();
                    self.gallery_exhausted = false;
                    self.last_auto_load = None;
                    self.thumbs_pending = 0;
                    self.wf_scroll_handle.set_offset(point(px(0.0), px(0.0)));
                } else {
                    self.gallery_page += 1;
                    self.last_auto_load = Some(Instant::now());
                }
                let page = self.gallery_page;
                let cfg = self.config.clone();
                let sort = cfg.sort_order;
                let cat = cfg.category;
                let disliked = self.state.disliked.clone();
                let gen_arc = Arc::clone(&self.gallery_gen);
                self.gallery_loading = true;
                self.status = format!("正在加载 {} 第 {page} 页…", src.label());
                self.status_is_error = false;
                cx.notify();

                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            service::fetch_gallery_meta(&cfg, src, sort, cat, page, &disliked)
                        })
                        .await;

                    let mut missing: Vec<WallpaperEntry> = Vec::new();
                    let mut stale = false;
                    let _ = this.update(cx, |view, cx| {
                        if view.gallery_gen.load(Ordering::Relaxed) != req_gen {
                            stale = true;
                            return;
                        }
                        view.gallery_loading = false;
                        match result {
                            Ok(items) => {
                                let added = if reset {
                                    let n = items.len();
                                    view.gallery_items = items;
                                    n
                                } else {
                                    let mut newly_added = 0usize;
                                    for item in items {
                                        if !view
                                            .gallery_items
                                            .iter()
                                            .any(|e| e.image_url == item.image_url)
                                        {
                                            view.gallery_items.push(item);
                                            newly_added += 1;
                                        }
                                    }
                                    if newly_added == 0 {
                                        view.gallery_exhausted = true;
                                    }
                                    newly_added
                                };
                                missing = view
                                    .gallery_items
                                    .iter()
                                    .filter(|e| {
                                        !e.thumb_path.is_empty()
                                            && !e.thumb_url.is_empty()
                                            && !PathBuf::from(&e.thumb_path).is_file()
                                    })
                                    .cloned()
                                    .collect();
                                view.thumbs_pending = missing.len();
                                view.status = if missing.is_empty() {
                                    format!(
                                        "{}：已加载 {} 张（共 {} 张）",
                                        src.label(),
                                        added,
                                        view.gallery_items.len()
                                    )
                                } else {
                                    format!(
                                        "{}：已加载 {} 张，缩略图载入中 (0/{})…",
                                        src.label(),
                                        added,
                                        missing.len()
                                    )
                                };
                                view.status_is_error = false;
                            }
                            Err(e) => {
                                if !reset && view.gallery_page > 1 {
                                    view.gallery_page -= 1;
                                }
                                view.thumbs_pending = 0;
                                view.status = e;
                                view.status_is_error = true;
                            }
                        }
                        cx.notify();
                    });

                    if stale || missing.is_empty() {
                        return;
                    }

                    let total_missing = missing.len();
                    let worker_count = total_missing.min(8);
                    let queue = Arc::new(Mutex::new(VecDeque::from(missing)));
                    let (tx, rx) = flume::unbounded::<()>();
                    let gen_worker = Arc::clone(&gen_arc);
                    std::thread::spawn(move || {
                        std::thread::scope(|s| {
                            for _ in 0..worker_count {
                                let q = Arc::clone(&queue);
                                let tx = tx.clone();
                                let g = Arc::clone(&gen_worker);
                                s.spawn(move || {
                                    loop {
                                        if g.load(Ordering::Relaxed) != req_gen {
                                            break;
                                        }
                                        let entry = {
                                            let Ok(mut guard) = q.lock() else {
                                                break;
                                            };
                                            guard.pop_front()
                                        };
                                        let Some(entry) = entry else {
                                            break;
                                        };
                                        let _ = service::download_entry_thumb(&entry);
                                        let _ = tx.send(());
                                    }
                                });
                            }
                        });
                        drop(tx);
                    });

                    let mut done = 0usize;
                    while rx.recv_async().await.is_ok() {
                        done += 1;
                        let mut cancelled = false;
                        let _ = this.update(cx, |view, cx| {
                            if view.gallery_gen.load(Ordering::Relaxed) != req_gen {
                                cancelled = true;
                                return;
                            }
                            view.thumbs_pending = total_missing.saturating_sub(done);
                            view.status = format!(
                                "{}：缩略图载入中 ({done}/{total_missing})…",
                                src.label()
                            );
                            cx.notify();
                        });
                        if cancelled {
                            return;
                        }
                    }

                    let _ = this.update(cx, |view, cx| {
                        if view.gallery_gen.load(Ordering::Relaxed) != req_gen {
                            return;
                        }
                        view.thumbs_pending = 0;
                        view.status =
                            format!("{}：共 {} 张", src.label(), view.gallery_items.len());
                        view.refresh_cache_stats();
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn maybe_auto_load_more(&mut self, cx: &mut Context<Self>) {
        let can_paginate = matches!(
            self.gallery_filter,
            GalleryFilter::Online(src) if src.supports_pagination()
        );
        if !can_paginate
            || self.gallery_loading
            || self.gallery_exhausted
            || self.status_is_error
            || self.gallery_items.is_empty()
        {
            return;
        }
        if let Some(prev) = self.last_auto_load
            && prev.elapsed() < Duration::from_millis(1200)
        {
            return;
        }
        let f = self.gallery_filter;
        self.load_gallery(f, false, cx);
    }

    fn action_open_entry_preview(&mut self, entry: WallpaperEntry, cx: &mut Context<Self>) {
        if PathBuf::from(&entry.file_path).is_file() {
            self.preview_file = Some(entry.file_path.clone());
            self.active_page = ActivePage::Preview;
            self.status = format!("预览：{}", entry.title);
            self.status_is_error = false;
            cx.notify();
            return;
        }
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = format!("正在下载 4K 原图：{}…", entry.title);
        self.status_is_error = false;
        cx.notify();

        let st = self.state.clone();
        let core = Arc::clone(&self.core);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service::open_entry_in_preview(st, entry) })
                .await;
            if let Ok(out) = &result
                && let Ok(mut guard) = core.lock()
            {
                guard.state = out.state.clone();
            }
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(out) => {
                        view.state = out.state;
                        view.preview_file = Some(out.entry.file_path);
                        view.active_page = ActivePage::Preview;
                        view.status = out.message;
                        view.status_is_error = false;
                        view.refresh_cache_stats();
                    }
                    Err(e) => {
                        view.status = e;
                        view.status_is_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn action_fetch_preview(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = format!("正在从 {} 拉取新图…", self.config.source.label());
        self.status_is_error = false;
        cx.notify();

        let cfg = self.config.clone();
        let st = self.state.clone();
        let core = Arc::clone(&self.core);

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service::fetch_preview_next(&cfg, st) })
                .await;

            if let Ok(outcome) = &result
                && let Ok(mut guard) = core.lock()
            {
                guard.state = outcome.state.clone();
            }

            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(outcome) => {
                        view.state = outcome.state;
                        view.preview_file = Some(outcome.entry.file_path);
                        view.active_page = ActivePage::Preview;
                        view.status = outcome.message;
                        view.status_is_error = false;
                        view.refresh_cache_stats();
                    }
                    Err(err) => {
                        view.status = err;
                        view.status_is_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn action_step_preview(&mut self, forward: bool, cx: &mut Context<Self>) {
        let list: Vec<WallpaperEntry> = if self.state.history.is_empty() {
            self.gallery_items.clone()
        } else {
            self.state.history.clone()
        };
        if list.is_empty() {
            self.action_fetch_preview(cx);
            return;
        }
        let current_idx = self
            .preview_file
            .as_ref()
            .and_then(|p| list.iter().position(|e| &e.file_path == p));

        match (current_idx, forward) {
            (Some(idx), true) if idx + 1 < list.len() => {
                let target = &list[idx + 1];
                self.preview_file = Some(target.file_path.clone());
                self.status = format!("预览：{}", target.title);
                self.status_is_error = false;
                cx.notify();
            }
            (Some(idx), false) if idx > 0 => {
                let target = &list[idx - 1];
                self.preview_file = Some(target.file_path.clone());
                self.status = format!("预览：{}", target.title);
                self.status_is_error = false;
                cx.notify();
            }
            (None, _) => {
                let target = &list[0];
                self.preview_file = Some(target.file_path.clone());
                self.status = format!("预览：{}", target.title);
                self.status_is_error = false;
                cx.notify();
            }
            _ => {
                self.action_fetch_preview(cx);
            }
        }
    }

    fn action_toggle_favorite(&mut self, entry: WallpaperEntry, cx: &mut Context<Self>) {
        let is_fav = self.state.is_favorite(&entry);
        if is_fav {
            self.state.favorites.retain(|f| {
                !((!f.image_url.is_empty() && f.image_url == entry.image_url)
                    || f.file_path == entry.file_path)
            });
            self.persist_state();
            self.status = format!("已取消收藏：{}", entry.title);
            if self.gallery_filter == GalleryFilter::Favorites {
                self.gallery_items = self.state.favorites.clone();
            }
        } else {
            self.state.favorites.insert(0, entry.clone());
            self.persist_state();
            self.status = format!("已收藏：{}", entry.title);
        }
        self.status_is_error = false;
        cx.notify();
    }

    fn action_dislike_entry(&mut self, entry: WallpaperEntry, cx: &mut Context<Self>) {
        let key = if !entry.image_url.is_empty() {
            entry.image_url.clone()
        } else {
            entry.file_path.clone()
        };
        if !key.is_empty() && !self.state.disliked.contains(&key) {
            self.state.disliked.push(key);
        }
        self.state.history.retain(|e| e.file_path != entry.file_path);
        self.state.favorites.retain(|e| e.file_path != entry.file_path);
        self.gallery_items.retain(|e| {
            e.file_path != entry.file_path
                && (e.image_url.is_empty() || e.image_url != entry.image_url)
        });
        self.persist_state();
        self.status = format!("已屏蔽：{}", entry.title);
        self.status_is_error = false;
        if self.active_page == ActivePage::Preview {
            self.action_step_preview(true, cx);
        } else {
            cx.notify();
        }
    }

    fn action_apply_lock_screen(&mut self, entry: WallpaperEntry, cx: &mut Context<Self>) {
        self.run_bg_task("正在设为锁屏界面…", cx, move |_cfg, st| {
            service::apply_lock_screen_entry(st, entry)
        });
    }

    fn action_apply_entry_to_desktop(
        &mut self,
        entry: WallpaperEntry,
        slot: usize,
        cx: &mut Context<Self>,
    ) {
        self.run_bg_task("正在设为桌面背景…", cx, move |cfg, st| {
            service::apply_history_entry(&cfg, st, entry, slot)
        });
    }

    fn action_apply_preview_to_desktop(&mut self, slot: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.preview_entry().cloned() else {
            return;
        };
        self.action_apply_entry_to_desktop(entry, slot, cx);
    }

    fn action_apply_preview_to_all(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.preview_entry().cloned() else {
            return;
        };
        self.run_bg_task("正在设为所有屏幕背景…", cx, move |cfg, st| {
            service::apply_all_monitors(&cfg, st, entry)
        });
    }

    fn action_set_source(&mut self, mode: SourceMode, cx: &mut Context<Self>) {
        self.config.source = mode;
        self.persist_config();
        self.status = format!("桌面图源已切换为 {}", mode.label());
        self.status_is_error = false;
        cx.notify();
    }

    fn action_toggle_source(&mut self, mode: SourceMode, cx: &mut Context<Self>) {
        let was_enabled = self.config.is_source_enabled(mode);
        if !self.config.toggle_source(mode) {
            self.status = "至少保留一个启用的图源".to_string();
            self.status_is_error = true;
            cx.notify();
            return;
        }
        self.persist_config();
        self.status = if was_enabled {
            format!("已在侧栏隐藏 {}", mode.label())
        } else {
            format!("已启用 {}", mode.label())
        };
        self.status_is_error = false;
        cx.notify();
    }

    fn action_enable_all_sources(&mut self, cx: &mut Context<Self>) {
        self.config.enabled_sources = SourceMode::ALL.to_vec();
        self.persist_config();
        self.status = format!("已恢复全部 {} 个图源", SourceMode::ALL.len());
        self.status_is_error = false;
        cx.notify();
    }

    fn action_set_lock_source(&mut self, mode: SourceMode, cx: &mut Context<Self>) {
        self.config.lock_source = mode;
        self.persist_config();
        self.status = format!("锁屏图源已切换为 {}", mode.label());
        self.status_is_error = false;
        cx.notify();
    }

    fn action_set_sort(&mut self, sort: SortOrder, cx: &mut Context<Self>) {
        if self.config.sort_order == sort {
            return;
        }
        self.config.sort_order = sort;
        self.persist_config();
        let f = self.gallery_filter;
        if matches!(f, GalleryFilter::Online(_)) {
            self.load_gallery(f, true, cx);
        } else {
            cx.notify();
        }
    }

    fn action_set_category(&mut self, cat: SourceCategory, cx: &mut Context<Self>) {
        if self.config.category == cat {
            return;
        }
        self.config.category = cat;
        self.persist_config();
        let f = self.gallery_filter;
        if matches!(f, GalleryFilter::Online(_)) {
            self.load_gallery(f, true, cx);
        } else {
            cx.notify();
        }
    }

    fn action_set_monitor_mode(&mut self, mode: MultiMonitorMode, cx: &mut Context<Self>) {
        if self.config.multi_monitor == mode {
            return;
        }
        self.config.multi_monitor = mode;
        self.persist_config();
        self.selected_monitor = 0;
        self.run_bg_task("正在更新多屏壁纸策略…", cx, |cfg, st| {
            service::reapply_for_monitor_mode(&cfg, st)
        });
    }

    fn action_toggle_monitor_mode(&mut self, cx: &mut Context<Self>) {
        self.action_set_monitor_mode(self.config.multi_monitor.toggle(), cx);
    }

    fn action_set_preview_fit(&mut self, fit: PreviewFit, cx: &mut Context<Self>) {
        self.config.preview_fit = fit;
        self.persist_config();
        self.status = format!("预览模式：{}", fit.label());
        self.status_is_error = false;
        cx.notify();
    }

    fn action_toggle_preview_fit(&mut self, cx: &mut Context<Self>) {
        self.action_set_preview_fit(self.config.preview_fit.toggle(), cx);
    }

    fn action_set_theme(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.config.theme = mode;
        self.persist_config();
        self.status = format!("已切换至{}主题", mode.label());
        self.status_is_error = false;
        cx.notify();
    }

    fn action_toggle_auto_daily(&mut self, cx: &mut Context<Self>) {
        self.config.auto_daily = !self.config.auto_daily;
        self.persist_config();
        self.status = if self.config.auto_daily {
            "已开启每日自动更换桌面".to_string()
        } else {
            "已暂停每日自动更换桌面".to_string()
        };
        self.status_is_error = false;
        cx.notify();
    }

    fn action_toggle_lock_auto(&mut self, cx: &mut Context<Self>) {
        self.config.lock_auto = !self.config.lock_auto;
        self.persist_config();
        self.status = if self.config.lock_auto {
            "已开启每日自动更换锁屏".to_string()
        } else {
            "已关闭自动更换锁屏".to_string()
        };
        self.status_is_error = false;
        cx.notify();
    }

    fn action_toggle_close_to_tray(&mut self, cx: &mut Context<Self>) {
        self.config.close_to_tray = !self.config.close_to_tray;
        self.persist_config();
        self.status = if self.config.close_to_tray {
            "关闭窗口后将继续在托盘待命".to_string()
        } else {
            "关闭窗口时将直接退出程序".to_string()
        };
        self.status_is_error = false;
        cx.notify();
    }

    fn action_set_check_interval(&mut self, mins: u32, cx: &mut Context<Self>) {
        self.config.check_interval_mins = mins;
        self.persist_config();
        self.status = format!("后台检查间隔已设为 {}", format_interval(mins));
        self.status_is_error = false;
        cx.notify();
    }

    fn action_set_retention(&mut self, days: u32, cx: &mut Context<Self>) {
        self.config.retention_days = days;
        self.persist_config();
        self.status = format!("自动保留时长已设为 {}", format_retention(days));
        self.status_is_error = false;
        cx.notify();
    }

    fn action_toggle_autostart(&mut self, cx: &mut Context<Self>) {
        let target = !self.config.autostart;
        let exe = std::env::current_exe().unwrap_or_default();
        match wallpaper::set_autostart(target, &exe) {
            Ok(()) => {
                self.config.autostart = target;
                self.persist_config();
                self.status = if target {
                    "已开启开机静默自启".to_string()
                } else {
                    "已关闭开机自启".to_string()
                };
                self.status_is_error = false;
            }
            Err(e) => {
                self.status = e;
                self.status_is_error = true;
            }
        }
        cx.notify();
    }

    fn action_pick_storage_dir(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let initial = effective_images_dir(&self.config);
        let cfg = self.config.clone();
        let st = self.state.clone();
        let core = Arc::clone(&self.core);

        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { wallpaper::pick_folder(Some(&initial)) })
                .await;
            let Some(new_dir) = picked else {
                return;
            };
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    service::switch_storage_dir(&cfg, st, &new_dir).map(|o| (new_dir, o))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                match outcome {
                    Ok((new_dir, out)) => {
                        let default_dir = default_images_dir();
                        view.config.storage_dir = if new_dir == default_dir {
                            String::new()
                        } else {
                            new_dir.to_string_lossy().to_string()
                        };
                        view.persist_config();
                        if let Ok(mut guard) = core.lock() {
                            guard.state = out.state.clone();
                        }
                        view.state = out.state;
                        view.status = out.message;
                        view.status_is_error = false;
                        view.refresh_cache_stats();
                    }
                    Err(e) => {
                        view.status = e;
                        view.status_is_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn action_reset_storage_dir(&mut self, cx: &mut Context<Self>) {
        let default_dir = default_images_dir();
        self.config.storage_dir = String::new();
        self.persist_config();
        self.run_bg_task("正在恢复默认保存位置…", cx, move |cfg, st| {
            service::switch_storage_dir(&cfg, st, &default_dir)
        });
    }

    fn action_clear_unused_cache(&mut self, cx: &mut Context<Self>) {
        let dir = effective_images_dir(&self.config);
        let mut keep = self.state.protected_paths();
        if let Some(ref pf) = self.preview_file {
            keep.push(pf.clone());
        }
        let (removed, freed) = clear_unused_cache(&dir, &keep);
        self.state
            .history
            .retain(|e| PathBuf::from(&e.file_path).is_file());
        self.persist_state();
        self.refresh_cache_stats();
        let mb = freed as f64 / (1024.0 * 1024.0);
        self.status = if removed > 0 {
            format!("已清理 {removed} 张未收藏旧壁纸，释放 {mb:.1} MB")
        } else {
            "没有可清理的旧壁纸".to_string()
        };
        self.status_is_error = false;
        cx.notify();
    }

    fn action_clear_thumbs(&mut self, cx: &mut Context<Self>) {
        let (removed, freed) = clear_thumbs_cache();
        self.refresh_cache_stats();
        let mb = freed as f64 / (1024.0 * 1024.0);
        self.status = format!("已清理 {removed} 张缩略图缓存，释放 {mb:.1} MB");
        self.status_is_error = false;
        cx.notify();
    }

    fn action_clear_disliked(&mut self, cx: &mut Context<Self>) {
        let n = self.state.disliked.len();
        self.state.disliked.clear();
        self.persist_state();
        self.status = format!("已清空 {n} 条「不喜欢」屏蔽记录");
        self.status_is_error = false;
        cx.notify();
    }

    fn action_set_proxy_mode(&mut self, mode: ProxyMode, cx: &mut Context<Self>) {
        self.config.proxy_mode = mode;
        set_proxy_mode(mode);
        self.persist_config();
        self.status = format!("网络代理模式已切换为：{}", mode.label());
        self.status_is_error = false;
        cx.notify();
    }

    fn action_reset_defaults(&mut self, cx: &mut Context<Self>) {
        let exe = std::env::current_exe().unwrap_or_default();
        let _ = wallpaper::set_autostart(false, &exe);
        self.config = AppConfig::default();
        set_proxy_mode(self.config.proxy_mode);
        self.persist_config();
        self.refresh_cache_stats();
        self.status = "已恢复全部默认设置（壁纸与收藏已保留）".to_string();
        self.status_is_error = false;
        cx.notify();
    }

    fn preview_entry(&self) -> Option<&WallpaperEntry> {
        if let Some(ref pf) = self.preview_file {
            if let Some(found) = self.state.history.iter().find(|e| &e.file_path == pf) {
                return Some(found);
            }
            if let Some(found) = self.state.favorites.iter().find(|e| &e.file_path == pf) {
                return Some(found);
            }
        }
        self.state
            .current_entry
            .as_ref()
            .or_else(|| self.state.history.first())
    }

    fn preview_path(&self) -> Option<PathBuf> {
        if let Some(ref pf) = self.preview_file {
            let pb = PathBuf::from(pf);
            if pb.is_file() {
                return Some(pb);
            }
        }
        self.preview_entry()
            .map(|e| PathBuf::from(&e.file_path))
            .filter(|p| p.is_file())
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let primary = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        match (primary, key) {
            (true, "w") | (true, "W") if cfg!(target_os = "macos") => {
                if self.config.close_to_tray {
                    window.remove_window();
                } else {
                    tray::remove_tray_icon();
                    cx.quit();
                }
            }
            (true, "m") | (true, "M") if cfg!(target_os = "macos") => {
                window.minimize_window();
            }
            (true, ",") => {
                self.context_menu = None;
                if self.active_page == ActivePage::Settings {
                    self.active_page = ActivePage::Preview;
                } else {
                    self.refresh_cache_stats();
                    self.active_page = ActivePage::Settings;
                }
                cx.notify();
            }
            (true, "b") | (true, "B") => {
                self.action_apply_preview_to_desktop(self.selected_monitor, cx);
            }
            (true, "l") | (true, "L") => {
                if let Some(entry) = self.preview_entry().cloned() {
                    self.action_apply_lock_screen(entry, cx);
                }
            }
            (true, "s") | (true, "S") => {
                if let Some(entry) = self.preview_entry().cloned() {
                    self.action_toggle_favorite(entry, cx);
                }
            }
            (false, "backspace") => {
                if self.active_page == ActivePage::Preview
                    && let Some(entry) = self.preview_entry().cloned()
                {
                    self.action_dislike_entry(entry, cx);
                }
            }
            (false, "up") | (false, "left") => {
                if self.active_page == ActivePage::Preview {
                    self.action_step_preview(false, cx);
                }
            }
            (false, "down") | (false, "right") => {
                if self.active_page == ActivePage::Preview {
                    self.action_step_preview(true, cx);
                }
            }
            (false, "g") | (false, "G") => {
                if self.active_page == ActivePage::Waterfall {
                    self.active_page = ActivePage::Preview;
                    cx.notify();
                } else {
                    self.load_gallery(GalleryFilter::Online(self.config.source), self.gallery_items.is_empty(), cx);
                }
            }
            (false, "escape") => {
                if self.context_menu.take().is_some() {
                    cx.notify();
                } else if self.active_page == ActivePage::Settings {
                    self.active_page = ActivePage::Preview;
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn render_sidebar(
        &self,
        p: ThemePalette,
        is_fullscreen: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mac_traffic = cfg!(target_os = "macos") && !is_fullscreen;
        let in_settings = self.active_page == ActivePage::Settings;
        let in_waterfall = self.active_page == ActivePage::Waterfall;
        let cur_img_dir = effective_images_dir(&self.config);
        let status_color = if self.status_is_error {
            p.danger
        } else {
            p.text_muted
        };

        let mut scroll_body = div()
            .id("sidebar-scroll")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(5.5))
            .pr(px(2.0));

        // Auto desktop & lock cards
        scroll_body = scroll_body
            .child(
                sidebar_action_card(
                    "sb-auto-desk",
                    "\u{E7F4}",
                    "自动更换桌面",
                    format!("当前：{}", self.config.source.label()),
                    p,
                    false,
                )
                .child(compact_toggle_switch(self.config.auto_daily, p))
                .on_click(cx.listener(|this, _ev, _window, cx| {
                    this.context_menu = None;
                    this.action_toggle_auto_daily(cx);
                })),
            )
            .child(
                sidebar_action_card(
                    "sb-auto-lock",
                    "\u{E72E}",
                    "自动更换锁屏",
                    format!("图源：{}", self.config.lock_source.short_label()),
                    p,
                    false,
                )
                .child(compact_toggle_switch(self.config.lock_auto, p))
                .on_click(cx.listener(|this, _ev, _window, cx| {
                    this.context_menu = None;
                    this.action_toggle_lock_auto(cx);
                })),
            );

        // My library section
        let is_local = in_waterfall && self.gallery_filter == GalleryFilter::LocalLibrary;
        let is_fav = in_waterfall && self.gallery_filter == GalleryFilter::Favorites;
        scroll_body = scroll_body
            .child(sidebar_section_label("我的图库", p))
            .child(
                sidebar_action_card(
                    "sb-local",
                    "\u{E8B7}",
                    "本地图库",
                    format!("已下载 {} 张", self.state.history.len()),
                    p,
                    is_local,
                )
                .child(chevron(p))
                .on_click(cx.listener(|this, _ev, _window, cx| {
                    this.load_gallery(GalleryFilter::LocalLibrary, true, cx);
                })),
            )
            .child(
                sidebar_action_card(
                    "sb-fav",
                    "\u{E734}",
                    "我的收藏",
                    format!("已收藏 {} 张", self.state.favorites.len()),
                    p,
                    is_fav,
                )
                .child(chevron(p))
                .on_click(cx.listener(|this, _ev, _window, cx| {
                    this.load_gallery(GalleryFilter::Favorites, true, cx);
                })),
            );

        // Daily sources
        scroll_body = scroll_body.child(sidebar_section_label("每日图源", p));
        for mode in [
            SourceMode::Spotlight,
            SourceMode::Bing,
            SourceMode::Nasa,
            SourceMode::Himawari,
        ] {
            if !self.config.is_source_enabled(mode) {
                continue;
            }
            let active = in_waterfall && self.gallery_filter == GalleryFilter::Online(mode);
            let is_auto = self.config.source == mode;
            scroll_body = scroll_body.child(
                sidebar_action_card(
                    SharedString::from(format!("sb-src-{}", mode.key())),
                    mode.icon(),
                    mode.label(),
                    mode.subtitle().to_string(),
                    p,
                    active,
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(if is_auto {
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(p.accent_warm)
                        } else {
                            div()
                        })
                        .child(chevron(p)),
                )
                .on_click(cx.listener(move |this, _ev, _window, cx| {
                    this.load_gallery(GalleryFilter::Online(mode), true, cx);
                })),
            );
        }

        // More sources
        scroll_body = scroll_body.child(sidebar_section_label("更多图源", p));
        for mode in [
            SourceMode::Wallhaven,
            SourceMode::Unsplash,
            SourceMode::Netbian,
            SourceMode::PalaceMuseum,
            SourceMode::Wikimedia,
            SourceMode::Mixed,
        ] {
            if !self.config.is_source_enabled(mode) {
                continue;
            }
            let active = in_waterfall && self.gallery_filter == GalleryFilter::Online(mode);
            let is_auto = self.config.source == mode;
            scroll_body = scroll_body.child(
                sidebar_action_card(
                    SharedString::from(format!("sb-src-{}", mode.key())),
                    mode.icon(),
                    mode.label(),
                    mode.subtitle().to_string(),
                    p,
                    active,
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(if is_auto {
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(p.accent_warm)
                        } else {
                            div()
                        })
                        .child(chevron(p)),
                )
                .on_click(cx.listener(move |this, _ev, _window, cx| {
                    this.load_gallery(GalleryFilter::Online(mode), true, cx);
                })),
            );
        }

        let enabled_count = SourceMode::ALL
            .iter()
            .filter(|&&m| self.config.is_source_enabled(m))
            .count();
        scroll_body = scroll_body.child(
            sidebar_action_card(
                "sb-manage-sources",
                "\u{E71D}",
                "管理图源",
                format!("已启用 {enabled_count}/{} 个图源", SourceMode::ALL.len()),
                p,
                in_settings && self.settings_tab == SettingsTab::Sources,
            )
            .child(chevron(p))
            .on_click(cx.listener(|this, _ev, _window, cx| {
                this.context_menu = None;
                this.active_page = ActivePage::Settings;
                this.settings_tab = SettingsTab::Sources;
                cx.notify();
            })),
        );

        let mut sidebar = div()
            .w(px(300.0))
            .h_full()
            .flex_shrink_0()
            .bg(p.sidebar_bg)
            .border_r_1()
            .border_color(p.sidebar_border)
            .px(px(14.0))
            .pt(px(if mac_traffic { 0.0 } else { 14.0 }))
            .pb(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0));
        if mac_traffic {
            sidebar = sidebar.child(
                div()
                    .h(px(38.0))
                    .w_full()
                    .flex_shrink_0()
                    .window_control_area(WindowControlArea::Drag),
            );
        }
        sidebar
            // Header + Hitokoto quote
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .pb(px(2.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_1()
                                    .window_control_area(WindowControlArea::Drag)
                                    .text_size(px(22.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text_primary)
                                    .child("每日壁纸"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .flex_shrink_0()
                                    .child(
                                        header_icon_btn(
                                            "btn-toggle-wf",
                                            if in_waterfall { "\u{E8B9}" } else { "\u{F0E2}" },
                                            p,
                                            in_waterfall,
                                        )
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            this.context_menu = None;
                                            if this.active_page == ActivePage::Waterfall {
                                                this.active_page = ActivePage::Preview;
                                                cx.notify();
                                            } else {
                                                let src = this.config.source;
                                                this.load_gallery(
                                                    GalleryFilter::Online(src),
                                                    this.gallery_items.is_empty(),
                                                    cx,
                                                );
                                            }
                                        })),
                                    )
                                    .child(
                                        header_icon_btn("btn-next-top", "\u{E895}", p, false)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.context_menu = None;
                                                this.action_fetch_preview(cx);
                                            })),
                                    )
                                    .child(
                                        header_icon_btn("btn-folder-top", "\u{E8B7}", p, false)
                                            .on_click(cx.listener(
                                                move |this, _ev, _window, _cx| {
                                                    this.context_menu = None;
                                                    wallpaper::open_in_explorer(&cur_img_dir);
                                                },
                                            )),
                                    )
                                    .child(
                                        header_icon_btn(
                                            "btn-collapse-sidebar",
                                            "\u{E8A0}",
                                            p,
                                            false,
                                        )
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            this.context_menu = None;
                                            this.sidebar_collapsed = true;
                                            cx.notify();
                                        })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("hitokoto-line")
                            .pt(px(2.0))
                            .pb(px(4.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.refresh_hitokoto(cx);
                            }))
                            .child(
                                div()
                                    .px(px(5.5))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .bg(p.pill_bg)
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_secondary)
                                    .flex_shrink_0()
                                    .child("一言"),
                            )
                            .child(
                                div()
                                    .text_color(p.text_muted)
                                    .truncate()
                                    .child(SharedString::from(self.hitokoto.clone())),
                            ),
                    ),
            )
            .child(scroll_body)
            // Bottom status + Settings entry
            .child(
                div()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(p.divider)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .px(px(4.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(if self.status_is_error {
                                        p.danger
                                    } else {
                                        p.toggle_off
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(status_color)
                                    .truncate()
                                    .child(SharedString::from(self.status.clone())),
                            ),
                    )
                    .child(
                        div()
                            .id("nav-open-settings")
                            .w_full()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(6.0))
                            .bg(if in_settings {
                                p.nav_active
                            } else {
                                rgba(0x00000000)
                            })
                            .cursor_pointer()
                            .hover(|s| s.bg(p.nav_hover))
                            .flex()
                            .items_center()
                            .gap(px(9.0))
                            .text_size(px(12.5))
                            .font_weight(if in_settings {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(p.text_primary)
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.context_menu = None;
                                if this.active_page == ActivePage::Settings {
                                    this.active_page = ActivePage::Preview;
                                } else {
                                    this.refresh_cache_stats();
                                    this.active_page = ActivePage::Settings;
                                }
                                cx.notify();
                            }))
                            .child(fluent_icon("\u{E713}", 13.5))
                            .child("设置"),
                    ),
            )
    }

    fn render_waterfall_view(
        &self,
        p: ThemePalette,
        viewport_w: Pixels,
        is_maximized: bool,
        is_fullscreen: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mac_traffic = cfg!(target_os = "macos") && !is_fullscreen;
        let filter = self.gallery_filter;
        let (title_text, supports_sort, supports_cat, supports_more) = match filter {
            GalleryFilter::Online(src) => (
                src.label().to_string(),
                src.supports_sort(),
                src.supports_category(),
                src.supports_pagination(),
            ),
            GalleryFilter::LocalLibrary => ("本地图库".to_string(), false, false, false),
            GalleryFilter::Favorites => ("我的收藏".to_string(), false, false, false),
        };

        // Top toolbar
        let mut top_bar = div()
            .w_full()
            .h(px(44.0))
            .flex_shrink_0()
            .bg(p.topbar_bg)
            .border_b_1()
            .border_color(p.divider)
            .flex()
            .items_center()
            .pl(px(if mac_traffic && self.sidebar_collapsed {
                82.0
            } else {
                12.0
            }))
            .gap(px(8.0));

        if self.sidebar_collapsed {
            top_bar = top_bar.child(
                header_icon_btn("wf-expand-sb", "\u{E89F}", p, false).on_click(cx.listener(
                    |this, _ev, _window, cx| {
                        this.sidebar_collapsed = false;
                        cx.notify();
                    },
                )),
            );
        }

        top_bar = top_bar
            .child(
                div()
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .pr(px(4.0))
                    .child(SharedString::from(title_text)),
            );

        if supports_sort {
            top_bar = top_bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(px(7.0))
                    .bg(p.seg_track)
                    .child(
                        seg_pill("wf-sort-new", "最新", self.config.sort_order == SortOrder::Latest, p)
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.action_set_sort(SortOrder::Latest, cx);
                            })),
                    )
                    .child(
                        seg_pill("wf-sort-pop", "热门", self.config.sort_order == SortOrder::Popular, p)
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.action_set_sort(SortOrder::Popular, cx);
                            })),
                    )
                    .child(
                        seg_pill("wf-sort-rnd", "随缘", self.config.sort_order == SortOrder::Random, p)
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.action_set_sort(SortOrder::Random, cx);
                            })),
                    ),
            );
        }

        if supports_cat {
            top_bar = top_bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(px(7.0))
                    .bg(p.seg_track)
                    .child(
                        seg_pill("wf-cat-all", "全部", self.config.category == SourceCategory::All, p)
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.action_set_category(SourceCategory::All, cx);
                            })),
                    )
                    .child(
                        seg_pill("wf-cat-gen", "风光", self.config.category == SourceCategory::General, p)
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.action_set_category(SourceCategory::General, cx);
                            })),
                    )
                    .child(
                        seg_pill("wf-cat-ani", "动漫", self.config.category == SourceCategory::Anime, p)
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.action_set_category(SourceCategory::Anime, cx);
                            })),
                    )
                    .child(
                        seg_pill("wf-cat-ppl", "人文", self.config.category == SourceCategory::People, p)
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.action_set_category(SourceCategory::People, cx);
                            })),
                    ),
            );
        }

        if matches!(filter, GalleryFilter::Online(_)) {
            top_bar = top_bar.child(
                header_icon_btn("wf-refresh", "\u{E72C}", p, false).on_click(cx.listener(
                    |this, _ev, _window, cx| {
                        let f = this.gallery_filter;
                        this.load_gallery(f, true, cx);
                    },
                )),
            );
        }

        top_bar = top_bar
            .child(
                header_icon_btn("wf-to-preview", "\u{E740}", p, false).on_click(cx.listener(
                    |this, _ev, _window, cx| {
                        this.active_page = ActivePage::Preview;
                        cx.notify();
                    },
                )),
            )
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            );
        if !cfg!(target_os = "macos") {
            top_bar = top_bar.child(
                div()
                    .h(px(32.0))
                    .self_start()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .child(caption_button("wf-cap-min", "\u{E921}", false, false, p).on_click(
                        cx.listener(|_this, _ev, window, _cx| window.minimize_window()),
                    ))
                    .child(
                        caption_button(
                            "wf-cap-max",
                            if is_maximized { "\u{E923}" } else { "\u{E922}" },
                            false,
                            false,
                            p,
                        )
                        .on_click(cx.listener(|_this, _ev, window, _cx| window.zoom_window())),
                    )
                    .child(
                        caption_button("wf-cap-close", "\u{E8BB}", true, false, p).on_click(
                            cx.listener(|this, _ev, window, cx| {
                                if this.config.close_to_tray {
                                    window.remove_window();
                                } else {
                                    tray::remove_tray_icon();
                                    cx.quit();
                                }
                            }),
                        ),
                    ),
            );
        }

        // Compute responsive masonry column count (3 or 4 columns).
        let avail_w = viewport_w - if self.sidebar_collapsed { px(0.0) } else { px(300.0) };
        let cols: usize = if avail_w >= px(1080.0) { 4 } else { 3 };
        let pad_x = 18.0f32;
        let gap = 14.0f32;
        let col_w = ((f32::from(avail_w) - pad_x * 2.0 - gap * (cols as f32 - 1.0)) / cols as f32)
            .max(180.0);

        let mut col_heights = vec![0.0f32; cols];
        let mut columns: Vec<Vec<(usize, WallpaperEntry, f32)>> =
            (0..cols).map(|_| Vec::new()).collect();

        for (idx, item) in self.gallery_items.iter().cloned().enumerate() {
            let ratio = if item.width > 0 && item.height > 0 {
                (item.height as f32 / item.width as f32).clamp(0.45, 0.92)
            } else {
                0.5625
            };
            // Subtle deterministic editorial rhythm when aspect ratios are uniform (like 16:9 Bing/Spotlight).
            let stagger = if (ratio - 0.5625).abs() < 0.03 {
                match idx % 5 {
                    0 => 1.08,
                    2 => 0.90,
                    3 => 1.15,
                    _ => 1.0,
                }
            } else {
                1.0
            };
            let card_h = (col_w * ratio * stagger).clamp(150.0, 320.0);
            let shortest = col_heights
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(i, _)| i)
                .unwrap_or(0);
            col_heights[shortest] += card_h + gap;
            columns[shortest].push((idx, item, card_h));
        }

        let mut scroll_inner = div()
            .w_full()
            .min_w(px(0.0))
            .px(px(pad_x))
            .py(px(16.0))
            .flex()
            .flex_col()
            .gap(px(18.0));

        if self.gallery_items.is_empty() {
            let empty_msg = if self.gallery_loading {
                "正在拉取高清瀑布流图库，请稍候…"
            } else {
                match filter {
                    GalleryFilter::Favorites => "还没有收藏的壁纸。浏览时点星标或按 Ctrl+S 即可收藏。",
                    GalleryFilter::LocalLibrary => "本地图库暂无壁纸，点击左侧图源开始探索。",
                    GalleryFilter::Online(_) => "暂未加载到壁纸，请点击上方刷新按钮重试。",
                }
            };
            scroll_inner = scroll_inner.child(
                div()
                    .w_full()
                    .py(px(100.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .text_size(px(13.5))
                    .text_color(p.text_muted)
                    .child(fluent_icon("\u{EB9F}", 28.0))
                    .child(empty_msg),
            );
        } else {
            let mut masonry = div()
                .w_full()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .items_start()
                .gap(px(gap));

            for col_items in columns {
                let mut col_div = div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(gap));
                for (idx, item, card_h) in col_items {
                    let is_fav = self.state.is_favorite(&item);
                    let is_desk = self
                        .state
                        .active_paths
                        .iter()
                        .any(|ap| ap == &item.file_path);
                    let is_lock = !self.state.active_lock_path.is_empty()
                        && self.state.active_lock_path == item.file_path;
                    let thumb = item.display_thumb();

                    let item_open = item.clone();
                    let item_fav = item.clone();
                    let item_desk = item.clone();
                    let item_lock = item.clone();
                    let res_badge = format!("{} · {}", item.source, item.resolution_label());
                    let cur_slot = self.selected_monitor;

                    let mut card = div()
                        .id(("wf-card", idx))
                        .w_full()
                        .min_w(px(0.0))
                        .h(px(card_h))
                        .relative()
                        .rounded(px(12.0))
                        .overflow_hidden()
                        .bg(p.card_solid)
                        .border_1()
                        .border_color(if is_desk {
                            p.accent_warm
                        } else {
                            p.card_border
                        })
                        .shadow(vec![BoxShadow {
                            color: hsla(0.0, 0.0, 0.0, if p.is_dark { 0.22 } else { 0.06 }),
                            offset: point(px(0.0), px(2.0)),
                            blur_radius: px(6.0),
                            spread_radius: px(0.0),
                            inset: false,
                        }])
                        .cursor_pointer()
                        .hover(|s| s.border_color(p.card_border_active))
                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                            this.action_open_entry_preview(item_open.clone(), cx);
                        }));

                    if let Some(tp) = thumb {
                        card = card.child(
                            img(tp)
                                .absolute()
                                .inset_0()
                                .size_full()
                                .rounded(px(11.0))
                                .object_fit(ObjectFit::Cover),
                        );
                    } else {
                        let mut placeholder = div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .text_color(p.text_muted)
                            .child(fluent_icon("\u{EB9F}", 22.0));
                        if self.thumbs_pending > 0 {
                            placeholder = placeholder.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child("载入中…"),
                            );
                        }
                        card = card.child(placeholder);
                    }

                    // Bottom dark translucent scrim with title + quick actions
                    card = card.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .rounded_b(px(11.0))
                            .px(px(11.0))
                            .py(px(7.5))
                            .bg(rgba(0x1414189E))
                            .flex()
                            .items_end()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .min_w(px(0.0))
                                    .flex_1()
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(0xFFFFFF))
                                            .truncate()
                                            .child(SharedString::from(item.title)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(rgba(0xE2E8F0DD))
                                            .truncate()
                                            .child(SharedString::from(res_badge)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .flex_shrink_0()
                                    .child(
                                        card_quick_btn(
                                            ("wf-fav", idx),
                                            if is_fav { "\u{E735}" } else { "\u{E734}" },
                                            if is_fav { rgb(0xFACC15) } else { rgb(0xFFFFFF) },
                                        )
                                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                                            cx.stop_propagation();
                                            this.action_toggle_favorite(item_fav.clone(), cx);
                                        })),
                                    )
                                    .child(
                                        card_quick_btn(
                                            ("wf-desk", idx),
                                            "\u{E7F4}",
                                            if is_desk { rgb(0xF59E0B) } else { rgb(0xFFFFFF) },
                                        )
                                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                                            cx.stop_propagation();
                                            this.action_apply_entry_to_desktop(
                                                item_desk.clone(),
                                                cur_slot,
                                                cx,
                                            );
                                        })),
                                    )
                                    .child(
                                        card_quick_btn(
                                            ("wf-lock", idx),
                                            "\u{E72E}",
                                            if is_lock { rgb(0xF59E0B) } else { rgb(0xFFFFFF) },
                                        )
                                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                                            cx.stop_propagation();
                                            this.action_apply_lock_screen(item_lock.clone(), cx);
                                        })),
                                    ),
                            ),
                    );

                    col_div = col_div.child(card);
                }
                masonry = masonry.child(col_div);
            }
            scroll_inner = scroll_inner.child(masonry);

            if supports_more {
                let footer = if self.gallery_loading {
                    div()
                        .px(px(18.0))
                        .py(px(8.0))
                        .rounded(px(999.0))
                        .bg(p.card_solid)
                        .border_1()
                        .border_color(p.card_border)
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child("正在自动加载更多…")
                        .into_any_element()
                } else if self.gallery_exhausted {
                    div()
                        .px(px(18.0))
                        .py(px(8.0))
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child("已加载全部壁纸")
                        .into_any_element()
                } else {
                    div()
                        .id("wf-load-more")
                        .px(px(20.0))
                        .py(px(8.0))
                        .rounded(px(999.0))
                        .bg(p.card_solid)
                        .border_1()
                        .border_color(p.card_border)
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .hover(|s| s.border_color(p.accent).text_color(p.accent))
                        .on_click(cx.listener(|this, _ev, _window, cx| {
                            let f = this.gallery_filter;
                            this.load_gallery(f, false, cx);
                        }))
                        .child("下滑自动加载 · 点击立即加载更多")
                        .into_any_element()
                };
                scroll_inner = scroll_inner.child(
                    div()
                        .w_full()
                        .py(px(10.0))
                        .flex()
                        .justify_center()
                        .child(footer),
                );
            }
        }

        div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(p.canvas_bg)
            .child(top_bar)
            .child(
                div()
                    .id("wf-scroll")
                    .track_scroll(&self.wf_scroll_handle)
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                        let dy = event.delta.pixel_delta(px(36.0)).y;
                        if dy >= px(0.0) {
                            return;
                        }
                        let max_y = this.wf_scroll_handle.max_offset().y;
                        let scrolled_y = -this.wf_scroll_handle.offset().y + (-dy);
                        if (max_y - scrolled_y) <= px(260.0) {
                            this.maybe_auto_load_more(cx);
                        }
                    }))
                    .flex_1()
                    .w_full()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(scroll_inner),
            )
    }

    fn render_settings_view(
        &self,
        p: ThemePalette,
        is_maximized: bool,
        is_fullscreen: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mac_traffic = cfg!(target_os = "macos") && !is_fullscreen;
        let img_dir = effective_images_dir(&self.config);
        let img_dir_str = img_dir.to_string_lossy().to_string();
        let is_custom_dir = !self.config.storage_dir.trim().is_empty();
        let cache_mb = self.cache_bytes as f64 / (1024.0 * 1024.0);
        let thumb_mb = self.thumb_bytes as f64 / (1024.0 * 1024.0);
        let data_dir_str = data_dir().to_string_lossy().to_string();
        let mon_count = self.monitor_count.max(1);

        let mut top_bar = div()
            .w_full()
            .h(px(40.0))
            .flex_shrink_0()
            .bg(p.topbar_bg)
            .border_b_1()
            .border_color(p.divider)
            .flex()
            .items_center()
            .pl(px(if mac_traffic && self.sidebar_collapsed {
                82.0
            } else {
                10.0
            }))
            .gap(px(6.0));

        if self.sidebar_collapsed {
            top_bar = top_bar.child(
                header_icon_btn("set-expand-sidebar", "\u{E89F}", p, false).on_click(
                    cx.listener(|this, _ev, _window, cx| {
                        this.sidebar_collapsed = false;
                        cx.notify();
                    }),
                ),
            );
        }

        top_bar = top_bar
            .child(
                header_icon_btn("set-back", "\u{E72B}", p, false).on_click(cx.listener(
                    |this, _ev, _window, cx| {
                        this.active_page = ActivePage::Preview;
                        cx.notify();
                    },
                )),
            )
            .child(
                div()
                    .pl(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_color(p.text_primary)
                    .child(fluent_icon("\u{E713}", 14.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("设置"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            );
        if !cfg!(target_os = "macos") {
            top_bar = top_bar.child(
                div()
                    .h(px(32.0))
                    .self_start()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .child(caption_button("set-cap-min", "\u{E921}", false, false, p).on_click(
                        cx.listener(|_this, _ev, window, _cx| window.minimize_window()),
                    ))
                    .child(
                        caption_button(
                            "set-cap-max",
                            if is_maximized { "\u{E923}" } else { "\u{E922}" },
                            false,
                            false,
                            p,
                        )
                        .on_click(cx.listener(|_this, _ev, window, _cx| window.zoom_window())),
                    )
                    .child(caption_button("set-cap-close", "\u{E8BB}", true, false, p).on_click(
                        cx.listener(|this, _ev, window, cx| {
                            if this.config.close_to_tray {
                                window.remove_window();
                            } else {
                                tray::remove_tray_icon();
                                cx.quit();
                            }
                        }),
                    )),
            );
        }

        let nav_items = [
            (SettingsTab::General, "\u{E713}", "常规"),
            (SettingsTab::Display, "\u{EB9F}", "壁纸与显示"),
            (SettingsTab::Sources, "\u{E71D}", "图源管理"),
            (SettingsTab::Storage, "\u{E8B7}", "存储与图库"),
            (SettingsTab::About, "\u{E946}", "关于与快捷键"),
        ];
        let mut nav_col = div()
            .w(px(208.0))
            .h_full()
            .flex_shrink_0()
            .bg(p.nav_bg)
            .border_r_1()
            .border_color(p.divider)
            .px(px(10.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(3.0));

        for (i, (tab, glyph, label)) in nav_items.into_iter().enumerate() {
            let active = self.settings_tab == tab;
            nav_col = nav_col.child(
                div()
                    .id(("settings-nav", i))
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(6.0))
                    .bg(if active {
                        p.nav_active
                    } else {
                        rgba(0x00000000)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(p.nav_hover))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(13.0))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active {
                        p.text_primary
                    } else {
                        p.text_secondary
                    })
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.settings_tab = tab;
                        this.refresh_cache_stats();
                        cx.notify();
                    }))
                    .child(fluent_icon(glyph, 14.0))
                    .child(label),
            );
        }

        let tab_title = match self.settings_tab {
            SettingsTab::General => "常规",
            SettingsTab::Display => "壁纸与显示",
            SettingsTab::Sources => "图源管理",
            SettingsTab::Storage => "存储与图库",
            SettingsTab::About => "关于与快捷键",
        };

        let mut content = div()
            .w_full()
            .max_w(px(780.0))
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(
                div()
                    .text_size(px(22.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.text_primary)
                    .pb(px(2.0))
                    .child(tab_title),
            );

        match self.settings_tab {
            SettingsTab::General => {
                content = content
                    .child(settings_section_title("启动与后台", p))
                    .child(
                        settings_group_card(p)
                            .child(settings_row(
                                "\u{E7E8}",
                                "登录系统时启动",
                                "在后台静默待命，不打开窗口".to_string(),
                                div()
                                    .id("set-autostart")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _window, cx| {
                                        this.action_toggle_autostart(cx);
                                    }))
                                    .child(toggle_switch(self.config.autostart, p)),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E7E7}",
                                "关闭窗口后继续在后台运行",
                                if cfg!(target_os = "macos") {
                                    "关闭窗口后驻留程序坞，点击图标可重新打开".to_string()
                                } else {
                                    "常驻系统托盘，关窗释放显存".to_string()
                                },
                                div()
                                    .id("set-close-tray")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _window, cx| {
                                        this.action_toggle_close_to_tray(cx);
                                    }))
                                    .child(toggle_switch(self.config.close_to_tray, p)),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E823}",
                                "每日自动更换桌面",
                                "跨日自动拉取新的 4K 原图".to_string(),
                                div()
                                    .id("set-auto-daily")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _window, cx| {
                                        this.action_toggle_auto_daily(cx);
                                    }))
                                    .child(toggle_switch(self.config.auto_daily, p)),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E72E}",
                                "每日自动更换锁屏",
                                format!("锁屏图源：{}（点击下方切换）", self.config.lock_source.label()),
                                div()
                                    .id("set-lock-auto")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _window, cx| {
                                        this.action_toggle_lock_auto(cx);
                                    }))
                                    .child(toggle_switch(self.config.lock_auto, p)),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{EB9F}",
                                "锁屏自动图源",
                                "自动更换锁屏时使用的来源".to_string(),
                                settings_action_btn(
                                    "set-cycle-lock-src",
                                    self.config.lock_source.label(),
                                    p,
                                )
                                .on_click(cx.listener(|this, _ev, _window, cx| {
                                    let next = this.config.lock_source.next();
                                    this.action_set_lock_source(next, cx);
                                })),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E916}",
                                "后台检查间隔",
                                "检测跨日更新的频率".to_string(),
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .p(px(3.0))
                                    .rounded(px(8.0))
                                    .bg(p.seg_track)
                                    .child(
                                        seg_pill("int-15", "15 分钟", self.config.check_interval_mins == 15, p)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.action_set_check_interval(15, cx);
                                            })),
                                    )
                                    .child(
                                        seg_pill("int-30", "30 分钟", self.config.check_interval_mins == 30, p)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.action_set_check_interval(30, cx);
                                            })),
                                    )
                                    .child(
                                        seg_pill("int-60", "1 小时", self.config.check_interval_mins == 60, p)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.action_set_check_interval(60, cx);
                                            })),
                                    )
                                    .child(
                                        seg_pill("int-120", "2 小时", self.config.check_interval_mins == 120, p)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.action_set_check_interval(120, cx);
                                            })),
                                    ),
                                p,
                            )),
                    )
                    .child(settings_section_title("网络代理", p))
                    .child(
                        settings_group_card(p).child(settings_row(
                            "\u{E774}",
                            "代理模式",
                            "直连跳过系统代理；仅海外代理对必应/故宫/彼岸直连，其余走系统代理"
                                .to_string(),
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .p(px(3.0))
                                .rounded(px(8.0))
                                .bg(p.seg_track)
                                .child(
                                    seg_pill(
                                        "proxy-sys",
                                        "跟随系统",
                                        self.config.proxy_mode == ProxyMode::System,
                                        p,
                                    )
                                    .on_click(cx.listener(|this, _ev, _window, cx| {
                                        this.action_set_proxy_mode(ProxyMode::System, cx);
                                    })),
                                )
                                .child(
                                    seg_pill(
                                        "proxy-overseas",
                                        "仅海外代理",
                                        self.config.proxy_mode == ProxyMode::OverseasOnly,
                                        p,
                                    )
                                    .on_click(cx.listener(|this, _ev, _window, cx| {
                                        this.action_set_proxy_mode(ProxyMode::OverseasOnly, cx);
                                    })),
                                )
                                .child(
                                    seg_pill(
                                        "proxy-direct",
                                        "强制直连",
                                        self.config.proxy_mode == ProxyMode::Direct,
                                        p,
                                    )
                                    .on_click(cx.listener(|this, _ev, _window, cx| {
                                        this.action_set_proxy_mode(ProxyMode::Direct, cx);
                                    })),
                                ),
                            p,
                        )),
                    )
                    .child(settings_section_title("设置数据", p))
                    .child(
                        settings_group_card(p)
                            .child(settings_row(
                                "\u{E8B7}",
                                "打开配置目录",
                                "查看 config.json 与 history.json".to_string(),
                                settings_action_btn("set-open-cfg", "打开目录", p).on_click(
                                    cx.listener(|_this, _ev, _window, _cx| {
                                        wallpaper::open_in_explorer(&data_dir());
                                    }),
                                ),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E777}",
                                "全部重置为默认值",
                                "恢复默认设置，不删除壁纸和收藏".to_string(),
                                settings_action_btn("set-reset-all", "重置…", p).on_click(
                                    cx.listener(|this, _ev, _window, cx| {
                                        this.action_reset_defaults(cx);
                                    }),
                                ),
                                p,
                            )),
                    );
            }
            SettingsTab::Display => {
                content = content
                    .child(settings_section_title("外观与主题", p))
                    .child(
                        settings_group_card(p).child(settings_row(
                            "\u{E790}",
                            "应用主题",
                            "切换主界面浅色 / 深色配色".to_string(),
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .p(px(3.0))
                                .rounded(px(8.0))
                                .bg(p.seg_track)
                                .child(
                                    seg_pill("theme-light", "浅色", self.config.theme == ThemeMode::Light, p)
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            this.action_set_theme(ThemeMode::Light, cx);
                                        })),
                                )
                                .child(
                                    seg_pill("theme-dark", "深色", self.config.theme == ThemeMode::Dark, p)
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            this.action_set_theme(ThemeMode::Dark, cx);
                                        })),
                                ),
                            p,
                        )),
                    )
                    .child(settings_section_title("图源与屏幕", p))
                    .child(
                        settings_group_card(p)
                            .child(settings_row(
                                "\u{EB9F}",
                                "默认桌面图源",
                                self.config.source.subtitle().to_string(),
                                settings_action_btn(
                                    "set-cycle-src",
                                    self.config.source.label(),
                                    p,
                                )
                                .on_click(cx.listener(|this, _ev, _window, cx| {
                                    let next = this.config.source.next();
                                    this.action_set_source(next, cx);
                                })),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E7F4}",
                                "多屏壁纸模式",
                                format!("已检测到 {mon_count} 台活跃显示器"),
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .p(px(3.0))
                                    .rounded(px(8.0))
                                    .bg(p.seg_track)
                                    .child(
                                        seg_pill(
                                            "mon-same",
                                            "所有屏幕同步",
                                            self.config.multi_monitor == MultiMonitorMode::Same,
                                            p,
                                        )
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            this.action_set_monitor_mode(MultiMonitorMode::Same, cx);
                                        })),
                                    )
                                    .child(
                                        seg_pill(
                                            "mon-per",
                                            "各屏独立壁纸",
                                            self.config.multi_monitor == MultiMonitorMode::PerMonitor,
                                            p,
                                        )
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            this.action_set_monitor_mode(
                                                MultiMonitorMode::PerMonitor,
                                                cx,
                                            );
                                        })),
                                    ),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E740}",
                                "窗口预览适配",
                                "控制大图预览是否裁切".to_string(),
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .p(px(3.0))
                                    .rounded(px(8.0))
                                    .bg(p.seg_track)
                                    .child(
                                        seg_pill(
                                            "fit-cover",
                                            "铺满裁切",
                                            self.config.preview_fit == PreviewFit::Cover,
                                            p,
                                        )
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            this.action_set_preview_fit(PreviewFit::Cover, cx);
                                        })),
                                    )
                                    .child(
                                        seg_pill(
                                            "fit-contain",
                                            "完整显示",
                                            self.config.preview_fit == PreviewFit::Contain,
                                            p,
                                        )
                                        .on_click(cx.listener(|this, _ev, _window, cx| {
                                            this.action_set_preview_fit(PreviewFit::Contain, cx);
                                        })),
                                    ),
                                p,
                            )),
                    );
            }
            SettingsTab::Sources => {
                let mut daily_card = settings_group_card(p);
                for (i, mode) in [
                    SourceMode::Spotlight,
                    SourceMode::Bing,
                    SourceMode::Nasa,
                    SourceMode::Himawari,
                ]
                .into_iter()
                .enumerate()
                {
                    if i > 0 {
                        daily_card = daily_card.child(settings_divider(p));
                    }
                    let enabled = self.config.is_source_enabled(mode);
                    daily_card = daily_card.child(settings_row(
                        mode.icon(),
                        mode.label(),
                        mode.subtitle().to_string(),
                        div()
                            .id(SharedString::from(format!("toggle-src-{}", mode.key())))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.action_toggle_source(mode, cx);
                            }))
                            .child(toggle_switch(enabled, p)),
                        p,
                    ));
                }

                let mut more_card = settings_group_card(p);
                for (i, mode) in [
                    SourceMode::Wallhaven,
                    SourceMode::Unsplash,
                    SourceMode::Netbian,
                    SourceMode::PalaceMuseum,
                    SourceMode::Wikimedia,
                    SourceMode::Mixed,
                ]
                .into_iter()
                .enumerate()
                {
                    if i > 0 {
                        more_card = more_card.child(settings_divider(p));
                    }
                    let enabled = self.config.is_source_enabled(mode);
                    more_card = more_card.child(settings_row(
                        mode.icon(),
                        mode.label(),
                        mode.subtitle().to_string(),
                        div()
                            .id(SharedString::from(format!("toggle-src-{}", mode.key())))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.action_toggle_source(mode, cx);
                            }))
                            .child(toggle_switch(enabled, p)),
                        p,
                    ));
                }

                content = content
                    .child(settings_section_title("每日图源", p))
                    .child(daily_card)
                    .child(settings_section_title("更多图源", p))
                    .child(more_card)
                    .child(settings_section_title("快捷操作", p))
                    .child(settings_group_card(p).child(settings_row(
                        "\u{E777}",
                        "恢复全部图源",
                        "重新在侧栏和多源聚合中启用全部 10 个图源".to_string(),
                        settings_action_btn("set-enable-all-src", "全部启用", p).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.action_enable_all_sources(cx);
                            }),
                        ),
                        p,
                    )));
            }
            SettingsTab::Storage => {
                let mut dir_actions = div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .flex_shrink_0()
                    .child(
                        settings_action_btn("set-pick-dir", "选择文件夹…", p).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.action_pick_storage_dir(cx);
                            }),
                        ),
                    )
                    .child(settings_action_btn("set-open-dir", "打开位置", p).on_click(
                        cx.listener(move |_this, _ev, _window, _cx| {
                            wallpaper::open_in_explorer(&img_dir);
                        }),
                    ));
                if is_custom_dir {
                    dir_actions = dir_actions.child(
                        settings_action_btn("set-reset-dir", "恢复默认", p).on_click(cx.listener(
                            |this, _ev, _window, cx| {
                                this.action_reset_storage_dir(cx);
                            },
                        )),
                    );
                }

                content = content
                    .child(settings_section_title("文件位置", p))
                    .child(settings_group_card(p).child(settings_row(
                        "\u{E8B7}",
                        "壁纸保存位置",
                        img_dir_str,
                        dir_actions,
                        p,
                    )))
                    .child(settings_section_title("缓存与过滤", p))
                    .child(
                        settings_group_card(p)
                            .child(settings_row(
                                "\u{E823}",
                                "自动保留时长",
                                "超出天数且未收藏的旧壁纸将自动清理".to_string(),
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .p(px(3.0))
                                    .rounded(px(8.0))
                                    .bg(p.seg_track)
                                    .child(
                                        seg_pill("ret-7", "7 天", self.config.retention_days == 7, p)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.action_set_retention(7, cx);
                                            })),
                                    )
                                    .child(
                                        seg_pill("ret-14", "14 天", self.config.retention_days == 14, p)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.action_set_retention(14, cx);
                                            })),
                                    )
                                    .child(
                                        seg_pill("ret-30", "30 天", self.config.retention_days == 30, p)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.action_set_retention(30, cx);
                                            })),
                                    )
                                    .child(
                                        seg_pill("ret-90", "90 天", self.config.retention_days == 90, p)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.action_set_retention(90, cx);
                                            })),
                                    )
                                    .child(
                                        seg_pill("ret-0", "永久保留", self.config.retention_days == 0, p)
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.action_set_retention(0, cx);
                                            })),
                                    ),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E74D}",
                                "原图缓存占用",
                                format!("共 {} 张原图 · 约 {:.1} MB（已保护收藏与当前壁纸）", self.cache_count, cache_mb),
                                settings_action_btn("set-clear-cache", "清理非收藏旧图", p).on_click(
                                    cx.listener(|this, _ev, _window, cx| {
                                        this.action_clear_unused_cache(cx);
                                    }),
                                ),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{F0E2}",
                                "瀑布流缩略图缓存",
                                format!("共 {} 张缩略图 · 约 {:.1} MB", self.thumb_count, thumb_mb),
                                settings_action_btn("set-clear-thumbs", "清理缩略图", p).on_click(
                                    cx.listener(|this, _ev, _window, cx| {
                                        this.action_clear_thumbs(cx);
                                    }),
                                ),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E711}",
                                "已屏蔽壁纸（不喜欢）",
                                format!("当前共屏蔽 {} 张，将自动跳过不再显示", self.state.disliked.len()),
                                settings_action_btn("set-clear-disliked", "清空黑名单", p).on_click(
                                    cx.listener(|this, _ev, _window, cx| {
                                        this.action_clear_disliked(cx);
                                    }),
                                ),
                                p,
                            )),
                    );
            }
            SettingsTab::About => {
                content = content
                    .child(settings_section_title("快捷键速查", p))
                    .child(
                        settings_group_card(p)
                            .child(shortcut_row(SHORTCUT_DESKTOP, "设为桌面背景", p))
                            .child(settings_divider(p))
                            .child(shortcut_row(SHORTCUT_LOCK, "设为锁屏界面", p))
                            .child(settings_divider(p))
                            .child(shortcut_row(SHORTCUT_FAV, "收藏 / 取消收藏", p))
                            .child(settings_divider(p))
                            .child(shortcut_row(SHORTCUT_DISLIKE, "标记为不喜欢并切下一张", p))
                            .child(settings_divider(p))
                            .child(shortcut_row(SHORTCUT_SETTINGS, "打开 / 关闭设置", p))
                            .child(settings_divider(p))
                            .child(shortcut_row("G", "切换瀑布流 / 大图预览", p))
                            .child(settings_divider(p))
                            .child(shortcut_row("滚轮 / 方向键", "在大图预览中上下切图", p)),
                    )
                    .child(settings_section_title("应用信息", p))
                    .child(
                        settings_group_card(p)
                            .child(settings_row(
                                "\u{E946}",
                                "每日壁纸",
                                format!(
                                    "v{} · 10 大精选图源 · 无广告纯净体验 · 参考拾光与 Arke",
                                    env!("CARGO_PKG_VERSION")
                                ),
                                div(),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E943}",
                                "技术框架",
                                "Rust + GPUI 0.3.0 · Windows (WinHTTP/COM/WinRT) · macOS · Linux".to_string(),
                                div(),
                                p,
                            ))
                            .child(settings_divider(p))
                            .child(settings_row(
                                "\u{E8B7}",
                                "数据目录",
                                data_dir_str,
                                settings_action_btn("about-open-data", "打开目录", p).on_click(
                                    cx.listener(|_this, _ev, _window, _cx| {
                                        wallpaper::open_in_explorer(&data_dir());
                                    }),
                                ),
                                p,
                            )),
                    );
            }
        }

        div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(p.settings_bg)
            .child(top_bar)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .flex_row()
                    .child(nav_col)
                    .child(
                        div()
                            .id("settings-content-scroll")
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .overflow_y_scroll()
                            .px(px(36.0))
                            .py(px(26.0))
                            .child(content),
                    ),
            )
    }

    fn render_preview_view(
        &self,
        p: ThemePalette,
        is_maximized: bool,
        is_fullscreen: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mac_traffic = cfg!(target_os = "macos") && !is_fullscreen;
        let preview_entry = self.preview_entry().cloned();
        let preview_path = self.preview_path();
        let preview_file_str = preview_entry
            .as_ref()
            .map(|e| e.file_path.clone())
            .unwrap_or_default();
        let preview_is_desktop = !preview_file_str.is_empty()
            && self.state.active_paths.iter().any(|ap| ap == &preview_file_str);
        let preview_is_lock = !preview_file_str.is_empty()
            && self.state.active_lock_path == preview_file_str;
        let preview_is_fav = preview_entry
            .as_ref()
            .is_some_and(|e| self.state.is_favorite(e));
        let is_contain = self.config.preview_fit == PreviewFit::Contain;
        let is_per_mon = self.config.multi_monitor == MultiMonitorMode::PerMonitor;
        let mon_count = self.monitor_count.max(1);
        let detail_url = preview_entry
            .as_ref()
            .map(|e| e.detail_url.clone())
            .unwrap_or_default();

        let mut right_pane = div()
            .id("preview-pane")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(p.canvas_bg)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                if this.context_menu.take().is_some() {
                    cx.notify();
                }
                let now = Instant::now();
                if let Some(prev) = this.last_scroll
                    && now.duration_since(prev) < Duration::from_millis(180)
                {
                    return;
                }
                let dy = event.delta.pixel_delta(px(20.0)).y;
                if dy == px(0.0) {
                    return;
                }
                this.last_scroll = Some(now);
                this.action_step_preview(dy < px(0.0), cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _window, cx| {
                    this.context_menu = Some(ev.position);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseDownEvent, _window, cx| {
                    if this.context_menu.take().is_some() {
                        cx.notify();
                    }
                }),
            );

        if let Some(path) = preview_path {
            if is_contain {
                right_pane = right_pane.child(
                    div()
                        .size_full()
                        .pt(px(38.0))
                        .pb(px(74.0))
                        .px(px(20.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(path)
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .rounded(px(8.0)),
                        ),
                );
            } else {
                right_pane = right_pane.child(
                    img(path)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                );
            }
        } else {
            right_pane = right_pane.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.0))
                    .text_color(p.text_muted)
                    .child("滚动鼠标或点击左侧图源浏览 4K 壁纸"),
            );
        }

        let over_photo = !is_contain;
        let caption_group = div()
            .h(px(32.0))
            .flex()
            .items_center()
            .flex_shrink_0()
            .bg(if over_photo {
                p.cap_pill_bg
            } else {
                rgba(0x00000000)
            })
            .rounded_bl(px(if over_photo { 8.0 } else { 0.0 }))
            .child(caption_button("cap-min", "\u{E921}", false, over_photo, p).on_click(
                cx.listener(|_this, _ev, window, _cx| window.minimize_window()),
            ))
            .child(
                caption_button(
                    "cap-max",
                    if is_maximized { "\u{E923}" } else { "\u{E922}" },
                    false,
                    over_photo,
                    p,
                )
                .on_click(cx.listener(|_this, _ev, window, _cx| window.zoom_window())),
            )
            .child(caption_button("cap-close", "\u{E8BB}", true, over_photo, p).on_click(
                cx.listener(|this, _ev, window, cx| {
                    if this.config.close_to_tray {
                        window.remove_window();
                    } else {
                        tray::remove_tray_icon();
                        cx.quit();
                    }
                }),
            ));

        let mut top_overlay = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(if cfg!(target_os = "macos") {
                40.0
            } else {
                32.0
            }))
            .flex()
            .items_center();

        if self.sidebar_collapsed {
            top_overlay = top_overlay.child(
                div()
                    .id("btn-expand-sidebar")
                    .w(px(32.0))
                    .h(px(32.0))
                    .ml(px(if mac_traffic { 82.0 } else { 8.0 }))
                    .mt(px(if cfg!(target_os = "macos") { 0.0 } else { 6.0 }))
                    .rounded(px(6.0))
                    .bg(p.glass_bg)
                    .border_1()
                    .border_color(p.glass_border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .text_color(p.text_primary)
                    .cursor_pointer()
                    .hover(|s| s.border_color(p.accent))
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.context_menu = None;
                        this.sidebar_collapsed = false;
                        cx.notify();
                    }))
                    .child(fluent_icon("\u{E89F}", 13.0)),
            );
        }

        top_overlay = top_overlay.child(
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag),
        );
        if !cfg!(target_os = "macos") {
            top_overlay = top_overlay.child(caption_group);
        }

        let title_text = preview_entry
            .as_ref()
            .map(|e| e.title.clone())
            .unwrap_or_else(|| "每日壁纸".to_string());
        let copyright_text = preview_entry
            .as_ref()
            .map(|e| e.copyright.clone())
            .unwrap_or_default();

        let mut title_row = div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .truncate()
                    .child(SharedString::from(title_text)),
            );
        if preview_is_desktop {
            title_row = title_row.child(dot_pill_badge(
                "当前桌面",
                p.accent_warm,
                p.accent_soft,
                p.text_primary,
            ));
        }
        if preview_is_lock {
            title_row = title_row.child(pill_badge("锁屏", p.accent_soft, p.text_secondary));
        }
        if preview_is_fav {
            title_row = title_row.child(pill_badge("★ 已收藏", p.accent_warm_soft, p.accent_warm));
        }
        if !preview_is_desktop && !preview_is_lock && !preview_is_fav {
            title_row = title_row.child(pill_badge("滚轮切图 · 右键设置", p.pill_bg, p.text_muted));
        }

        let mut title_pill = div()
            .id("title-pill")
            .max_w(px(540.0))
            .px(px(16.0))
            .py(px(10.0))
            .rounded(px(12.0))
            .bg(p.glass_bg)
            .border_1()
            .border_color(p.glass_border)
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, if p.is_dark { 0.36 } else { 0.14 }),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(20.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(title_row);

        if !copyright_text.is_empty() {
            title_pill = title_pill.child(
                div()
                    .text_size(px(11.5))
                    .text_color(p.text_secondary)
                    .truncate()
                    .child(SharedString::from(copyright_text)),
            );
        }
        if !detail_url.is_empty() {
            title_pill = title_pill
                .cursor_pointer()
                .hover(|s| s.bg(p.card_solid))
                .on_click(cx.listener(move |_this, _ev, _window, _cx| {
                    wallpaper::open_url(&detail_url);
                }));
        }

        let mut right_actions = div().flex().items_center().gap(px(8.0));
        if is_per_mon && mon_count > 1 {
            for slot in 0..mon_count {
                let selected = self.selected_monitor == slot;
                let slot_path = self.state.active_paths.get(slot).cloned();
                right_actions = right_actions.child(
                    div()
                        .id(("mon-pill", slot))
                        .px(px(11.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .bg(if selected { p.accent_warm } else { p.glass_bg })
                        .border_1()
                        .border_color(p.glass_border)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if selected {
                            rgb(0xFFFFFF)
                        } else {
                            p.text_primary
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                            this.selected_monitor = slot;
                            if let Some(ref sp) = slot_path
                                && PathBuf::from(sp).is_file()
                            {
                                this.preview_file = Some(sp.clone());
                            }
                            cx.notify();
                        }))
                        .child(SharedString::from(format!("屏 {}", slot + 1))),
                );
            }
        }

        let bottom_overlay = div()
            .absolute()
            .bottom(px(18.0))
            .left(px(18.0))
            .right(px(18.0))
            .flex()
            .items_end()
            .justify_between()
            .gap(px(12.0))
            .child(title_pill)
            .child(right_actions);

        right_pane.child(top_overlay).child(bottom_overlay)
    }
}

impl Render for WallpaperView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let is_maximized = window.is_maximized();
        let is_fullscreen = window.is_fullscreen();
        let viewport = window.viewport_size();
        let in_preview = self.active_page == ActivePage::Preview;
        let is_per_mon = self.config.multi_monitor == MultiMonitorMode::PerMonitor;
        let is_contain = self.config.preview_fit == PreviewFit::Contain;
        let mon_count = self.monitor_count.max(1);
        let cur_img_dir = effective_images_dir(&self.config);
        let preview_entry = self.preview_entry().cloned();

        let right_content = match self.active_page {
            ActivePage::Preview => self
                .render_preview_view(p, is_maximized, is_fullscreen, cx)
                .into_any_element(),
            ActivePage::Waterfall => self
                .render_waterfall_view(p, viewport.width, is_maximized, is_fullscreen, cx)
                .into_any_element(),
            ActivePage::Settings => self
                .render_settings_view(p, is_maximized, is_fullscreen, cx)
                .into_any_element(),
        };

        let mut root = div()
            .id("root-window")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .relative()
            .overflow_hidden()
            .flex()
            .flex_row()
            .font_family(UI_FONT);
        if !self.sidebar_collapsed {
            root = root.child(self.render_sidebar(p, is_fullscreen, cx));
        }
        root = root.child(right_content);

        // --- Floating 拾光-style Fluent right-click context menu (Preview) ---
        if in_preview
            && let Some(pos) = self.context_menu
        {
            let menu_w = px(252.0);
            let menu_h = if is_per_mon && mon_count > 1 {
                px(444.0)
            } else {
                px(408.0)
            };
            let max_x = (viewport.width - menu_w - px(8.0)).max(px(8.0));
            let max_y = (viewport.height - menu_h - px(8.0)).max(px(8.0));
            let mx = pos.x.max(px(8.0)).min(max_x);
            let my = pos.y.max(px(8.0)).min(max_y);

            let detail_url = preview_entry
                .as_ref()
                .map(|e| e.detail_url.clone())
                .unwrap_or_default();
            let has_detail = !detail_url.is_empty();
            let is_fav = preview_entry
                .as_ref()
                .is_some_and(|e| self.state.is_favorite(e));
            let cur_slot = self.selected_monitor;
            let open_dir_ctx = cur_img_dir.clone();
            let entry_for_lock = preview_entry.clone();
            let entry_for_fav = preview_entry.clone();
            let entry_for_dis = preview_entry;

            let mut menu_card = div()
                .id("ctx-menu-card")
                .absolute()
                .left(mx)
                .top(my)
                .w(menu_w)
                .p(px(6.0))
                .rounded(px(10.0))
                .bg(p.menu_bg)
                .border_1()
                .border_color(p.menu_border)
                .shadow(vec![BoxShadow {
                    color: p.menu_shadow,
                    offset: point(px(0.0), px(8.0)),
                    blur_radius: px(24.0),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_this, _ev: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|_this, _ev: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(2.0))
                        .pb(px(4.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(menu_icon_btn("ctx-prev", "\u{E72B}", true, p).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.context_menu = None;
                                this.action_step_preview(false, cx);
                            }),
                        ))
                        .child(menu_icon_btn("ctx-next", "\u{E72A}", true, p).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.context_menu = None;
                                this.action_step_preview(true, cx);
                            }),
                        ))
                        .child(menu_icon_btn("ctx-fetch", "\u{E72C}", true, p).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.context_menu = None;
                                this.action_fetch_preview(cx);
                            }),
                        ))
                        .child(menu_icon_btn("ctx-wf", "\u{F0E2}", true, p).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.context_menu = None;
                                let src = this.config.source;
                                this.load_gallery(
                                    GalleryFilter::Online(src),
                                    this.gallery_items.is_empty(),
                                    cx,
                                );
                            }),
                        ))
                        .child(menu_icon_btn("ctx-dir", "\u{E8B7}", true, p).on_click(
                            cx.listener(move |this, _ev, _window, _cx| {
                                this.context_menu = None;
                                wallpaper::open_in_explorer(&open_dir_ctx);
                            }),
                        ))
                        .child(if has_detail {
                            menu_icon_btn("ctx-url", "\u{E8A7}", true, p).on_click(cx.listener(
                                move |this, _ev, _window, _cx| {
                                    this.context_menu = None;
                                    wallpaper::open_url(&detail_url);
                                },
                            ))
                        } else {
                            menu_icon_btn("ctx-url-dis", "\u{E8A7}", false, p)
                        }),
                )
                .child(div().w_full().h(px(1.0)).my(px(2.0)).bg(p.divider));

            if is_per_mon && mon_count > 1 {
                menu_card = menu_card
                    .child(
                        menu_row(
                            "ctx-apply-one",
                            "\u{E7F4}",
                            format!("设为当前屏背景 (屏 {})", cur_slot + 1),
                            SHORTCUT_DESKTOP,
                            false,
                            true,
                            p,
                        )
                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                            this.context_menu = None;
                            this.action_apply_preview_to_desktop(cur_slot, cx);
                        })),
                    )
                    .child(
                        menu_row(
                            "ctx-apply-all",
                            "\u{E7F4}",
                            "设为所有屏幕背景".to_string(),
                            "",
                            false,
                            false,
                            p,
                        )
                        .on_click(cx.listener(|this, _ev, _window, cx| {
                            this.context_menu = None;
                            this.action_apply_preview_to_all(cx);
                        })),
                    );
            } else {
                menu_card = menu_card.child(
                    menu_row(
                        "ctx-apply-bg",
                        "\u{E7F4}",
                        "设为桌面背景".to_string(),
                        SHORTCUT_DESKTOP,
                        false,
                        true,
                        p,
                    )
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.context_menu = None;
                        this.action_apply_preview_to_desktop(0, cx);
                    })),
                );
            }

            menu_card = menu_card
                .child(
                    menu_row(
                        "ctx-lock",
                        "\u{E72E}",
                        "设为锁屏界面".to_string(),
                        SHORTCUT_LOCK,
                        false,
                        false,
                        p,
                    )
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.context_menu = None;
                        if let Some(ref e) = entry_for_lock {
                            this.action_apply_lock_screen(e.clone(), cx);
                        }
                    })),
                )
                .child(
                    menu_row(
                        "ctx-fav",
                        if is_fav { "\u{E735}" } else { "\u{E734}" },
                        if is_fav {
                            "取消收藏".to_string()
                        } else {
                            "添加到收藏夹".to_string()
                        },
                        SHORTCUT_FAV,
                        false,
                        false,
                        p,
                    )
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.context_menu = None;
                        if let Some(ref e) = entry_for_fav {
                            this.action_toggle_favorite(e.clone(), cx);
                        }
                    })),
                )
                .child(
                    menu_row(
                        "ctx-dislike",
                        "\u{E711}",
                        "标记为不喜欢".to_string(),
                        SHORTCUT_DISLIKE,
                        false,
                        false,
                        p,
                    )
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.context_menu = None;
                        if let Some(ref e) = entry_for_dis {
                            this.action_dislike_entry(e.clone(), cx);
                        }
                    })),
                )
                .child(div().w_full().h(px(1.0)).my(px(2.0)).bg(p.divider))
                .child(
                    menu_row(
                        "ctx-open-wf",
                        "\u{F0E2}",
                        "打开瀑布流图库".to_string(),
                        "G",
                        false,
                        false,
                        p,
                    )
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.context_menu = None;
                        let src = this.config.source;
                        this.load_gallery(
                            GalleryFilter::Online(src),
                            this.gallery_items.is_empty(),
                            cx,
                        );
                    })),
                )
                .child(
                    menu_row(
                        "ctx-toggle-sidebar",
                        if self.sidebar_collapsed {
                            "\u{E89F}"
                        } else {
                            "\u{E8A0}"
                        },
                        if self.sidebar_collapsed {
                            "展开侧边栏".to_string()
                        } else {
                            "收起侧边栏".to_string()
                        },
                        "",
                        false,
                        false,
                        p,
                    )
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.context_menu = None;
                        this.sidebar_collapsed = !this.sidebar_collapsed;
                        cx.notify();
                    })),
                )
                .child(
                    menu_row(
                        "ctx-toggle-fit",
                        "",
                        "完整显示（不裁切）".to_string(),
                        "",
                        is_contain,
                        false,
                        p,
                    )
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.context_menu = None;
                        this.action_toggle_preview_fit(cx);
                    })),
                )
                .child(
                    menu_row(
                        "ctx-toggle-mon",
                        "",
                        "各屏独立壁纸".to_string(),
                        "",
                        is_per_mon,
                        false,
                        p,
                    )
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.context_menu = None;
                        this.action_toggle_monitor_mode(cx);
                    })),
                )
                .child(div().w_full().h(px(1.0)).my(px(2.0)).bg(p.divider))
                .child(
                    menu_row(
                        "ctx-open-settings",
                        "\u{E713}",
                        "打开设置…".to_string(),
                        "",
                        false,
                        false,
                        p,
                    )
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.context_menu = None;
                        this.refresh_cache_stats();
                        this.active_page = ActivePage::Settings;
                        cx.notify();
                    })),
                );

            let backdrop = div()
                .id("ctx-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev: &MouseDownEvent, _window, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, ev: &MouseDownEvent, _window, cx| {
                        this.context_menu = Some(ev.position);
                        cx.notify();
                    }),
                );

            root = root.child(backdrop).child(menu_card);
        }

        root
    }
}

fn format_interval(mins: u32) -> String {
    match mins {
        60 => "1 小时".to_string(),
        120 => "2 小时".to_string(),
        m => format!("{m} 分钟"),
    }
}

fn format_retention(days: u32) -> String {
    if days == 0 {
        "永久保留".to_string()
    } else {
        format!("{days} 天")
    }
}

fn sidebar_section_label(text: &'static str, p: ThemePalette) -> gpui::Div {
    div()
        .pt(px(10.0))
        .pb(px(2.0))
        .px(px(2.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted)
        .child(text)
}

fn sidebar_action_card(
    id: impl Into<gpui::ElementId>,
    glyph: &'static str,
    title: &'static str,
    subtitle: String,
    p: ThemePalette,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(8.0))
        .bg(if active { p.card_hover } else { p.card_bg })
        .border_1()
        .border_color(if active {
            p.card_border_active
        } else {
            p.card_border
        })
        .cursor_pointer()
        .hover(move |s| s.bg(p.card_hover).border_color(p.card_border_active))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .min_w(px(0.0))
                .flex_1()
                .child(
                    div()
                        .w(px(18.0))
                        .h(px(18.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(if active { p.accent } else { p.text_secondary })
                        .flex_shrink_0()
                        .child(fluent_icon(glyph, 13.5)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.5))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(p.text_primary)
                                .truncate()
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(p.text_muted)
                                .truncate()
                                .child(SharedString::from(subtitle)),
                        ),
                ),
        )
}

fn chevron(p: ThemePalette) -> gpui::Div {
    div()
        .text_color(p.text_muted)
        .flex_shrink_0()
        .child(fluent_icon("\u{E76C}", 9.5))
}

fn card_quick_btn(
    id: (&'static str, usize),
    glyph: &'static str,
    color: gpui::Rgba,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(5.0))
        .bg(rgba(0xFFFFFF18))
        .flex()
        .items_center()
        .justify_center()
        .text_color(color)
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xFFFFFF38)))
        .child(fluent_icon(glyph, 11.5))
}

fn pill_badge(label: &'static str, bg: gpui::Rgba, fg: gpui::Rgba) -> gpui::Div {
    div()
        .px(px(7.0))
        .py(px(1.5))
        .rounded(px(999.0))
        .bg(bg)
        .text_size(px(10.5))
        .text_color(fg)
        .flex_shrink_0()
        .child(label)
}

fn dot_pill_badge(
    label: &'static str,
    dot_color: gpui::Rgba,
    bg: gpui::Rgba,
    fg: gpui::Rgba,
) -> gpui::Div {
    div()
        .px(px(7.5))
        .py(px(1.5))
        .rounded(px(999.0))
        .bg(bg)
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .flex_shrink_0()
        .child(
            div()
                .w(px(5.0))
                .h(px(5.0))
                .rounded_full()
                .bg(dot_color)
                .flex_shrink_0(),
        )
        .child(label)
}

fn shortcut_row(key: &'static str, desc: &'static str, p: ThemePalette) -> gpui::Div {
    div()
        .w_full()
        .px(px(18.0))
        .py(px(11.0))
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(13.0))
                .text_color(p.text_primary)
                .child(desc),
        )
        .child(
            div()
                .px(px(9.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .bg(p.pill_bg)
                .border_1()
                .border_color(p.card_border)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_secondary)
                .child(key),
        )
}

fn settings_section_title(title: &'static str, p: ThemePalette) -> gpui::Div {
    div()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_secondary)
        .pt(px(4.0))
        .mb(px(-10.0))
        .child(title)
}

fn settings_group_card(p: ThemePalette) -> gpui::Div {
    div()
        .w_full()
        .rounded(px(10.0))
        .bg(p.card_solid)
        .border_1()
        .border_color(p.card_border)
        .flex()
        .flex_col()
        .overflow_hidden()
}

fn settings_divider(p: ThemePalette) -> gpui::Div {
    div().w_full().h(px(1.0)).bg(p.divider)
}

fn settings_row(
    glyph: &'static str,
    title: &'static str,
    subtitle: String,
    control: impl IntoElement,
    p: ThemePalette,
) -> gpui::Div {
    div()
        .w_full()
        .px(px(18.0))
        .py(px(14.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .min_w(px(0.0))
                .flex_1()
                .child(
                    div()
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.text_secondary)
                        .flex_shrink_0()
                        .child(fluent_icon(glyph, 15.0)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.text_muted)
                                .truncate()
                                .child(SharedString::from(subtitle)),
                        ),
                ),
        )
        .child(control)
}

fn seg_pill(
    id: &'static str,
    label: &'static str,
    active: bool,
    p: ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(9.0))
        .py(px(4.5))
        .rounded(px(6.0))
        .bg(if active {
            p.seg_active
        } else {
            rgba(0x00000000)
        })
        .border_1()
        .border_color(if active {
            p.card_border
        } else {
            rgba(0x00000000)
        })
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            p.text_primary
        } else {
            p.text_secondary
        })
        .cursor_pointer()
        .hover(move |s| {
            if active {
                s
            } else {
                s.bg(p.nav_hover)
            }
        })
        .child(label)
}

fn settings_action_btn(
    id: &'static str,
    label: &'static str,
    p: ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(p.pill_bg)
        .border_1()
        .border_color(p.card_border)
        .text_size(px(12.0))
        .text_color(p.text_primary)
        .cursor_pointer()
        .flex_shrink_0()
        .hover(move |s| s.bg(p.pill_hover))
        .child(label)
}

fn toggle_switch(on: bool, p: ThemePalette) -> gpui::Div {
    let track_bg = if on { p.accent_warm } else { p.toggle_off };
    let knob = if on {
        div()
            .w(px(14.0))
            .h(px(14.0))
            .rounded_full()
            .bg(rgb(0xFFFFFF))
            .ml_auto()
    } else {
        div()
            .w(px(14.0))
            .h(px(14.0))
            .rounded_full()
            .bg(rgb(0xFFFFFF))
            .mr_auto()
    };
    div()
        .w(px(38.0))
        .h(px(20.0))
        .px(px(3.0))
        .rounded_full()
        .bg(track_bg)
        .flex()
        .items_center()
        .flex_shrink_0()
        .child(knob)
}

fn compact_toggle_switch(on: bool, p: ThemePalette) -> gpui::Div {
    let track_bg = if on { p.accent_warm } else { p.toggle_off };
    let knob = if on {
        div()
            .w(px(12.0))
            .h(px(12.0))
            .rounded_full()
            .bg(rgb(0xFFFFFF))
            .ml_auto()
    } else {
        div()
            .w(px(12.0))
            .h(px(12.0))
            .rounded_full()
            .bg(rgb(0xFFFFFF))
            .mr_auto()
    };
    div()
        .w(px(32.0))
        .h(px(18.0))
        .px(px(3.0))
        .rounded_full()
        .bg(track_bg)
        .flex()
        .items_center()
        .flex_shrink_0()
        .child(knob)
}

#[cfg(target_os = "windows")]
fn fluent_icon(glyph: &'static str, size: f32) -> gpui::Div {
    div()
        .font_family("Segoe Fluent Icons")
        .text_size(px(size))
        .line_height(px(size))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(glyph)
}

#[cfg(not(target_os = "windows"))]
fn map_unicode_icon(glyph: &'static str) -> &'static str {
    match glyph {
        "\u{E7F4}" => "▣",
        "\u{EB9F}" => "◫",
        "\u{E734}" => "☆",
        "\u{E735}" => "★",
        "\u{E774}" => "◎",
        "\u{E8B9}" => "▤",
        "\u{E722}" => "◉",
        "\u{E80F}" => "⌂",
        "\u{E81E}" => "◈",
        "\u{E895}" => "⇄",
        "\u{E72E}" => "⚿",
        "\u{E8B7}" => "▱",
        "\u{E71D}" => "⊞",
        "\u{F0E2}" => "▦",
        "\u{E8A0}" => "◧",
        "\u{E89F}" => "◨",
        "\u{E713}" => "⚙",
        "\u{E72C}" => "↻",
        "\u{E740}" => "⤢",
        "\u{E921}" => "−",
        "\u{E922}" => "□",
        "\u{E923}" => "❐",
        "\u{E8BB}" => "×",
        "\u{E72B}" => "‹",
        "\u{E72A}" => "›",
        "\u{E76C}" => "›",
        "\u{E8A7}" => "↗",
        "\u{E73E}" => "✓",
        "\u{E711}" => "✕",
        "\u{E7E8}" => "⏻",
        "\u{E7E7}" => "◫",
        "\u{E823}" => "◷",
        "\u{E916}" => "⏱",
        "\u{E777}" => "↺",
        "\u{E790}" => "◐",
        "\u{E74D}" => "⌫",
        "\u{E946}" => "ⓘ",
        "\u{E943}" => "◇",
        other => other,
    }
}

#[cfg(not(target_os = "windows"))]
fn fluent_icon(glyph: &'static str, size: f32) -> gpui::Div {
    div()
        .text_size(px(size))
        .line_height(px(size))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(map_unicode_icon(glyph))
}

fn header_icon_btn(
    id: &'static str,
    glyph: &'static str,
    p: ThemePalette,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(28.0))
        .h(px(28.0))
        .rounded(px(6.0))
        .bg(if active { p.accent_soft } else { p.icon_btn_bg })
        .border_1()
        .border_color(if active {
            p.card_border
        } else {
            rgba(0x00000000)
        })
        .flex()
        .items_center()
        .justify_center()
        .text_color(p.text_primary)
        .cursor_pointer()
        .hover(move |s| s.bg(p.nav_hover))
        .child(fluent_icon(glyph, 12.5))
}

fn caption_button(
    id: &'static str,
    label: &'static str,
    is_close: bool,
    over_photo: bool,
    p: ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = if is_close {
        rgba(0xC42B1CFF)
    } else if over_photo {
        p.cap_hover_photo
    } else {
        p.cap_hover
    };
    let rest_fg = p.text_primary;
    div()
        .id(id)
        .w(px(46.0))
        .h(px(32.0))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x00000000))
        .text_color(rest_fg)
        .cursor_pointer()
        .hover(move |s| {
            let s = s.bg(hover_bg);
            if is_close {
                s.text_color(rgb(0xFFFFFF))
            } else {
                s
            }
        })
        .child(fluent_icon(label, 10.0))
}

fn menu_icon_btn(
    id: &'static str,
    glyph: &'static str,
    enabled: bool,
    p: ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    let mut el = div()
        .id(id)
        .w(px(34.0))
        .h(px(28.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .text_color(if enabled {
            p.text_primary
        } else {
            p.text_muted
        })
        .child(fluent_icon(glyph, 12.5));
    if enabled {
        el = el.cursor_pointer().hover(move |s| s.bg(p.nav_hover));
    }
    el
}

fn menu_row(
    id: &'static str,
    icon_glyph: &'static str,
    label: String,
    shortcut: &'static str,
    checked: bool,
    primary: bool,
    p: ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    let lead_glyph = if checked { "\u{E73E}" } else { icon_glyph };
    let lead_color = if checked {
        p.accent_warm
    } else if primary {
        p.text_primary
    } else {
        p.text_secondary
    };
    div()
        .id(id)
        .w_full()
        .px(px(10.0))
        .py(px(6.5))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(p.nav_hover))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(9.0))
                .text_size(px(12.5))
                .font_weight(if primary {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(p.text_primary)
                .child(
                    div()
                        .w(px(15.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(lead_color)
                        .flex_shrink_0()
                        .child(if lead_glyph.is_empty() {
                            div().w(px(12.0)).h(px(12.0))
                        } else {
                            fluent_icon(lead_glyph, 12.0)
                        }),
                )
                .child(SharedString::from(label)),
        )
        .child(if shortcut.is_empty() {
            div()
        } else {
            div()
                .text_size(px(10.5))
                .text_color(p.text_muted)
                .child(shortcut)
        })
}
