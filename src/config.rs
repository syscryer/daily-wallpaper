use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::theme::ThemeMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SourceMode {
    Spotlight,
    #[default]
    Bing,
    Nasa,
    Himawari,
    Wallhaven,
    Unsplash,
    Netbian,
    PalaceMuseum,
    Wikimedia,
    Mixed,
}

impl SourceMode {
    pub const ALL: [Self; 10] = [
        Self::Spotlight,
        Self::Bing,
        Self::Nasa,
        Self::Himawari,
        Self::Wallhaven,
        Self::Unsplash,
        Self::Netbian,
        Self::PalaceMuseum,
        Self::Wikimedia,
        Self::Mixed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Spotlight => "Windows 聚焦",
            Self::Bing => "必应每日一图",
            Self::Nasa => "NASA 影像库",
            Self::Himawari => "向日葵实时地球",
            Self::Wallhaven => "Wallhaven",
            Self::Unsplash => "Unsplash 精选",
            Self::Netbian => "彼岸图网",
            Self::PalaceMuseum => "故宫博物院",
            Self::Wikimedia => "维基精选风光",
            Self::Mixed => "多源聚合",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Spotlight => "聚焦 4K",
            Self::Bing => "必应 4K",
            Self::Nasa => "NASA",
            Self::Himawari => "向日葵",
            Self::Wallhaven => "Wallhaven",
            Self::Unsplash => "Unsplash",
            Self::Netbian => "彼岸图网",
            Self::PalaceMuseum => "故宫 4K",
            Self::Wikimedia => "Wikimedia",
            Self::Mixed => "聚合",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Spotlight => "一次浏览一张照片来探索世界",
            Self::Bing => "每天发现一个新地方",
            Self::Nasa => "NASA 官方航天与星云影像库",
            Self::Himawari => "实时合成地球卫星视图",
            Self::Wallhaven => "精选高分辨率壁纸社区",
            Self::Unsplash => "精选高质量摄影作品",
            Self::Netbian => "4K 高清壁纸（公开高清图）",
            Self::PalaceMuseum => "一座特殊的博物馆 · 官方 4K",
            Self::Wikimedia => "维基共享资源精选风景",
            Self::Mixed => "聚合多源 4K 每日推荐",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Spotlight => "\u{E7F4}",
            Self::Bing => "\u{EB9F}",
            Self::Nasa => "\u{E734}",
            Self::Himawari => "\u{E774}",
            Self::Wallhaven => "\u{E8B9}",
            Self::Unsplash => "\u{E722}",
            Self::Netbian => "\u{E8B9}",
            Self::PalaceMuseum => "\u{E80F}",
            Self::Wikimedia => "\u{E81E}",
            Self::Mixed => "\u{E895}",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Spotlight => "Spotlight",
            Self::Bing => "Bing",
            Self::Nasa => "NASA",
            Self::Himawari => "Himawari",
            Self::Wallhaven => "Wallhaven",
            Self::Unsplash => "Unsplash",
            Self::Netbian => "Netbian",
            Self::PalaceMuseum => "PalaceMuseum",
            Self::Wikimedia => "Wikimedia",
            Self::Mixed => "Mixed",
        }
    }

    pub fn supports_sort(self) -> bool {
        matches!(self, Self::Wallhaven | Self::Mixed)
    }

    pub fn supports_category(self) -> bool {
        matches!(
            self,
            Self::Wallhaven | Self::Nasa | Self::Netbian | Self::Mixed
        )
    }

    pub fn supports_pagination(self) -> bool {
        matches!(
            self,
            Self::Spotlight
                | Self::Wallhaven
                | Self::Unsplash
                | Self::Nasa
                | Self::Netbian
                | Self::PalaceMuseum
                | Self::Mixed
                | Self::Wikimedia
        )
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SortOrder {
    Latest,
    #[default]
    Popular,
    Random,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SourceCategory {
    #[default]
    All,
    General,
    Anime,
    People,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MultiMonitorMode {
    #[default]
    Same,
    PerMonitor,
}

impl MultiMonitorMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Same => Self::PerMonitor,
            Self::PerMonitor => Self::Same,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PreviewFit {
    Contain,
    #[default]
    Cover,
}

impl PreviewFit {
    pub fn label(self) -> &'static str {
        match self {
            Self::Contain => "完整显示",
            Self::Cover => "铺满裁切",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Contain => Self::Cover,
            Self::Cover => Self::Contain,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ProxyMode {
    #[default]
    System,
    OverseasOnly,
    Direct,
}

impl ProxyMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::OverseasOnly => "仅海外代理",
            Self::Direct => "强制直连",
        }
    }
}

fn default_enabled_sources() -> Vec<SourceMode> {
    SourceMode::ALL.to_vec()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub source: SourceMode,
    pub lock_source: SourceMode,
    pub multi_monitor: MultiMonitorMode,
    pub preview_fit: PreviewFit,
    pub sort_order: SortOrder,
    pub category: SourceCategory,
    pub theme: ThemeMode,
    pub auto_daily: bool,
    pub lock_auto: bool,
    pub autostart: bool,
    pub close_to_tray: bool,
    pub check_interval_mins: u32,
    pub retention_days: u32,
    pub storage_dir: String,
    pub proxy_mode: ProxyMode,
    #[serde(default = "default_enabled_sources")]
    pub enabled_sources: Vec<SourceMode>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            source: SourceMode::Bing,
            lock_source: SourceMode::Spotlight,
            multi_monitor: MultiMonitorMode::Same,
            preview_fit: PreviewFit::Cover,
            sort_order: SortOrder::Popular,
            category: SourceCategory::All,
            theme: ThemeMode::Light,
            auto_daily: true,
            lock_auto: false,
            autostart: false,
            close_to_tray: cfg!(any(target_os = "windows", target_os = "macos")),
            check_interval_mins: 30,
            retention_days: 14,
            storage_dir: String::new(),
            proxy_mode: ProxyMode::System,
            enabled_sources: default_enabled_sources(),
        }
    }
}

