#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod net;
mod service;
mod theme;
mod tray;
mod ui;
mod wallpaper;

use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(target_os = "macos")]
use gpui::{KeyBinding, Menu, MenuItem, point};
use gpui::{
    App, AppContext, Bounds, QuitMode, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowHandle, WindowOptions, actions, px, size,
};

actions!(
    daily_wallpaper,
    [QuitApp, HideApp, ReopenWindow, NextWallpaperAction]
);

use crate::config::{effective_images_dir, load_config, load_state, save_config};
use crate::tray::{InstanceGuard, TrayCommand};
use crate::ui::{SharedCore, WallpaperView};

fn open_main_window(
    core: Arc<Mutex<SharedCore>>,
    window_slot: Arc<Mutex<Option<WindowHandle<WallpaperView>>>>,
    cx: &mut App,
) {
    // Reuse existing window if still open.
    let existing = window_slot.lock().ok().and_then(|g| *g);
    if let Some(handle) = existing {
        let updated = handle.update(cx, |view, window, cx| {
            view.sync_from_core(None, cx);
            window.activate_window();
        });
        if updated.is_ok() {
            cx.activate(true);
            return;
        }
    }

    let bounds = Bounds::centered(None, size(px(1440.0), px(900.0)), cx);
    #[cfg(target_os = "windows")]
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("每日壁纸".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        window_decorations: Some(WindowDecorations::Client),
        window_min_size: Some(size(px(860.0), px(540.0))),
        window_background: WindowBackgroundAppearance::MicaBackdrop,
        focus: true,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("每日壁纸".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.0), px(14.0))),
        }),
        window_decorations: None,
        window_min_size: Some(size(px(860.0), px(540.0))),
        window_background: WindowBackgroundAppearance::Blurred,
        focus: true,
        ..Default::default()
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("每日壁纸".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        window_decorations: Some(WindowDecorations::Client),
        window_min_size: Some(size(px(860.0), px(540.0))),
        window_background: WindowBackgroundAppearance::Opaque,
        focus: true,
        ..Default::default()
    };

    let task = cx.open_window(options, move |window, cx| {
        cx.new(|cx| WallpaperView::new(Arc::clone(&core), window, cx))
    });
    cx.spawn(async move |cx| {
        if let Ok(handle) = task.await {
            if let Ok(mut guard) = window_slot.lock() {
                *guard = Some(handle);
            }
            cx.update(|cx| {
                cx.activate(true);
            });
            crate::wallpaper::apply_window_icon_by_title("每日壁纸");
        }
    })
    .detach();
}

fn trigger_daily_bg(
    core: Arc<Mutex<SharedCore>>,
    window_slot: Arc<Mutex<Option<WindowHandle<WallpaperView>>>>,
    force: bool,
    cx: &mut App,
) {
    let (cfg, st) = {
        let guard = core.lock().unwrap_or_else(|e| e.into_inner());
        (guard.config.clone(), guard.state.clone())
    };
    if !force && !cfg.auto_daily {
        return;
    }

    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move { service::update_daily(&cfg, st, force) })
            .await;

        let status = match &result {
            Ok(outcome) => {
                if let Ok(mut guard) = core.lock() {
                    guard.state = outcome.state.clone();
                }
                if let Some(entry) = &outcome.state.current_entry {
                    tray::update_tooltip(&format!("每日壁纸 · {}", entry.title));
                }
                Some((outcome.message.clone(), false))
            }
            Err(err) => Some((err.clone(), true)),
        };

        let existing = window_slot.lock().ok().and_then(|g| *g);
        if let Some(handle) = existing {
            let _ = handle.update(cx, |view, _window, cx| {
                view.sync_from_core(status, cx);
            });
        }
    })
    .detach();
}

