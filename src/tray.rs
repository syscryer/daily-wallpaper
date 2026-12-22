#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    OpenWindow,
    NextWallpaper,
    OpenFolder,
    Quit,
}

#[allow(dead_code)]
pub enum InstanceGuard {
    Primary,
    Secondary,
}

#[cfg(target_os = "windows")]
mod imp {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::thread;

    use flume::{Receiver, Sender};
    use windows::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HGDIOBJ};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, HICON,
        ICONINFO, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MF_SEPARATOR, MF_STRING, MSG,
        PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu, TranslateMessage, WM_APP,
        WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW, WS_EX_TOOLWINDOW,
        WS_POPUP,
    };
    use windows::core::PCWSTR;

    use super::{InstanceGuard, TrayCommand};

    const TRAY_CLASS: &str = "DailyWallpaperTrayClass";
    const MUTEX_NAME: &str = r"Local\DailyWallpaperSingleInstance";
    const WM_TRAY_ICON: u32 = WM_APP + 1;
    const WM_IPC_OPEN: u32 = WM_APP + 10;
    const WM_IPC_NEXT: u32 = WM_APP + 11;

    const ID_OPEN: u32 = 1001;
    const ID_NEXT: u32 = 1002;
    const ID_FOLDER: u32 = 1003;
    const ID_QUIT: u32 = 1004;

    static TRAY_SENDER: OnceLock<Sender<TrayCommand>> = OnceLock::new();
    static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
    static MUTEX_HANDLE: AtomicIsize = AtomicIsize::new(0);

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn ensure_single_instance(forward_next: bool) -> InstanceGuard {
        let name = to_wide_null(MUTEX_NAME);
        let handle: HANDLE =
            unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())).unwrap_or_default() };
        let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already {
            let class_wide = to_wide_null(TRAY_CLASS);
            if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR(class_wide.as_ptr()), PCWSTR::null()) }
                && !hwnd.0.is_null()
            {
                let msg = if forward_next {
                    WM_IPC_NEXT
                } else {
                    WM_IPC_OPEN
                };
                unsafe {
                    let _ = PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0));
                }
            }
            return InstanceGuard::Secondary;
        }
        MUTEX_HANDLE.store(handle.0 as isize, Ordering::SeqCst);
        InstanceGuard::Primary
    }

    pub fn start_tray(initial_tip: String) -> Receiver<TrayCommand> {
        let (tx, rx) = flume::unbounded();
        let _ = TRAY_SENDER.set(tx);

        thread::Builder::new()
            .name("daily-wallpaper-tray".to_string())
            .spawn(move || unsafe { run_tray_loop(initial_tip) })
            .ok();

        rx
    }

    pub fn update_tooltip(tip: &str) {
        let raw = TRAY_HWND.load(Ordering::SeqCst);
        if raw == 0 {
            return;
        }
        let hwnd = HWND(raw as *mut _);
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        fill_tip(&mut nid.szTip, tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove_tray_icon() {
        let raw = TRAY_HWND.swap(0, Ordering::SeqCst);
        if raw == 0 {
            return;
        }
        let hwnd = HWND(raw as *mut _);
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = PostMessageW(Some(hwnd), WM_DESTROY, WPARAM(0), LPARAM(0));
        }
    }

    fn fill_tip(dest: &mut [u16; 128], text: &str) {
        dest.fill(0);
        for (i, ch) in text.encode_utf16().take(127).enumerate() {
            dest[i] = ch;
        }
    }

    unsafe fn create_sunrise_icon() -> HICON {
        let w = 32i32;
        let h = 32i32;
        let mut pixels = vec![0u32; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let nx = (x as f32 + 0.5) / w as f32;
                let ny = (y as f32 + 0.5) / h as f32;
                let cx = (nx - 0.5).abs() - 0.34;
                let cy = (ny - 0.5).abs() - 0.34;
                let d = (cx.max(0.0).powi(2) + cy.max(0.0).powi(2)).sqrt() + cx.max(cy).min(0.0);
                if d > 0.14 {
                    pixels[(y * w + x) as usize] = 0x0000_0000;
                    continue;
                }
                let sun_d = ((nx - 0.62).powi(2) + (ny - 0.36).powi(2)).sqrt();
                let hill1 = 0.68 - 0.24 * (1.0 - ((nx - 0.30).abs() * 2.6).min(1.0));
                let hill2 = 0.72 - 0.20 * (1.0 - ((nx - 0.74).abs() * 2.5).min(1.0));
                let (r, g, b) = if ny > hill1 || ny > hill2 {
                    if ny > hill1 && ny <= hill2 + 0.04 {
                        (22u32, 92, 168)
                    } else {
                        (12u32, 58, 122)
                    }
                } else if sun_d < 0.13 {
                    (255u32, 214, 102)
                } else {
                    let r = (24.0 + ny * 95.0) as u32;
                    let g = (118.0 + ny * 88.0) as u32;
                    let b = (210.0 + ny * 35.0).min(255.0) as u32;
                    (r, g, b)
                };
                pixels[(y * w + x) as usize] = (0xFFu32 << 24) | (r << 16) | (g << 8) | b;
            }
        }
        let color_bmp = unsafe { CreateBitmap(w, h, 1, 32, Some(pixels.as_ptr().cast())) };
        let mask_bytes = vec![0u8; ((w * h) / 8) as usize];
        let mask_bmp = unsafe { CreateBitmap(w, h, 1, 1, Some(mask_bytes.as_ptr().cast())) };
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = unsafe { CreateIconIndirect(&info).unwrap_or_default() };
        unsafe {
            let _ = DeleteObject(HGDIOBJ(color_bmp.0));
            let _ = DeleteObject(HGDIOBJ(mask_bmp.0));
        }
        icon
    }

    unsafe fn show_context_menu(hwnd: HWND) {
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };
        let open_s = to_wide_null("打开主界面");
        let next_s = to_wide_null("切换下一张壁纸");
        let dir_s = to_wide_null("打开壁纸目录");
        let quit_s = to_wide_null("退出");

        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, ID_OPEN as usize, PCWSTR(open_s.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, ID_NEXT as usize, PCWSTR(next_s.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, ID_FOLDER as usize, PCWSTR(dir_s.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, ID_QUIT as usize, PCWSTR(quit_s.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
                pt.x,
                pt.y,
                Some(0),
                hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            let selected = cmd.0 as u32;
            if let Some(tx) = TRAY_SENDER.get() {
                match selected {
                    ID_OPEN => {
                        let _ = tx.send(TrayCommand::OpenWindow);
                    }
                    ID_NEXT => {
                        let _ = tx.send(TrayCommand::NextWallpaper);
                    }
                    ID_FOLDER => {
                        let _ = tx.send(TrayCommand::OpenFolder);
                    }
                    ID_QUIT => {
                        let _ = tx.send(TrayCommand::Quit);
                    }
                    _ => {}
                }
            }
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY_ICON => {
                let event = (lparam.0 & 0xFFFF) as u32;
                match event {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        if let Some(tx) = TRAY_SENDER.get() {
                            let _ = tx.send(TrayCommand::OpenWindow);
                        }
                    }
                    WM_RBUTTONUP => unsafe { show_context_menu(hwnd) },
                    _ => {}
                }
                LRESULT(0)
            }
            WM_IPC_OPEN => {
                if let Some(tx) = TRAY_SENDER.get() {
                    let _ = tx.send(TrayCommand::OpenWindow);
                }
                LRESULT(0)
            }
            WM_IPC_NEXT => {
                if let Some(tx) = TRAY_SENDER.get() {
                    let _ = tx.send(TrayCommand::NextWallpaper);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn load_embedded_icon(size: i32) -> Option<HICON> {
        let hinst = unsafe { GetModuleHandleW(None).ok()? };
        let handle = unsafe {
            LoadImageW(
                Some(hinst.into()),
                PCWSTR(1 as *const u16),
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
            .ok()?
        };
        if handle.0.is_null() {
            None
        } else {
            Some(HICON(handle.0))
        }
    }

    unsafe fn run_tray_loop(initial_tip: String) {
        let class_wide = to_wide_null(TRAY_CLASS);
        let title_wide = to_wide_null("DailyWallpaperTray");
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_wide.as_ptr()),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let Ok(hwnd) = (unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(class_wide.as_ptr()),
                PCWSTR(title_wide.as_ptr()),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }) else {
            return;
        };
        TRAY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

        let icon = load_embedded_icon(32).unwrap_or_else(|| unsafe { create_sunrise_icon() });
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: icon,
            ..Default::default()
        };
        fill_tip(&mut nid.szTip, &initial_tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            if !icon.0.is_null() {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use std::sync::OnceLock;

    use flume::{Receiver, Sender};

    use super::{InstanceGuard, TrayCommand};

    static TRAY_SENDER_HOLD: OnceLock<Sender<TrayCommand>> = OnceLock::new();

    pub fn ensure_single_instance(_forward_next: bool) -> InstanceGuard {
        InstanceGuard::Primary
    }

    pub fn start_tray(_initial_tip: String) -> Receiver<TrayCommand> {
        let (tx, rx) = flume::unbounded();
        let _ = TRAY_SENDER_HOLD.set(tx);
        rx
    }

    pub fn update_tooltip(_tip: &str) {}

    pub fn remove_tray_icon() {}
}

pub use imp::*;
