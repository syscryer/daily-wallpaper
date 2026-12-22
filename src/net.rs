use std::collections::HashSet;
#[cfg(target_os = "windows")]
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, SystemTime};

use image::{Rgb, RgbImage, imageops};
#[cfg(target_os = "windows")]
use windows::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_INTERNET_SCHEME_HTTPS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts,
};
#[cfg(target_os = "windows")]
use windows::core::{PCWSTR, PWSTR};

use crate::config::{ProxyMode, SortOrder, SourceCategory, hash_short, thumbs_dir, today_string};

const MIN_IMAGE_BYTES: u64 = 32_768;
const MIN_THUMB_BYTES: u64 = 2_048;

#[derive(Debug, Clone)]
pub struct RemoteWallpaper {
    pub source: String,
    pub title: String,
    pub copyright: String,
    pub detail_url: String,
    pub image_url: String,
    pub thumb_url: String,
    pub date: String,
    pub width: u32,
    pub height: u32,
    pub file_path: PathBuf,
    pub thumb_path: PathBuf,
}

#[cfg(target_os = "windows")]
struct WinHttpHandle(*mut c_void);

#[cfg(target_os = "windows")]
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[cfg(target_os = "windows")]
struct SharedSession(*mut c_void);
#[cfg(target_os = "windows")]
unsafe impl Send for SharedSession {}
#[cfg(target_os = "windows")]
unsafe impl Sync for SharedSession {}

static PROXY_MODE: AtomicU8 = AtomicU8::new(0); // 0=System, 1=OverseasOnly, 2=Direct
#[cfg(target_os = "windows")]
static SESSION_PROXY: OnceLock<SharedSession> = OnceLock::new();
#[cfg(target_os = "windows")]
static SESSION_DIRECT: OnceLock<SharedSession> = OnceLock::new();

#[cfg(not(target_os = "windows"))]
static AGENT_PROXY: OnceLock<ureq::Agent> = OnceLock::new();
#[cfg(not(target_os = "windows"))]
static AGENT_DIRECT: OnceLock<ureq::Agent> = OnceLock::new();

const WINHTTP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

pub fn set_proxy_mode(mode: ProxyMode) {
    let v = match mode {
        ProxyMode::System => 0,
        ProxyMode::OverseasOnly => 1,
        ProxyMode::Direct => 2,
    };
    PROXY_MODE.store(v, Ordering::Relaxed);
}

fn current_proxy_mode() -> ProxyMode {
    match PROXY_MODE.load(Ordering::Relaxed) {
        1 => ProxyMode::OverseasOnly,
        2 => ProxyMode::Direct,
        _ => ProxyMode::System,
    }
}

fn is_domestic_direct_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    ["bing.com", "dpm.org.cn", "netbian.com", "hitokoto.cn"]
        .iter()
        .any(|d| lower == *d || lower.ends_with(&format!(".{d}")))
}

#[cfg(target_os = "windows")]
fn get_direct_session() -> *mut c_void {
    SESSION_DIRECT
        .get_or_init(|| {
            let ua = to_wide_null(WINHTTP_UA);
            let h = unsafe {
                let h = WinHttpOpen(
                    PCWSTR(ua.as_ptr()),
                    WINHTTP_ACCESS_TYPE_NO_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                );
                if !h.is_null() {
                    let _ = WinHttpSetTimeouts(h, 8_000, 8_000, 12_000, 20_000);
                }
                h
            };
            SharedSession(h)
        })
        .0
}

#[cfg(target_os = "windows")]
fn get_proxy_session() -> *mut c_void {
    SESSION_PROXY
        .get_or_init(|| {
            let ua = to_wide_null(WINHTTP_UA);
            let h = unsafe {
                let mut h = WinHttpOpen(
                    PCWSTR(ua.as_ptr()),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                );
                if h.is_null() {
                    h = WinHttpOpen(
                        PCWSTR(ua.as_ptr()),
                        WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                        PCWSTR::null(),
                        PCWSTR::null(),
                        0,
                    );
                }
                if !h.is_null() {
                    let _ = WinHttpSetTimeouts(h, 8_000, 8_000, 12_000, 20_000);
                }
                h
            };
            SharedSession(h)
        })
        .0
}

#[cfg(target_os = "windows")]
fn session_for_host(host: &str) -> Result<*mut c_void, String> {
    let h = match current_proxy_mode() {
        ProxyMode::Direct => get_direct_session(),
        ProxyMode::OverseasOnly if is_domestic_direct_host(host) => get_direct_session(),
        _ => get_proxy_session(),
    };
    if h.is_null() {
        return Err("WinHttpOpen 初始化失败".to_string());
    }
    Ok(h)
}

#[cfg(target_os = "windows")]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn percent_encode_url_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        let keep = matches!(
            b,
            b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'/'
                | b'-'
                | b'_'
                | b'.'
                | b'~'
                | b':'
                | b'?'
                | b'&'
                | b'='
                | b'%'
                | b'+'
                | b'@'
                | b','
                | b';'
                | b'!'
                | b'$'
                | b'\''
                | b'('
                | b')'
                | b'*'
        );
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn http_get_bytes(url: &str) -> Result<Vec<u8>, String> {
    http_get_bytes_with_headers(url, None)
}