fn trigger_next_bg(
    core: Arc<Mutex<SharedCore>>,
    window_slot: Arc<Mutex<Option<WindowHandle<WallpaperView>>>>,
    cx: &mut App,
) {
    let (cfg, st) = {
        let guard = core.lock().unwrap_or_else(|e| e.into_inner());
        (guard.config.clone(), guard.state.clone())
    };
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move { service::switch_next(&cfg, st) })
            .await;

        let status = match &result {
            Ok(outcome) => {
                if let Ok(mut guard) = core.lock() {
                    guard.state = outcome.state.clone();
                }
                if let Some(entry) = &outcome.state.current_entry {
                    tray::update_tooltip(&format!("每日壁纸 · {}", entry.title));
                }
                Some((outcome.message.clone(), false))
            }
            Err(err) => Some((err.clone(), true)),
        };

        let existing = window_slot.lock().ok().and_then(|g| *g);
        if let Some(handle) = existing {
            let _ = handle.update(cx, |view, _window, cx| {
                view.sync_from_core(status, cx);
            });
        }
    })
    .detach();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let silent = args.iter().any(|a| a == "--silent");
    let once = args.iter().any(|a| a == "--once");
    let next = args.iter().any(|a| a == "--next");

    if once {
        let cfg = load_config();
        net::set_proxy_mode(cfg.proxy_mode);
        let st = load_state();
        if let Err(e) = service::update_daily(&cfg, st, false) {
            eprintln!("update_daily failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if let InstanceGuard::Secondary = tray::ensure_single_instance(next) {
        return;
    }

    let mut cfg = load_config();
    net::set_proxy_mode(cfg.proxy_mode);
    cfg.autostart = wallpaper::get_autostart();
    let _ = save_config(&cfg);
    let state = load_state();
    let monitor_count = wallpaper::list_monitors().len().max(1);

    let initial_tip = state
        .current_entry
        .as_ref()
        .map(|e| format!("每日壁纸 · {}", e.title))
        .unwrap_or_else(|| "每日壁纸".to_string());

    let core = Arc::new(Mutex::new(SharedCore {
        config: cfg,
        state,
        monitor_count,
    }));
    let window_slot: Arc<Mutex<Option<WindowHandle<WallpaperView>>>> = Arc::new(Mutex::new(None));
    let tray_rx = tray::start_tray(initial_tip);

    let core_app = Arc::clone(&core);
    let slot_app = Arc::clone(&window_slot);
    let core_reopen = Arc::clone(&core);
    let slot_reopen = Arc::clone(&window_slot);

    let app = gpui_platform::application().with_quit_mode(QuitMode::Explicit);
    app.on_reopen(move |cx| {
        open_main_window(Arc::clone(&core_reopen), Arc::clone(&slot_reopen), cx);
    });
    app.run(move |cx: &mut App| {
            let core_act_reopen = Arc::clone(&core_app);
            let slot_act_reopen = Arc::clone(&slot_app);
            cx.on_action(move |_: &ReopenWindow, cx| {
                open_main_window(Arc::clone(&core_act_reopen), Arc::clone(&slot_act_reopen), cx);
            });
            let core_act_next = Arc::clone(&core_app);
            let slot_act_next = Arc::clone(&slot_app);
            cx.on_action(move |_: &NextWallpaperAction, cx| {
                trigger_next_bg(Arc::clone(&core_act_next), Arc::clone(&slot_act_next), cx);
            });
            cx.on_action(|_: &HideApp, cx| {
                cx.hide();
            });
            cx.on_action(|_: &QuitApp, cx| {
                tray::remove_tray_icon();
                cx.quit();
            });

            #[cfg(target_os = "macos")]
            {
                cx.bind_keys([
                    KeyBinding::new("cmd-q", QuitApp, None),
                    KeyBinding::new("cmd-h", HideApp, None),
                ]);
                cx.set_menus(vec![
                    Menu {
                        name: "每日壁纸".into(),
                        items: vec![
                            MenuItem::action("打开主窗口", ReopenWindow),
                            MenuItem::Separator,
                            MenuItem::action("隐藏 每日壁纸", HideApp),
                            MenuItem::Separator,
                            MenuItem::action("退出 每日壁纸", QuitApp),
                        ],
                        disabled: false,
                    },
                    Menu {
                        name: "壁纸".into(),
                        items: vec![MenuItem::action("切换下一张壁纸", NextWallpaperAction)],
                        disabled: false,
                    },
                ]);
            }

            if !silent {
                open_main_window(Arc::clone(&core_app), Arc::clone(&slot_app), cx);
            }

            if next {
                trigger_next_bg(Arc::clone(&core_app), Arc::clone(&slot_app), cx);
            } else {
                trigger_daily_bg(Arc::clone(&core_app), Arc::clone(&slot_app), false, cx);
            }

            // Tray command listener
            let core_tray = Arc::clone(&core_app);
            let slot_tray = Arc::clone(&slot_app);
            cx.spawn(async move |cx| {
                while let Ok(cmd) = tray_rx.recv_async().await {
                    let core_c = Arc::clone(&core_tray);
                    let slot_c = Arc::clone(&slot_tray);
                    cx.update(|cx| match cmd {
                        TrayCommand::OpenWindow => {
                            open_main_window(core_c, slot_c, cx);
                        }
                        TrayCommand::NextWallpaper => {
                            trigger_next_bg(core_c, slot_c, cx);
                        }
                        TrayCommand::OpenFolder => {
                            let dir = {
                                let guard = core_c.lock().unwrap_or_else(|e| e.into_inner());
                                effective_images_dir(&guard.config)
                            };
                            wallpaper::open_in_explorer(&dir);
                        }
                        TrayCommand::Quit => {
                            tray::remove_tray_icon();
                            cx.quit();
                        }
                    });
                }
            })
            .detach();

            // Lightweight daily check timer using configured interval (instant skip on same day)
            let core_timer = Arc::clone(&core_app);
            let slot_timer = Arc::clone(&slot_app);
            cx.spawn(async move |cx| {
                loop {
                    let mins = {
                        let guard = core_timer.lock().unwrap_or_else(|e| e.into_inner());
                        guard.config.check_interval_mins.max(5)
                    };
                    cx.background_executor()
                        .timer(Duration::from_secs(u64::from(mins) * 60))
                        .await;
                    let core_c = Arc::clone(&core_timer);
                    let slot_c = Arc::clone(&slot_timer);
                    cx.update(|cx| {
                        trigger_daily_bg(core_c, slot_c, false, cx);
                    });
                }
            })
            .detach();
        });
}