impl AppConfig {
    pub fn is_source_enabled(&self, mode: SourceMode) -> bool {
        self.enabled_sources.is_empty() || self.enabled_sources.contains(&mode)
    }

    pub fn toggle_source(&mut self, mode: SourceMode) -> bool {
        if self.enabled_sources.is_empty() {
            self.enabled_sources = SourceMode::ALL.to_vec();
        }
        if let Some(pos) = self.enabled_sources.iter().position(|&m| m == mode) {
            if self.enabled_sources.len() <= 1 {
                return false;
            }
            self.enabled_sources.remove(pos);
        } else {
            self.enabled_sources.push(mode);
        }
        true
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct WallpaperEntry {
    pub id: String,
    pub source: String,
    pub title: String,
    pub copyright: String,
    pub detail_url: String,
    pub image_url: String,
    pub thumb_url: String,
    pub file_path: String,
    pub thumb_path: String,
    pub width: u32,
    pub height: u32,
    pub date: String,
}

impl WallpaperEntry {
    pub fn display_thumb(&self) -> Option<PathBuf> {
        if !self.thumb_path.is_empty() {
            let p = PathBuf::from(&self.thumb_path);
            if p.is_file() {
                return Some(p);
            }
        }
        if !self.file_path.is_empty() {
            let p = PathBuf::from(&self.file_path);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }

    pub fn resolution_label(&self) -> String {
        if self.width > 0 && self.height > 0 {
            if self.width >= 3800 {
                format!("4K · {}×{}", self.width, self.height)
            } else {
                format!("{}×{}", self.width, self.height)
            }
        } else {
            "高清".to_string()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppState {
    pub last_date: String,
    pub last_lock_date: String,
    pub bing_idx: usize,
    pub active_paths: Vec<String>,
    pub active_lock_path: String,
    pub current_entry: Option<WallpaperEntry>,
    pub history: Vec<WallpaperEntry>,
    pub favorites: Vec<WallpaperEntry>,
    pub disliked: Vec<String>,
}

impl AppState {
    pub fn is_favorite(&self, entry: &WallpaperEntry) -> bool {
        self.favorites
            .iter()
            .any(|f| (!f.image_url.is_empty() && f.image_url == entry.image_url) || f.file_path == entry.file_path)
    }

    pub fn is_disliked(&self, image_url: &str, file_path: &str) -> bool {
        self.disliked.iter().any(|d| {
            (!image_url.is_empty() && d == image_url) || (!file_path.is_empty() && d == file_path)
        })
    }

    pub fn protected_paths(&self) -> Vec<String> {
        let mut keep = self.active_paths.clone();
        if !self.active_lock_path.is_empty() {
            keep.push(self.active_lock_path.clone());
        }
        for fav in &self.favorites {
            if !fav.file_path.is_empty() {
                keep.push(fav.file_path.clone());
            }
        }
        keep
    }
}

#[cfg(target_os = "windows")]
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("DailyWallpaper")
}

#[cfg(target_os = "macos")]
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("DailyWallpaper")
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn data_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("daily-wallpaper");
    }
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".local").join("share").join("daily-wallpaper"))
        .unwrap_or_else(|| PathBuf::from(".").join("daily-wallpaper"))
}

pub fn default_images_dir() -> PathBuf {
    data_dir().join("images")
}

pub fn thumbs_dir() -> PathBuf {
    data_dir().join("thumbs")
}

pub fn effective_images_dir(cfg: &AppConfig) -> PathBuf {
    let trimmed = cfg.storage_dir.trim();
    if trimmed.is_empty() {
        default_images_dir()
    } else {
        PathBuf::from(trimmed)
    }
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn history_path() -> PathBuf {
    data_dir().join("history.json")
}

pub fn ensure_dirs_for(cfg: &AppConfig) -> Result<(), String> {
    fs::create_dir_all(data_dir()).map_err(|e| format!("创建配置目录失败: {e}"))?;
    fs::create_dir_all(thumbs_dir()).map_err(|e| format!("创建缩略图目录失败: {e}"))?;
    fs::create_dir_all(effective_images_dir(cfg)).map_err(|e| format!("创建壁纸目录失败: {e}"))
}

pub fn cache_stats(dir: &Path) -> (usize, u64) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut count = 0usize;
    let mut bytes = 0u64;
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp")
            && let Ok(meta) = entry.metadata()
        {
            count += 1;
            bytes += meta.len();
        }
    }
    (count, bytes)
}