#[cfg(target_os = "windows")]
pub fn http_get_bytes_with_headers(
    url: &str,
    extra_headers: Option<&str>,
) -> Result<Vec<u8>, String> {
    let url_wide = to_wide_null(url);
    let mut host_buf = vec![0u16; 256];
    let mut path_buf = vec![0u16; 4096];
    let mut extra_buf = vec![0u16; 4096];

    let mut uc = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: PWSTR(host_buf.as_mut_ptr()),
        dwHostNameLength: host_buf.len() as u32,
        lpszUrlPath: PWSTR(path_buf.as_mut_ptr()),
        dwUrlPathLength: path_buf.len() as u32,
        lpszExtraInfo: PWSTR(extra_buf.as_mut_ptr()),
        dwExtraInfoLength: extra_buf.len() as u32,
        ..Default::default()
    };

    unsafe {
        WinHttpCrackUrl(&url_wide[..url_wide.len() - 1], 0, &mut uc)
            .map_err(|e| format!("解析 URL 失败: {e}"))?;
    }

    let host_len = uc.dwHostNameLength as usize;
    let path_len = uc.dwUrlPathLength as usize;
    let extra_len = uc.dwExtraInfoLength as usize;
    let host = String::from_utf16_lossy(&host_buf[..host_len]);
    let mut object_name = String::from_utf16_lossy(&path_buf[..path_len]);
    object_name.push_str(&String::from_utf16_lossy(&extra_buf[..extra_len]));
    if object_name.is_empty() {
        object_name.push('/');
    }
    let object_name = percent_encode_url_path(&object_name);

    let session = session_for_host(&host)?;

    let host_wide = to_wide_null(&host);
    let conn = unsafe { WinHttpHandle(WinHttpConnect(session, PCWSTR(host_wide.as_ptr()), uc.nPort, 0)) };
    if conn.0.is_null() {
        return Err(format!("连接 {host} 失败"));
    }

    let verb_wide = to_wide_null("GET");
    let obj_wide = to_wide_null(&object_name);
    let flags = if uc.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS {
        WINHTTP_FLAG_SECURE
    } else {
        Default::default()
    };

    let req = unsafe {
        WinHttpHandle(WinHttpOpenRequest(
            conn.0,
            PCWSTR(verb_wide.as_ptr()),
            PCWSTR(obj_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))
    };
    if req.0.is_null() {
        return Err("创建 HTTP 请求失败".to_string());
    }

    let hdrs_wide: Option<Vec<u16>> = extra_headers
        .filter(|h| !h.is_empty())
        .map(|h| h.encode_utf16().collect());
    unsafe {
        WinHttpSendRequest(req.0, hdrs_wide.as_deref(), None, 0, 0, 0)
            .map_err(|e| format!("发送请求失败: {e}"))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())
            .map_err(|e| format!("接收响应失败: {e}"))?;
    }

    let mut status_code: u32 = 0;
    let mut status_size = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status_code as *mut u32).cast::<c_void>()),
            &mut status_size,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("读取响应状态码失败: {e}"))?;
    }
    if !(200..300).contains(&status_code) {
        return Err(format!("HTTP 状态异常: {status_code}"));
    }

    let mut out = Vec::new();
    loop {
        let mut avail: u32 = 0;
        unsafe {
            WinHttpQueryDataAvailable(req.0, &mut avail)
                .map_err(|e| format!("查询响应数据失败: {e}"))?;
        }
        if avail == 0 {
            break;
        }
        let mut buf = vec![0u8; avail as usize];
        let mut read: u32 = 0;
        unsafe {
            WinHttpReadData(
                req.0,
                buf.as_mut_ptr().cast::<c_void>(),
                avail,
                &mut read,
            )
            .map_err(|e| format!("读取响应数据失败: {e}"))?;
        }
        if read == 0 {
            break;
        }
        out.extend_from_slice(&buf[..read as usize]);
    }
    Ok(out)
}

#[cfg(not(target_os = "windows"))]
fn extract_url_host(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if authority.starts_with('[') {
        authority
    } else {
        authority.split(':').next().unwrap_or(authority)
    }
}

#[cfg(not(target_os = "windows"))]
fn encode_full_url(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        if let Some(slash) = rest.find('/') {
            let (host, path_and_query) = rest.split_at(slash);
            return format!(
                "{scheme}://{host}{}",
                percent_encode_url_path(path_and_query)
            );
        }
    }
    url.to_string()
}

#[cfg(target_os = "macos")]
fn detect_macos_system_proxy() -> Option<ureq::Proxy> {
    let output = std::process::Command::new("scutil")
        .arg("--proxy")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut http_enabled = false;
    let mut host = None::<String>;
    let mut port = None::<String>;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "HTTPEnable" => http_enabled = val == "1",
                "HTTPProxy" => host = Some(val.to_string()),
                "HTTPPort" => port = Some(val.to_string()),
                _ => {}
            }
        }
    }
    if http_enabled
        && let (Some(h), Some(p)) = (host, port)
        && !h.is_empty()
        && !p.is_empty()
    {
        return ureq::Proxy::new(&format!("http://{h}:{p}")).ok();
    }
    None
}

#[cfg(not(target_os = "windows"))]
fn get_direct_agent() -> &'static ureq::Agent {
    AGENT_DIRECT.get_or_init(|| {
        ureq::Agent::config_builder()
            .proxy(None)
            .timeout_connect(Some(Duration::from_secs(8)))
            .timeout_global(Some(Duration::from_secs(25)))
            .build()
            .into()
    })
}

#[cfg(not(target_os = "windows"))]
fn get_proxy_agent() -> &'static ureq::Agent {
    AGENT_PROXY.get_or_init(|| {
        let mut proxy = ureq::Proxy::try_from_env();
        #[cfg(target_os = "macos")]
        if proxy.is_none() {
            proxy = detect_macos_system_proxy();
        }
        ureq::Agent::config_builder()
            .proxy(proxy)
            .timeout_connect(Some(Duration::from_secs(8)))
            .timeout_global(Some(Duration::from_secs(25)))
            .build()
            .into()
    })
}

