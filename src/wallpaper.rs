use std::path::{Path, PathBuf};

use windows::Storage::StorageFile;
use windows::System::UserProfile::LockScreen;
use windows::Win32::Foundation::{LPARAM, RPC_E_CHANGED_MODE, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    DWPOS_FILL, DesktopWallpaper, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog,
    IDesktopWallpaper, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
    SIGDN_FILESYSPATH, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, ICON_BIG, ICON_SMALL, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
    SW_SHOWNORMAL, SendMessageW, SystemParametersInfoW, WM_SETICON,
};
use windows::core::{HSTRING, PCWSTR};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "DailyWallpaper";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    fn init() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let uninit = hr.is_ok() && hr != RPC_E_CHANGED_MODE;
        Self { uninit }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn create_desktop_wallpaper() -> Result<IDesktopWallpaper, String> {
    unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) }
        .map_err(|e| format!("创建 IDesktopWallpaper 失败: {e}"))
}

pub fn list_monitors() -> Vec<String> {
    let _com = ComGuard::init();
    let Ok(dw) = create_desktop_wallpaper() else {
        return Vec::new();
    };
    let Ok(count) = (unsafe { dw.GetMonitorDevicePathCount() }) else {
        return Vec::new();
    };
    let mut active = Vec::new();
    let mut all = Vec::new();
    for i in 0..count {
        if let Ok(pwstr) = unsafe { dw.GetMonitorDevicePathAt(i) } {
            let s = unsafe { pwstr.to_string().unwrap_or_default() };
            unsafe {
                CoTaskMemFree(Some(pwstr.0.cast()));
            }
            if !s.is_empty() {
                let mon_wide = to_wide_null(&s);
                let rect_ok = unsafe { dw.GetMonitorRECT(PCWSTR(mon_wide.as_ptr())).is_ok() };
                if rect_ok {
                    active.push(s.clone());
                }
                all.push(s);
            }
        }
    }
    if active.is_empty() { all } else { active }
}

fn disable_spotlight_override() {
    let _ = set_reg_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Wallpapers",
        "BackgroundType",
        0,
    );
    let _ = set_reg_dword(
        r"Software\Microsoft\Windows\CurrentVersion\DesktopSpotlight\Settings",
        "EnabledState",
        0,
    );
    let _ = set_reg_sz(r"Control Panel\Desktop", "WallpaperStyle", "10");
    let _ = set_reg_sz(r"Control Panel\Desktop", "TileWallpaper", "0");
}

pub fn apply_same_wallpaper(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("壁纸文件不存在: {}", path.display()));
    }
    disable_spotlight_override();
    let wide = to_wide_null(&path.to_string_lossy());

    let _com = ComGuard::init();
    if let Ok(dw) = create_desktop_wallpaper() {
        unsafe {
            let _ = dw.SetPosition(DWPOS_FILL);
            if dw.SetWallpaper(PCWSTR::null(), PCWSTR(wide.as_ptr())).is_ok() {
                return Ok(());
            }
        }
    }

    // Fallback: Win32 SystemParametersInfoW (zero GPU/DX10).
    let mut wide_mut = wide;
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide_mut.as_mut_ptr().cast()),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .map_err(|e| format!("SystemParametersInfoW 失败: {e}"))?;
    }
    Ok(())
}

pub fn apply_per_monitor_wallpapers(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("没有可应用的壁纸".to_string());
    }
    let monitors = list_monitors();
    if monitors.len() <= 1 {
        return apply_same_wallpaper(&paths[0]);
    }
    disable_spotlight_override();

    let _com = ComGuard::init();
    let dw = create_desktop_wallpaper()?;
    unsafe {
        let _ = dw.SetPosition(DWPOS_FILL);
    }
    for (idx, mon_id) in monitors.iter().enumerate() {
        let target = &paths[idx % paths.len()];
        if !target.is_file() {
            continue;
        }
        let mon_wide = to_wide_null(mon_id);
        let path_wide = to_wide_null(&target.to_string_lossy());
        unsafe {
            dw.SetWallpaper(PCWSTR(mon_wide.as_ptr()), PCWSTR(path_wide.as_ptr()))
                .map_err(|e| format!("设置显示器 {} 壁纸失败: {e}", idx + 1))?;
        }
    }
    Ok(())
}

pub fn get_autostart() -> bool {
    let sub = to_wide_null(RUN_KEY);
    let val = to_wide_null(RUN_VALUE);
    let mut hkey = HKEY::default();
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), None, KEY_READ, &mut hkey) };
    if status.is_err() {
        return false;
    }
    let mut size: u32 = 0;
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(val.as_ptr()),
            None,
            None,
            None,
            Some(&mut size),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    res.is_ok() && size > 2
}