pub fn clear_unused_cache(dir: &Path, keep_paths: &[String]) -> (usize, u64) {
    let keep: HashSet<String> = keep_paths
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let Ok(read_dir) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut removed = 0usize;
    let mut freed = 0u64;
    for entry in read_dir.flatten() {
        let path = entry.path();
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
        let key = path.to_string_lossy().to_ascii_lowercase();
        if keep.contains(&key) {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if fs::remove_file(&path).is_ok() {
            removed += 1;
            freed += size;
        }
    }
    (removed, freed)
}

pub fn clear_thumbs_cache() -> (usize, u64) {
    clear_unused_cache(&thumbs_dir(), &[])
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(cfg) = serde_json::from_str::<AppConfig>(&raw)
    {
        return cfg;
    }
    AppConfig::default()
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    ensure_dirs_for(cfg)?;
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    atomic_write(&config_path(), json.as_bytes())
}

pub fn load_state() -> AppState {
    let path = history_path();
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(mut state) = serde_json::from_str::<AppState>(&raw)
    {
        state
            .history
            .retain(|entry| Path::new(&entry.file_path).is_file());
        state
            .favorites
            .retain(|entry| Path::new(&entry.file_path).is_file() || !entry.image_url.is_empty());
        return state;
    }

    let legacy = data_dir().join("state.json");
    if let Ok(raw) = fs::read_to_string(&legacy)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
    {
        let last_file = val
            .get("lastFile")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if !last_file.is_empty() && Path::new(&last_file).is_file() {
            let entry = WallpaperEntry {
                id: last_file.clone(),
                source: val
                    .get("source")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Bing")
                    .to_string(),
                title: val
                    .get("lastTitle")
                    .and_then(|v| v.as_str())
                    .unwrap_or("今日壁纸")
                    .to_string(),
                copyright: val
                    .get("lastCopyright")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                detail_url: String::new(),
                image_url: val
                    .get("lastUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                thumb_url: String::new(),
                file_path: last_file.clone(),
                thumb_path: String::new(),
                width: 3840,
                height: 2160,
                date: val
                    .get("lastDate")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
            };
            return AppState {
                last_date: entry.date.clone(),
                bing_idx: val.get("bingIdx").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                active_paths: vec![last_file],
                current_entry: Some(entry.clone()),
                history: vec![entry],
                ..Default::default()
            };
        }
    }

    AppState::default()
}

pub fn save_state(state: &AppState) -> Result<(), String> {
    fs::create_dir_all(data_dir()).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    atomic_write(&history_path(), json.as_bytes())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| format!("写入临时文件失败: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("替换文件失败: {e}")
    })
}

pub fn today_string() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

pub fn hash_short(input: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in input.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:012x}")[..12].to_string()
}