#[cfg(not(target_os = "windows"))]
pub fn http_get_bytes_with_headers(
    url: &str,
    extra_headers: Option<&str>,
) -> Result<Vec<u8>, String> {
    let encoded_url = encode_full_url(url);
    let host = extract_url_host(&encoded_url);
    let agent = match current_proxy_mode() {
        ProxyMode::Direct => get_direct_agent(),
        ProxyMode::OverseasOnly if is_domestic_direct_host(host) => get_direct_agent(),
        _ => get_proxy_agent(),
    };
    let mut req = agent.get(&encoded_url).header("User-Agent", WINHTTP_UA);
    if let Some(headers) = extra_headers {
        for line in headers.lines() {
            let trimmed = line.trim();
            if let Some((k, v)) = trimmed.split_once(':') {
                req = req.header(k.trim(), v.trim());
            }
        }
    }
    let resp = req.call().map_err(|e| format!("HTTP 请求失败: {e}"))?;
    resp.into_body()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("读取响应数据失败: {e}"))
}

fn has_valid_image_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    let is_jpeg = bytes[0] == 0xFF && bytes[1] == 0xD8;
    let is_png = bytes[0] == 0x89 && bytes[1] == 0x50;
    let is_webp = &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP";
    is_jpeg || is_png || is_webp
}

pub fn is_valid_image_with_min(path: &Path, min_bytes: u64) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() < min_bytes {
        return false;
    }
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    has_valid_image_magic(&bytes)
}

pub fn is_valid_image(path: &Path) -> bool {
    is_valid_image_with_min(path, MIN_IMAGE_BYTES)
}

pub fn download_file_atomic_with_headers(
    url: &str,
    dest: &Path,
    min_bytes: u64,
    extra_headers: Option<&str>,
) -> Result<(), String> {
    if is_valid_image_with_min(dest, min_bytes) {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let bytes = http_get_bytes_with_headers(url, extra_headers)?;
    if (bytes.len() as u64) < min_bytes {
        return Err(format!("下载图片过小 ({} bytes)", bytes.len()));
    }
    if !has_valid_image_magic(&bytes) {
        return Err("下载内容不是有效的图片".to_string());
    }
    let tmp = dest.with_extension("tmp");
    fs::write(&tmp, &bytes).map_err(|e| format!("写入临时文件失败: {e}"))?;
    fs::rename(&tmp, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存文件失败: {e}")
    })
}

pub fn download_image_atomic(url: &str, dest: &Path) -> Result<(), String> {
    download_file_atomic_with_headers(url, dest, MIN_IMAGE_BYTES, None)
}

pub fn download_image_atomic_with_headers(
    url: &str,
    dest: &Path,
    extra_headers: Option<&str>,
) -> Result<(), String> {
    download_file_atomic_with_headers(url, dest, MIN_IMAGE_BYTES, extra_headers)
}

pub fn download_thumb_atomic_with_headers(
    url: &str,
    dest: &Path,
    extra_headers: Option<&str>,
) -> Result<(), String> {
    download_file_atomic_with_headers(url, dest, MIN_THUMB_BYTES, extra_headers)
}

pub fn download_thumb_resized_atomic(
    url: &str,
    dest: &Path,
    max_w: u32,
    max_h: u32,
) -> Result<(), String> {
    if is_valid_image_with_min(dest, MIN_THUMB_BYTES) {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let bytes = http_get_bytes(url)?;
    let tmp = dest.with_extension("tmp");
    if let Ok(img) = image::load_from_memory(&bytes) {
        let thumb = img.thumbnail(max_w, max_h).to_rgb8();
        thumb
            .save_with_format(&tmp, image::ImageFormat::Jpeg)
            .map_err(|e| format!("保存缩略图失败: {e}"))?;
        return fs::rename(&tmp, dest).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("替换缩略图失败: {e}")
        });
    }
    if (bytes.len() as u64) < MIN_THUMB_BYTES || !has_valid_image_magic(&bytes) {
        return Err("下载缩略图无效".to_string());
    }
    fs::write(&tmp, &bytes).map_err(|e| format!("写入临时缩略图失败: {e}"))?;
    fs::rename(&tmp, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存缩略图失败: {e}")
    })
}

pub fn fetch_bing_list(dir: &Path) -> Result<Vec<RemoteWallpaper>, String> {
    let tdir = thumbs_dir();
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for idx in [0, 7] {
        let api = format!("https://www.bing.com/HPImageArchive.aspx?format=js&idx={idx}&n=8&mkt=zh-CN");
        let Ok(body) = http_get_bytes(&api) else {
            continue;
        };
        let Ok(val) = serde_json::from_slice::<serde_json::Value>(&body) else {
            continue;
        };
        let Some(images) = val.get("images").and_then(|v| v.as_array()) else {
            continue;
        };
        for item in images {
            let Some(urlbase) = item.get("urlbase").and_then(|v| v.as_str()) else {
                continue;
            };
            let image_url = format!("https://www.bing.com{urlbase}_UHD.jpg");
            if !seen.insert(image_url.clone()) {
                continue;
            }
            let thumb_url = format!("https://www.bing.com{urlbase}_800x480.jpg");
            let startdate = item
                .get("startdate")
                .and_then(|v| v.as_str())
                .unwrap_or("00000000");
            let date = if startdate.len() == 8 {
                format!("{}-{}-{}", &startdate[0..4], &startdate[4..6], &startdate[6..8])
            } else {
                today_string()
            };
            let title = item
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("必应每日壁纸")
                .to_string();
            let copyright = item
                .get("copyright")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let detail_url = item
                .get("copyrightlink")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let h = hash_short(&image_url);
            out.push(RemoteWallpaper {
                source: "Bing".to_string(),
                title,
                copyright,
                detail_url,
                image_url,
                thumb_url,
                date,
                width: 3840,
                height: 2160,
                file_path: dir.join(format!("bing_{startdate}_{h}.jpg")),
                thumb_path: tdir.join(format!("bing_{h}.jpg")),
            });
        }
    }

    if out.is_empty() {
        return Err("Bing 接口未返回有效壁纸".to_string());
    }
    Ok(out)
}

