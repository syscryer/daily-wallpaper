#[cfg(target_os = "windows")]
mod imp {
    use std::path::{Path, PathBuf};

    use windows::Storage::StorageFile;
    use windows::System::UserProfile::LockScreen;
    use windows::Win32::Foundation::{LPARAM, RPC_E_CHANGED_MODE, WPARAM};
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows::Win32::UI::Shell::{
        DWPOS_FILL, DesktopWallpaper, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog,
        IDesktopWallpaper, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH, ShellExecuteW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, ICON_BIG, ICON_SMALL, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE,
        SPIF_UPDATEINIFILE, SW_SHOWNORMAL, SendMessageW, SystemParametersInfoW, WM_SETICON,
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
        let status = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), None, KEY_READ, &mut hkey)
        };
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
            let status = unsafe {
                RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), None, KEY_WRITE, &mut hkey)
            };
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
        let set_res =
            unsafe { RegSetValueExW(hkey, PCWSTR(val.as_ptr()), None, REG_DWORD, Some(&bytes)) };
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
            std::slice::from_raw_parts(
                wide.as_ptr().cast::<u8>(),
                wide.len() * std::mem::size_of::<u16>(),
            )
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
        let set_res =
            unsafe { RegSetValueExW(hkey, PCWSTR(val.as_ptr()), None, REG_SZ, Some(bytes)) };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if set_res.is_err() {
            return Err(format!("写入注册表失败: {name}"));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const PLIST_LABEL: &str = "io.github.syscryer.daily-wallpaper";

    fn escape_applescript_str(s: &str) -> String {
        s.replace('\\', "\\\\").replace('"', "\\\"")
    }

    fn launch_agent_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join("Library")
                .join("LaunchAgents")
                .join(format!("{PLIST_LABEL}.plist")),
        )
    }

    pub fn list_monitors() -> Vec<String> {
        let out = Command::new("osascript")
            .args(["-e", "tell application \"System Events\" to count desktops"])
            .output();
        if let Ok(o) = out
            && o.status.success()
            && let Ok(n) = String::from_utf8_lossy(&o.stdout).trim().parse::<usize>()
            && n > 0
        {
            return (1..=n).map(|i| format!("desktop-{i}")).collect();
        }
        vec!["desktop-1".to_string()]
    }

    pub fn apply_same_wallpaper(path: &Path) -> Result<(), String> {
        if !path.is_file() {
            return Err(format!("壁纸文件不存在: {}", path.display()));
        }
        let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let escaped = escape_applescript_str(&abs.to_string_lossy());
        let script = format!(
            "tell application \"System Events\" to tell every desktop to set picture to POSIX file \"{escaped}\""
        );
        let status = Command::new("osascript")
            .args(["-e", &script])
            .status()
            .map_err(|e| format!("执行 osascript 失败: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("macOS 设置桌面壁纸失败".to_string())
        }
    }

    pub fn apply_per_monitor_wallpapers(paths: &[PathBuf]) -> Result<(), String> {
        if paths.is_empty() {
            return Err("没有可应用的壁纸".to_string());
        }
        let count = list_monitors().len().max(1);
        for i in 0..count {
            let target = &paths[i % paths.len()];
            if !target.is_file() {
                continue;
            }
            let abs = fs::canonicalize(target).unwrap_or_else(|_| target.clone());
            let escaped = escape_applescript_str(&abs.to_string_lossy());
            let script = format!(
                "tell application \"System Events\" to set picture of desktop {} to POSIX file \"{escaped}\"",
                i + 1
            );
            let status = Command::new("osascript")
                .args(["-e", &script])
                .status()
                .map_err(|e| format!("执行 osascript 失败: {e}"))?;
            if !status.success() {
                return Err(format!("设置屏幕 {} 壁纸失败", i + 1));
            }
        }
        Ok(())
    }

    pub fn set_lock_screen(path: &Path) -> Result<(), String> {
        // On macOS Sonoma+, lock screen shares the desktop wallpaper.
        apply_same_wallpaper(path)
    }

    pub fn get_autostart() -> bool {
        launch_agent_path().is_some_and(|p| p.is_file())
    }

    pub fn set_autostart(enable: bool, exe_path: &Path) -> Result<(), String> {
        let Some(plist) = launch_agent_path() else {
            return Err("未找到 HOME 目录".to_string());
        };
        if enable {
            if let Some(parent) = plist.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("创建 LaunchAgents 目录失败: {e}"))?;
            }
            let exe = exe_path.to_string_lossy();
            let content = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{PLIST_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>--silent</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
            );
            fs::write(&plist, content).map_err(|e| format!("写入自启动配置失败: {e}"))
        } else {
            if plist.is_file() {
                let _ = fs::remove_file(&plist);
            }
            Ok(())
        }
    }

    pub fn pick_folder(_initial_dir: Option<&Path>) -> Option<PathBuf> {
        let out = Command::new("osascript")
            .args([
                "-e",
                "POSIX path of (choose folder with prompt \"选择壁纸保存文件夹\")",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(PathBuf::from(s))
        }
    }

    pub fn open_in_explorer(path: &Path) {
        let _ = Command::new("open").arg(path).spawn();
    }

    pub fn open_url(url: &str) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        let clean = trimmed.strip_prefix("microsoft-edge:").unwrap_or(trimmed);
        let _ = Command::new("open").arg(clean).spawn();
    }

    pub fn apply_window_icon_by_title(_title: &str) {}
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn autostart_desktop_path() -> Option<PathBuf> {
        let base = if let Some(cfg) = std::env::var_os("XDG_CONFIG_HOME")
            && !cfg.is_empty()
        {
            PathBuf::from(cfg)
        } else {
            PathBuf::from(std::env::var_os("HOME")?).join(".config")
        };
        Some(base.join("autostart").join("daily-wallpaper.desktop"))
    }

    fn current_desktop_lower() -> String {
        std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase()
    }

    fn file_uri(path: &Path) -> String {
        format!("file://{}", path.to_string_lossy())
    }

    fn run_ok(program: &str, args: &[&str]) -> bool {
        Command::new(program)
            .args(args)
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn list_monitors() -> Vec<String> {
        if let Ok(out) = Command::new("xrandr")
            .arg("--listactivemonitors")
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            let names: Vec<String> = text
                .lines()
                .skip(1)
                .filter_map(|line| line.split_whitespace().last().map(ToOwned::to_owned))
                .collect();
            if !names.is_empty() {
                return names;
            }
        }
        vec!["default".to_string()]
    }

    pub fn apply_same_wallpaper(path: &Path) -> Result<(), String> {
        if !path.is_file() {
            return Err(format!("壁纸文件不存在: {}", path.display()));
        }
        let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let abs_str = abs.to_string_lossy().to_string();
        let uri = file_uri(&abs);
        let de = current_desktop_lower();

        if de.contains("gnome")
            || de.contains("ubuntu")
            || de.contains("unity")
            || de.contains("budgie")
            || de.contains("pop")
        {
            let ok1 = run_ok(
                "gsettings",
                &["set", "org.gnome.desktop.background", "picture-uri", &uri],
            );
            let ok2 = run_ok(
                "gsettings",
                &[
                    "set",
                    "org.gnome.desktop.background",
                    "picture-uri-dark",
                    &uri,
                ],
            );
            let _ = run_ok(
                "gsettings",
                &["set", "org.gnome.desktop.background", "picture-options", "zoom"],
            );
            if ok1 || ok2 {
                return Ok(());
            }
        }

        if de.contains("cinnamon")
            && run_ok(
                "gsettings",
                &["set", "org.cinnamon.desktop.background", "picture-uri", &uri],
            )
        {
            return Ok(());
        }

        if (de.contains("kde") || de.contains("plasma"))
            && run_ok("plasma-apply-wallpaperimage", &[&abs_str])
        {
            return Ok(());
        }

        if de.contains("xfce")
            && let Ok(out) = Command::new("xfconf-query")
                .args(["-c", "xfce4-desktop", "-l"])
                .output()
            && out.status.success()
        {
            let mut updated = false;
            for prop in String::from_utf8_lossy(&out.stdout).lines() {
                if prop.ends_with("/last-image")
                    && run_ok(
                        "xfconf-query",
                        &["-c", "xfce4-desktop", "-p", prop.trim(), "-s", &abs_str],
                    )
                {
                    updated = true;
                }
            }
            if updated {
                return Ok(());
            }
        }

        if (de.contains("hyprland") || de.contains("sway"))
            && run_ok("swww", &["img", &abs_str])
        {
            return Ok(());
        }

        if de.contains("hyprland")
            && run_ok("hyprctl", &["hyprpaper", "wallpaper", &format!(",{abs_str}")])
        {
            return Ok(());
        }

        if de.contains("sway")
            && run_ok("swaymsg", &["output", "*", "bg", &abs_str, "fill"])
        {
            return Ok(());
        }

        // Generic fallbacks for tiling WMs and unknown DEs.
        if run_ok("feh", &["--bg-fill", &abs_str])
            || run_ok("nitrogen", &["--set-zoom-fill", &abs_str])
            || run_ok(
                "gsettings",
                &["set", "org.gnome.desktop.background", "picture-uri", &uri],
            )
        {
            return Ok(());
        }

        Err("未能识别当前桌面环境，请安装 feh / gsettings / plasma-apply-wallpaperimage 或 swww"
            .to_string())
    }

    pub fn apply_per_monitor_wallpapers(paths: &[PathBuf]) -> Result<(), String> {
        if paths.is_empty() {
            return Err("没有可应用的壁纸".to_string());
        }
        if paths.len() > 1 {
            let mut args = vec!["--bg-fill".to_string()];
            for p in paths {
                if p.is_file() {
                    let abs = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
                    args.push(abs.to_string_lossy().to_string());
                }
            }
            if args.len() > 2
                && Command::new("feh")
                    .args(&args)
                    .status()
                    .is_ok_and(|s| s.success())
            {
                return Ok(());
            }
        }
        apply_same_wallpaper(&paths[0])
    }

    pub fn set_lock_screen(path: &Path) -> Result<(), String> {
        if !path.is_file() {
            return Err(format!("锁屏壁纸文件不存在: {}", path.display()));
        }
        let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let abs_str = abs.to_string_lossy().to_string();
        let uri = file_uri(&abs);
        let de = current_desktop_lower();

        if (de.contains("gnome") || de.contains("ubuntu") || de.contains("pop"))
            && run_ok(
                "gsettings",
                &["set", "org.gnome.desktop.screensaver", "picture-uri", &uri],
            )
        {
            return Ok(());
        }

        if (de.contains("kde") || de.contains("plasma"))
            && (run_ok(
                "kwriteconfig6",
                &[
                    "--file",
                    "kscreenlockerrc",
                    "--group",
                    "Greeter",
                    "--group",
                    "Wallpaper",
                    "--group",
                    "org.kde.image",
                    "--group",
                    "General",
                    "--key",
                    "Image",
                    &abs_str,
                ],
            ) || run_ok(
                "kwriteconfig5",
                &[
                    "--file",
                    "kscreenlockerrc",
                    "--group",
                    "Greeter",
                    "--group",
                    "Wallpaper",
                    "--group",
                    "org.kde.image",
                    "--group",
                    "General",
                    "--key",
                    "Image",
                    &abs_str,
                ],
            ))
        {
            return Ok(());
        }

        Err("当前 Linux 桌面环境暂不支持自动设置锁屏壁纸".to_string())
    }

    pub fn get_autostart() -> bool {
        autostart_desktop_path().is_some_and(|p| p.is_file())
    }

    pub fn set_autostart(enable: bool, exe_path: &Path) -> Result<(), String> {
        let Some(desktop_file) = autostart_desktop_path() else {
            return Err("未找到 HOME 目录".to_string());
        };
        if enable {
            if let Some(parent) = desktop_file.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("创建 autostart 目录失败: {e}"))?;
            }
            let content = format!(
                "[Desktop Entry]\nType=Application\nName=DailyWallpaper\nExec=\"{}\" --silent\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
                exe_path.to_string_lossy()
            );
            fs::write(&desktop_file, content).map_err(|e| format!("写入自启动配置失败: {e}"))
        } else {
            if desktop_file.is_file() {
                let _ = fs::remove_file(&desktop_file);
            }
            Ok(())
        }
    }

    pub fn pick_folder(initial_dir: Option<&Path>) -> Option<PathBuf> {
        let mut zenity = Command::new("zenity");
        zenity.args(["--file-selection", "--directory", "--title=选择壁纸保存文件夹"]);
        if let Some(dir) = initial_dir {
            zenity.arg(format!("--filename={}/", dir.to_string_lossy()));
        }
        if let Ok(out) = zenity.output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        let mut kdialog = Command::new("kdialog");
        kdialog.arg("--getexistingdirectory");
        if let Some(dir) = initial_dir {
            kdialog.arg(dir);
        }
        if let Ok(out) = kdialog.output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }

    pub fn open_in_explorer(path: &Path) {
        let _ = Command::new("xdg-open").arg(path).spawn();
    }

    pub fn open_url(url: &str) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        let clean = trimmed.strip_prefix("microsoft-edge:").unwrap_or(trimmed);
        let _ = Command::new("xdg-open").arg(clean).spawn();
    }

    pub fn apply_window_icon_by_title(_title: &str) {}
}

pub use imp::*;