pub fn set_autostart(enable: bool, exe_path: &Path) -> Result<(), String> {
    if enable {
        let cmd = format!("\"{}\" --silent", exe_path.display());
        set_reg_sz(RUN_KEY, RUN_VALUE, &cmd)
    } else {
        let sub = to_wide_null(RUN_KEY);
        let val = to_wide_null(RUN_VALUE);
        let mut hkey = HKEY::default();
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), None, KEY_WRITE, &mut hkey) };
        if status.is_ok() {
            unsafe {
                let _ = RegDeleteValueW(hkey, PCWSTR(val.as_ptr()));
                let _ = RegCloseKey(hkey);
            }
        }
        Ok(())
    }
}

pub fn pick_folder(initial_dir: Option<&Path>) -> Option<PathBuf> {
    let _com = ComGuard::init();
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()? };
    unsafe {
        let opts = dialog.GetOptions().ok()?;
        let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        let title = to_wide_null("选择壁纸保存文件夹");
        let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
        if let Some(dir) = initial_dir
            && dir.is_dir()
        {
            let dir_wide = to_wide_null(&dir.to_string_lossy());
            if let Ok(item) = SHCreateItemFromParsingName::<PCWSTR, _, IShellItem>(
                PCWSTR(dir_wide.as_ptr()),
                None,
            ) {
                let _ = dialog.SetFolder(&item);
            }
        }
        if dialog.Show(None).is_err() {
            return None;
        }
        let result = dialog.GetResult().ok()?;
        let pwstr = result.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(pwstr.0.cast()));
        if path_str.is_empty() {
            None
        } else {
            Some(PathBuf::from(path_str))
        }
    }
}

pub fn open_in_explorer(path: &Path) {
    let op = to_wide_null("open");
    let target = to_wide_null(&path.to_string_lossy());
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn set_lock_screen(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("锁屏壁纸文件不存在: {}", path.display()));
    }
    // WinRT StorageFile::GetFileFromPathAsync rejects extended \\?\ prefixes.
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let clean_str = abs
        .to_string_lossy()
        .strip_prefix(r"\\?\")
        .map(str::to_string)
        .unwrap_or_else(|| abs.to_string_lossy().to_string());

    let _com = ComGuard::init();
    let hpath = HSTRING::from(clean_str.as_str());
    let file_op = StorageFile::GetFileFromPathAsync(&hpath)
        .map_err(|e| format!("读取锁屏图片失败: {e}"))?;
    let file = file_op
        .join()
        .map_err(|e| format!("等待锁屏图片句柄失败: {e}"))?;
    let set_op = LockScreen::SetImageFileAsync(&file)
        .map_err(|e| format!("设置锁屏壁纸失败: {e}"))?;
    set_op
        .join()
        .map_err(|e| format!("应用锁屏壁纸失败: {e}"))?;
    Ok(())
}

pub fn apply_window_icon_by_title(title: &str) {
    let title_wide = to_wide_null(title);
    let Ok(hwnd) = (unsafe { FindWindowW(PCWSTR::null(), PCWSTR(title_wide.as_ptr())) }) else {
        return;
    };
    if hwnd.0.is_null() {
        return;
    }
    if let Some(small) = crate::tray::load_embedded_icon(16) {
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small.0 as isize)),
            );
        }
    }
    if let Some(big) = crate::tray::load_embedded_icon(32) {
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big.0 as isize)),
            );
        }
    }
}

pub fn open_url(url: &str) {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return;
    }
    let clean = trimmed.strip_prefix("microsoft-edge:").unwrap_or(trimmed);
    let op = to_wide_null("open");
    let target = to_wide_null(clean);
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn set_reg_dword(subkey: &str, name: &str, value: u32) -> Result<(), String> {
    let sub = to_wide_null(subkey);
    let val = to_wide_null(name);
    let mut hkey = HKEY::default();
    let res = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            None,
            PCWSTR::null(),
            Default::default(),
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if res.is_err() {
        return Err(format!("打开注册表失败: {subkey}"));
    }
    let bytes = value.to_le_bytes();
    let set_res = unsafe { RegSetValueExW(hkey, PCWSTR(val.as_ptr()), None, REG_DWORD, Some(&bytes)) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if set_res.is_err() {
        return Err(format!("写入注册表失败: {name}"));
    }
    Ok(())
}

fn set_reg_sz(subkey: &str, name: &str, value: &str) -> Result<(), String> {
    let sub = to_wide_null(subkey);
    let val = to_wide_null(name);
    let wide = to_wide_null(value);
    let bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * std::mem::size_of::<u16>())
    };
    let mut hkey = HKEY::default();
    let res = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            None,
            PCWSTR::null(),
            Default::default(),
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if res.is_err() {
        return Err(format!("打开注册表失败: {subkey}"));
    }
    let set_res = unsafe { RegSetValueExW(hkey, PCWSTR(val.as_ptr()), None, REG_SZ, Some(bytes)) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if set_res.is_err() {
        return Err(format!("写入注册表失败: {name}"));
    }
    Ok(())
}