fn fetch_spotlight_batch(dir: &Path, batch_count: usize) -> Result<Vec<RemoteWallpaper>, String> {
    let bcnt = batch_count.clamp(1, 4);
    let api = format!(
        "https://fd.api.iris.microsoft.com/v4/api/selection?&placement=88000820&bcnt={bcnt}&country=CN&locale=zh-CN&fmt=json"
    );
    let body = http_get_bytes(&api)?;
    let outer: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("解析聚焦 JSON 失败: {e}"))?;
    let items = outer
        .pointer("/batchrsp/items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "聚焦接口返回缺少 items 字段".to_string())?;

    let tdir = thumbs_dir();
    let date_compact = chrono::Local::now().format("%Y%m%d").to_string();
    let today = today_string();
    let mut out = Vec::new();
    for entry in items {
        let Some(inner_str) = entry.get("item").and_then(|v| v.as_str()) else {
            continue;
        };
        let Ok(inner) = serde_json::from_str::<serde_json::Value>(inner_str) else {
            continue;
        };
        let Some(asset_url) = inner
            .pointer("/ad/landscapeImage/asset")
            .and_then(|v| v.as_str())
        else {
            continue;
        };
        if asset_url.is_empty() {
            continue;
        }
        let title = inner
            .pointer("/ad/title")
            .and_then(|v| v.as_str())
            .unwrap_or("Windows 聚焦")
            .to_string();
        let copyright = inner
            .pointer("/ad/copyright")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let detail_url = inner
            .pointer("/ad/ctaUri")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let ext = if asset_url.contains(".png") { "png" } else { "jpg" };
        let h = hash_short(asset_url);
        out.push(RemoteWallpaper {
            source: "Spotlight".to_string(),
            title,
            copyright,
            detail_url,
            image_url: asset_url.to_string(),
            thumb_url: asset_url.to_string(),
            date: today.clone(),
            width: 3840,
            height: 2160,
            file_path: dir.join(format!("spotlight_{date_compact}_{h}.{ext}")),
            thumb_path: tdir.join(format!("spot_{h}.jpg")),
        });
    }
    if out.is_empty() {
        return Err("聚焦接口未返回有效壁纸".to_string());
    }
    Ok(out)
}

pub fn fetch_spotlight_list(dir: &Path, count: usize) -> Result<Vec<RemoteWallpaper>, String> {
    let rounds = count.div_ceil(4).clamp(1, 5);
    if rounds == 1 {
        return fetch_spotlight_batch(dir, count);
    }

    let results: Vec<Result<Vec<RemoteWallpaper>, String>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..rounds)
            .map(|_| s.spawn(move || fetch_spotlight_batch(dir, 4)))
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .collect()
    });

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut last_err = None;
    for res in results {
        match res {
            Ok(batch) => {
                for item in batch {
                    if seen.insert(item.image_url.clone()) {
                        out.push(item);
                    }
                }
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }
    out.truncate(count);
    if out.is_empty() {
        return Err(last_err.unwrap_or_else(|| "聚焦接口未返回有效壁纸".to_string()));
    }
    Ok(out)
}

pub fn fetch_wallhaven_list(
    dir: &Path,
    sort: SortOrder,
    category: SourceCategory,
    page: u32,
) -> Result<Vec<RemoteWallpaper>, String> {
    let sorting = match sort {
        SortOrder::Latest => "date_added",
        SortOrder::Popular => "toplist",
        SortOrder::Random => "random",
    };
    let cats = match category {
        SourceCategory::All => "111",
        SourceCategory::General => "100",
        SourceCategory::Anime => "010",
        SourceCategory::People => "001",
    };
    let api = format!(
        "https://wallhaven.cc/api/v1/search?purity=100&atleast=2560x1440&sorting={sorting}&categories={cats}&page={page}"
    );
    let body = http_get_bytes(&api)?;
    let val: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("解析 Wallhaven JSON 失败: {e}"))?;
    let data = val
        .get("data")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "Wallhaven 返回缺少 data 字段".to_string())?;

    let tdir = thumbs_dir();
    let today = today_string();
    let mut out = Vec::new();
    for item in data {
        let Some(image_url) = item.get("path").and_then(|v| v.as_str()) else {
            continue;
        };
        let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("wh");
        let thumb_url = item
            .pointer("/thumbs/large")
            .or_else(|| item.pointer("/thumbs/original"))
            .and_then(|v| v.as_str())
            .unwrap_or(image_url)
            .to_string();
        let detail_url = item
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let width = item.get("dimension_x").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let height = item.get("dimension_y").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let cat = item
            .get("category")
            .and_then(|v| v.as_str())
            .unwrap_or("general");
        let ext = if image_url.ends_with(".png") { "png" } else { "jpg" };
        let h = hash_short(image_url);
        let cat_cn = match cat {
            "anime" => "动漫",
            "people" => "人文",
            _ => "精选",
        };
        out.push(RemoteWallpaper {
            source: "Wallhaven".to_string(),
            title: format!("Wallhaven {cat_cn} · {id}"),
            copyright: format!("{width}×{height}"),
            detail_url,
            image_url: image_url.to_string(),
            thumb_url,
            date: today.clone(),
            width,
            height,
            file_path: dir.join(format!("wallhaven_{id}.{ext}")),
            thumb_path: tdir.join(format!("wh_{h}.jpg")),
        });
    }
    if out.is_empty() {
        return Err("Wallhaven 未返回壁纸".to_string());
    }
    Ok(out)
}

pub fn fetch_unsplash_list(dir: &Path, page: u32) -> Result<Vec<RemoteWallpaper>, String> {
    let api = format!("https://picsum.photos/v2/list?page={page}&limit=24");
    let body = http_get_bytes(&api)?;
    let arr: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("解析 Unsplash/Picsum JSON 失败: {e}"))?;
    let items = arr
        .as_array()
        .ok_or_else(|| "Unsplash 接口格式异常".to_string())?;

    let tdir = thumbs_dir();
    let today = today_string();
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let width = item.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let height = item.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if width < height {
            continue;
        }
        let author = item
            .get("author")
            .and_then(|v| v.as_str())
            .unwrap_or("Unsplash")
            .to_string();
        let detail_url = item
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        // Cap download size cleanly at 3840x2160 or original ratio
        let dl_w = width.min(3840);
        let dl_h = if width > 0 {
            (u64::from(dl_w) * u64::from(height) / u64::from(width)) as u32
        } else {
            2160
        };
        let image_url = format!("https://picsum.photos/id/{id}/{dl_w}/{dl_h}.jpg");
        let thumb_url = format!("https://picsum.photos/id/{id}/640/400.jpg");
        let h = hash_short(&image_url);
        out.push(RemoteWallpaper {
            source: "Unsplash".to_string(),
            title: format!("摄影 · {author}"),
            copyright: format!("© {author} / Unsplash"),
            detail_url,
            image_url,
            thumb_url,
            date: today.clone(),
            width: dl_w,
            height: dl_h,
            file_path: dir.join(format!("unsplash_{id}_{h}.jpg")),
            thumb_path: tdir.join(format!("up_{h}.jpg")),
        });
    }
    if out.is_empty() {
        return Err("Unsplash 未返回横屏壁纸".to_string());
    }
    Ok(out)
}

pub fn fetch_nasa_list(
    dir: &Path,
    category: SourceCategory,
    page: u32,
) -> Result<Vec<RemoteWallpaper>, String> {
    let q = match category {
        SourceCategory::All => "nebula%20galaxy",
        SourceCategory::General => "earth%20from%20space",
        SourceCategory::Anime => "deep%20space%20nebula",
        SourceCategory::People => "astronaut%20space%20station",
    };
    let api = format!(
        "https://images-api.nasa.gov/search?media_type=image&q={q}&page={page}&page_size=20"
    );
    let body = http_get_bytes(&api)?;
    let val: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("解析 NASA JSON 失败: {e}"))?;
    let items = val
        .pointer("/collection/items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "NASA 返回缺少 items 字段".to_string())?;

    let tdir = thumbs_dir();
    let mut out = Vec::new();
    for item in items {
        let Some(data) = item.pointer("/data/0") else {
            continue;
        };
        let Some(links) = item.get("links").and_then(|v| v.as_array()) else {
            continue;
        };
        let mut thumb_url = String::new();
        let mut full_url = String::new();
        let mut width = 0u32;
        let mut height = 0u32;

        for l in links {
            let href = l.get("href").and_then(|v| v.as_str()).unwrap_or_default();
            let rel = l.get("rel").and_then(|v| v.as_str()).unwrap_or_default();
            let lw = l.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let lh = l.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            if rel == "preview" || href.contains("~small") || href.contains("~thumb") {
                if thumb_url.is_empty() {
                    thumb_url = href.to_string();
                }
            }
            if rel == "canonical" || href.contains("~orig") || href.contains("~large") {
                full_url = href.to_string();
                width = lw;
                height = lh;
            }
        }
        if full_url.is_empty() {
            continue;
        }
        if width > 0 && height > 0 && width < height {
            continue;
        }
        if thumb_url.is_empty() {
            thumb_url = full_url.clone();
        }
        let nasa_id = data
            .get("nasa_id")
            .and_then(|v| v.as_str())
            .unwrap_or("nasa");
        let title = data
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("NASA 影像")
            .to_string();
        let credit = data
            .get("secondary_creator")
            .or_else(|| data.get("center"))
            .and_then(|v| v.as_str())
            .unwrap_or("NASA")
            .to_string();
        let date = data
            .get("date_created")
            .and_then(|v| v.as_str())
            .map(|s| s.chars().take(10).collect::<String>())
            .unwrap_or_else(today_string);
        let h = hash_short(&full_url);
        let ext = if full_url.to_ascii_lowercase().ends_with(".png") {
            "png"
        } else {
            "jpg"
        };
        out.push(RemoteWallpaper {
            source: "NASA".to_string(),
            title,
            copyright: credit,
            detail_url: format!("https://images.nasa.gov/details/{nasa_id}"),
            image_url: full_url,
            thumb_url,
            date,
            width,
            height,
            file_path: dir.join(format!("nasa_{h}.{ext}")),
            thumb_path: tdir.join(format!("nasa_{h}.jpg")),
        });
    }
    if out.is_empty() {
        return Err("NASA 未返回有效横屏影像".to_string());
    }
    Ok(out)
}

pub fn fetch_himawari_earth(dir: &Path) -> Result<Vec<RemoteWallpaper>, String> {
    let latest_bytes = http_get_bytes("https://himawari8-dl.nict.go.jp/himawari8/img/D531106/latest.json")?;
    let val: serde_json::Value =
        serde_json::from_slice(&latest_bytes).map_err(|e| format!("解析向日葵 JSON 失败: {e}"))?;
    let date_raw = val
        .get("date")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "向日葵 latest.json 缺少 date 字段".to_string())?;
    // date_raw format: "2026-12-22 01:20:00"
    let dt = chrono::NaiveDateTime::parse_from_str(date_raw, "%Y-%m-%d %H:%M:%S")
        .map_err(|e| format!("解析卫星时间失败: {e}"))?;
    let path_stamp = dt.format("%Y/%m/%d/%H%M%S").to_string();
    let file_stamp = dt.format("%Y%m%d_%H%M%S").to_string();
    let display_time = dt.format("%Y-%m-%d %H:%M UTC").to_string();

    let full_path = dir.join(format!("himawari_{file_stamp}.png"));
    let tdir = thumbs_dir();
    let thumb_path = tdir.join(format!("himawari_{file_stamp}_thumb.jpg"));

    if !is_valid_image(&full_path) {
        fs::create_dir_all(dir).map_err(|e| format!("创建目录失败: {e}"))?;
        let mut earth = RgbImage::new(1100, 1100);
        for ty in 0..2u32 {
            for tx in 0..2u32 {
                let tile_url = format!(
                    "https://himawari8-dl.nict.go.jp/himawari8/img/D531106/2d/550/{path_stamp}_{tx}_{ty}.png"
                );
                let bytes = http_get_bytes(&tile_url)?;
                let tile = image::load_from_memory(&bytes)
                    .map_err(|e| format!("解码卫星切片失败: {e}"))?
                    .to_rgb8();
                imageops::replace(&mut earth, &tile, i64::from(tx * 550), i64::from(ty * 550));
            }
        }
        // Place the 1100x1100 live Earth centered on a 2560x1440 pure deep-space canvas.
        let mut canvas = RgbImage::from_pixel(2560, 1440, Rgb([0, 0, 0]));
        imageops::replace(&mut canvas, &earth, (2560 - 1100) / 2, (1440 - 1100) / 2);
        let tmp = full_path.with_extension("tmp");
        canvas
            .save_with_format(&tmp, image::ImageFormat::Png)
            .map_err(|e| format!("保存向日葵壁纸失败: {e}"))?;
        fs::rename(&tmp, &full_path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("替换向日葵壁纸失败: {e}")
        })?;

        // Save compact thumbnail for waterfall gallery
        let _ = fs::create_dir_all(&tdir);
        let thumb = imageops::resize(&canvas, 640, 360, imageops::FilterType::Triangle);
        let _ = thumb.save_with_format(&thumb_path, image::ImageFormat::Jpeg);
    }

    Ok(vec![RemoteWallpaper {
        source: "Himawari".to_string(),
        title: format!("向日葵实时地球 · {display_time}"),
        copyright: "NICT / Himawari-9 实时地球卫星影像".to_string(),
        detail_url: "https://himawari8.nict.go.jp/".to_string(),
        image_url: format!("himawari://{file_stamp}"),
        thumb_url: String::new(),
        date: dt.format("%Y-%m-%d").to_string(),
        width: 2560,
        height: 1440,
        file_path: full_path,
        thumb_path,
    }])
}

pub fn fetch_wikimedia_list(dir: &Path, page: u32) -> Result<Vec<RemoteWallpaper>, String> {
    let limit = 16usize;
    let offset_hint = (page.saturating_sub(1) as usize) * limit;
    let fetch_n = (limit + offset_hint).min(48);
    let api = format!(
        "https://commons.wikimedia.org/w/api.php?action=query&generator=categorymembers&gcmtitle=Category:Featured_pictures_of_landscapes&gcmtype=file&gcmlimit={fetch_n}&prop=imageinfo&iiprop=url|size&iiurlwidth=640&format=json"
    );
    let body = http_get_bytes(&api)?;
    let val: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("解析 Wikimedia JSON 失败: {e}"))?;
    let pages = val
        .pointer("/query/pages")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "Wikimedia 未返回页面列表".to_string())?;

    let tdir = thumbs_dir();
    let today = today_string();
    let mut all = Vec::new();
    for (_k, p) in pages {
        let Some(ii) = p.pointer("/imageinfo/0") else {
            continue;
        };
        let width = ii.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let height = ii.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if width < 1200 || width < height {
            continue;
        }
        let orig_url = ii.get("url").and_then(|v| v.as_str()).unwrap_or_default();
        let thumb_url = ii
            .get("thumburl")
            .and_then(|v| v.as_str())
            .unwrap_or(orig_url);
        if orig_url.is_empty() {
            continue;
        }
        let lower = orig_url.to_ascii_lowercase();
        if !lower.contains(".jpg") && !lower.contains(".jpeg") && !lower.contains(".png") {
            continue;
        }
        // Avoid downloading enormous raw 17000px panoramas; rewrite thumburl to 2560px when original > 4500px.
        let image_url = if width > 4500 && thumb_url.contains("/960px-") {
            thumb_url.replace("/960px-", "/2560px-")
        } else if width > 4500 && thumb_url.contains("/640px-") {
            thumb_url.replace("/640px-", "/2560px-")
        } else {
            orig_url.to_string()
        };
        let raw_title = p.get("title").and_then(|v| v.as_str()).unwrap_or("风景摄影");
        let clean_title = raw_title
            .strip_prefix("File:")
            .unwrap_or(raw_title)
            .rsplit_once('.')
            .map(|(a, _)| a)
            .unwrap_or(raw_title)
            .replace('_', " ");
        let h = hash_short(&image_url);
        let ext = if lower.contains(".png") { "png" } else { "jpg" };
        all.push(RemoteWallpaper {
            source: "Wikimedia".to_string(),
            title: clean_title,
            copyright: "Wikimedia Commons 精选摄影".to_string(),
            detail_url: format!(
                "https://commons.wikimedia.org/wiki/{}",
                raw_title.replace(' ', "_")
            ),
            image_url,
            thumb_url: thumb_url.to_string(),
            date: today.clone(),
            width: width.min(2560),
            height,
            file_path: dir.join(format!("wiki_{h}.{ext}")),
            thumb_path: tdir.join(format!("wiki_{h}.jpg")),
        });
    }
    let sliced: Vec<RemoteWallpaper> = if offset_hint < all.len() {
        all.into_iter().skip(offset_hint).take(limit).collect()
    } else {
        all.into_iter().take(limit).collect()
    };
    if sliced.is_empty() {
        return Err("Wikimedia 未返回有效风光壁纸".to_string());
    }
    Ok(sliced)
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let patterns = [format!("{attr}=\""), format!("{attr}='")];
    for pat in patterns {
        let quote = pat.chars().last()?;
        let mut search_from = 0;
        while let Some(pos) = tag[search_from..].find(&pat) {
            let abs = search_from + pos;
            let valid_boundary = abs == 0
                || tag.as_bytes()[abs - 1].is_ascii_whitespace()
                || tag.as_bytes()[abs - 1] == b'<';
            if valid_boundary {
                let start = abs + pat.len();
                let rest = &tag[start..];
                let end = rest.find(quote)?;
                return Some(rest[..end].trim().to_string());
            }
            search_from = abs + pat.len();
        }
    }
    None
}

fn extract_tag_text<'a>(html: &'a str, open_marker: &str, close_marker: &str) -> Option<&'a str> {
    let start = html.find(open_marker)? + open_marker.len();
    let rest = &html[start..];
    let end = rest.find(close_marker)?;
    Some(rest[..end].trim())
}

fn extract_digits_id(detail_path: &str) -> String {
    detail_path
        .rsplit('/')
        .next()
        .unwrap_or(detail_path)
        .trim_end_matches(".html")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

pub fn fetch_palace_museum_list(dir: &Path, page: u32) -> Result<Vec<RemoteWallpaper>, String> {
    let api = format!(
        "https://www.dpm.org.cn/searchs/royalb.html?category_id=624&p={page}&pagesize=16&is_pc=1&is_four_k=1"
    );
    let headers = "X-Requested-With: XMLHttpRequest\r\nReferer: https://www.dpm.org.cn/lights/royal.html\r\n";
    let body = http_get_bytes_with_headers(&api, Some(headers))?;
    let html = String::from_utf8_lossy(&body);

    let tdir = thumbs_dir();
    let today = today_string();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut cursor = 0usize;

    while let Some(rel_a) = html[cursor..].find("<a ") {
        let a_start = cursor + rel_a;
        let Some(rel_tag_end) = html[a_start..].find('>') else {
            break;
        };
        let a_tag = &html[a_start..a_start + rel_tag_end + 1];
        let body_start = a_start + rel_tag_end + 1;
        cursor = body_start;

        let Some(href) = extract_attr(a_tag, "href") else {
            continue;
        };
        if !href.starts_with("/light/") || !href.ends_with(".html") {
            continue;
        }
        let Some(rel_close) = html[body_start..].find("</a>") else {
            continue;
        };
        let inner = &html[body_start..body_start + rel_close];
        cursor = body_start + rel_close + 4;

        if !seen.insert(href.clone()) {
            continue;
        }

        let Some(img_rel) = inner.find("<img ") else {
            continue;
        };
        let Some(img_end) = inner[img_rel..].find('>') else {
            continue;
        };
        let img_tag = &inner[img_rel..img_rel + img_end + 1];
        let Some(src) = extract_attr(img_tag, "src") else {
            continue;
        };
        if src.is_empty() {
            continue;
        }
        let thumb_url = if src.starts_with("http://") || src.starts_with("https://") {
            src
        } else {
            format!("https://img.dpm.org.cn{src}")
        };

        let title = extract_attr(img_tag, "alt")
            .filter(|s| !s.is_empty())
            .or_else(|| {
                extract_tag_text(inner, "<div class=\"txt\">", "</div>")
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| "故宫壁纸".to_string());

        let id = extract_digits_id(&href);
        let h = hash_short(&href);
        out.push(RemoteWallpaper {
            source: "PalaceMuseum".to_string(),
            title,
            copyright: "故宫博物院官方壁纸".to_string(),
            detail_url: format!("https://www.dpm.org.cn{href}"),
            image_url: format!("dpm://{href}"),
            thumb_url,
            date: today.clone(),
            width: 4000,
            height: 2250,
            file_path: dir.join(format!("dpm_{id}.jpg")),
            thumb_path: tdir.join(format!("dpm_{h}.jpg")),
        });
    }

    if out.is_empty() {
        return Err("故宫博物院接口未返回有效壁纸".to_string());
    }
    Ok(out)
}

pub fn resolve_dpm_full_url(detail_url: &str, fallback_thumb: &str) -> Result<String, String> {
    let headers = "Referer: https://www.dpm.org.cn/lights/royal.html\r\n";
    let body = http_get_bytes_with_headers(detail_url, Some(headers))?;
    let html = String::from_utf8_lossy(&body);

    let mut candidates: Vec<(String, String)> = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel_a) = html[cursor..].find("<a ") {
        let a_start = cursor + rel_a;
        let Some(rel_end) = html[a_start..].find('>') else {
            break;
        };
        let a_tag = &html[a_start..a_start + rel_end + 1];
        cursor = a_start + rel_end + 1;

        if let Some(url) = extract_attr(a_tag, "data-urls")
            && !url.is_empty()
        {
            let size = extract_attr(a_tag, "data-size").unwrap_or_default();
            candidates.push((size, url));
        }
    }

    for preferred in ["13", "12", "4", "3", "2"] {
        if let Some((_, url)) = candidates.iter().find(|(s, _)| s == preferred) {
            return Ok(url.clone());
        }
    }
    if let Some((_, url)) = candidates.into_iter().next() {
        return Ok(url);
    }
    if !fallback_thumb.is_empty() {
        return Ok(fallback_thumb.to_string());
    }
    Err("未能从故宫详情页解析原图地址".to_string())
}

pub fn fetch_netbian_list(
    dir: &Path,
    category: SourceCategory,
    page: u32,
) -> Result<Vec<RemoteWallpaper>, String> {
    let slug = match category {
        SourceCategory::All | SourceCategory::General => "4kfengjing",
        SourceCategory::Anime => "4kdongman",
        SourceCategory::People => "4krenwu",
    };
    let build_url = |s: &str| {
        if page <= 1 {
            format!("https://pic.netbian.com/{s}/")
        } else {
            format!("https://pic.netbian.com/{s}/index_{page}.html")
        }
    };
    let headers = "Referer: https://pic.netbian.com/\r\nAccept: text/html,application/xhtml+xml\r\n";
    let body = match http_get_bytes_with_headers(&build_url(slug), Some(headers)) {
        Ok(b) => b,
        Err(e) if slug != "4kfengjing" => {
            let _ = e;
            http_get_bytes_with_headers(&build_url("4kfengjing"), Some(headers))?
        }
        Err(e) => return Err(e),
    };
    let html = String::from_utf8_lossy(&body);

    let tdir = thumbs_dir();
    let today = today_string();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut cursor = 0usize;

    while let Some(rel_a) = html[cursor..].find("<a ") {
        let a_start = cursor + rel_a;
        let Some(rel_tag_end) = html[a_start..].find('>') else {
            break;
        };
        let a_tag = &html[a_start..a_start + rel_tag_end + 1];
        let body_start = a_start + rel_tag_end + 1;
        cursor = body_start;

        let Some(href) = extract_attr(a_tag, "href") else {
            continue;
        };
        if !href.starts_with("/tupian/") || !href.ends_with(".html") {
            continue;
        }
        let Some(rel_close) = html[body_start..].find("</a>") else {
            continue;
        };
        let inner = &html[body_start..body_start + rel_close];
        cursor = body_start + rel_close + 4;

        if !seen.insert(href.clone()) {
            continue;
        }

        let Some(img_rel) = inner.find("<img ") else {
            continue;
        };
        let Some(img_end) = inner[img_rel..].find('>') else {
            continue;
        };
        let img_tag = &inner[img_rel..img_rel + img_end + 1];
        let Some(src) = extract_attr(img_tag, "src") else {
            continue;
        };
        if src.is_empty() || !src.contains("/uploads/") {
            continue;
        }
        let thumb_url = if src.starts_with("http://") || src.starts_with("https://") {
            src
        } else {
            format!("https://pic.netbian.com{src}")
        };
        let title = extract_attr(img_tag, "alt")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "彼岸图网壁纸".to_string());
        let id = extract_digits_id(&href);
        let h = hash_short(&href);
        out.push(RemoteWallpaper {
            source: "Netbian".to_string(),
            title,
            copyright: "彼岸图网 · 公开高清预览（点击标题前往官网）".to_string(),
            detail_url: format!("https://pic.netbian.com{href}"),
            image_url: format!("netbian://{href}"),
            thumb_url,
            date: today.clone(),
            width: 1206,
            height: 804,
            file_path: dir.join(format!("netbian_{id}.jpg")),
            thumb_path: tdir.join(format!("nb_{h}.jpg")),
        });
    }

    if out.is_empty() {
        return Err("彼岸图网未返回有效壁纸".to_string());
    }
    Ok(out)
}

pub fn resolve_netbian_full_url(detail_url: &str, fallback_thumb: &str) -> Result<String, String> {
    let headers = "Referer: https://pic.netbian.com/\r\nAccept: text/html,application/xhtml+xml\r\n";
    let body = http_get_bytes_with_headers(detail_url, Some(headers))?;
    let html = String::from_utf8_lossy(&body);

    if let Some(photo_idx) = html.find("class=\"photo-pic\"") {
        let after = &html[photo_idx..];
        if let Some(img_rel) = after.find("<img ")
            && let Some(img_end) = after[img_rel..].find('>')
        {
            let img_tag = &after[img_rel..img_rel + img_end + 1];
            if let Some(src) = extract_attr(img_tag, "src")
                && !src.is_empty()
            {
                return Ok(if src.starts_with("http://") || src.starts_with("https://") {
                    src
                } else {
                    format!("https://pic.netbian.com{src}")
                });
            }
        }
    }

    if !fallback_thumb.is_empty() {
        return Ok(fallback_thumb.to_string());
    }
    Err("未能从彼岸图网详情页解析图片地址".to_string())
}

pub fn fetch_hitokoto() -> String {
    let fallback = [
        "我有所念人，隔在远远乡。",
        "直须看尽洛城花，且共春风容易别。",
        "山中何事？松花酿酒，春水煎茶。",
        "行到水穷处，坐看云起时。",
        "醉后不知天在水，满船清梦压星河。",
        "落霞与孤鹜齐飞，秋水共长天一色。",
    ];
    if let Ok(bytes) = http_get_bytes("https://v1.hitokoto.cn/?c=i&c=k&encode=json")
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && let Some(text) = val.get("hitokoto").and_then(|v| v.as_str())
        && !text.trim().is_empty()
    {
        return text.trim().to_string();
    }
    let idx = (chrono::Local::now().timestamp().unsigned_abs() as usize) % fallback.len();
    fallback[idx].to_string()
}

pub fn prune_old_images(dir: &Path, retention_days: u32, keep_paths: &[String]) {
    if retention_days == 0 {
        return;
    }
    let keep: HashSet<String> = keep_paths
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(u64::from(retention_days) * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let key = path.to_string_lossy().to_ascii_lowercase();
        if keep.contains(&key) {
            continue;
        }
        if let Ok(meta) = entry.metadata()
            && let Ok(modified) = meta.modified()
            && modified < cutoff
        {
            let _ = fs::remove_file(&path);
        }
    }
}
