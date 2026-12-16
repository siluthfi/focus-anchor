// No console window for the desktop app (CLI flags re-attach to the parent console).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bb_io;
mod cli;
mod commands;
mod controller;
mod windows;
mod winsys;

use std::sync::Mutex;
use std::time::Duration;

use controller::{Controller, Effect};
use focus_anchor_core::i18n::tr;
use focus_anchor_core::Store;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// Ids of the registered capture / interrupt shortcuts.
#[derive(Default)]
struct Hotkeys {
    capture: Option<u32>,
    sela: Option<u32>,
}

fn main() {
    let initial = match cli::handle() {
        cli::Outcome::Exit(code) => std::process::exit(code),
        cli::Outcome::Launch(action) => action,
    };

    let store = match Store::open_default() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("focus-anchor: cannot open the database: {e}");
            std::process::exit(1);
        }
    };

    tauri::Builder::default()
        // Must be first: a second launch forwards its flags here and exits.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            let action = cli::action_from_args(argv.iter().skip(1).map(String::as_str));
            dispatch_action(app, action);
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    let ids = app.state::<Mutex<Hotkeys>>();
                    let ids = ids
                        .lock()
                        .map(|h| (h.capture, h.sela))
                        .unwrap_or((None, None));
                    let sela = Some(shortcut.id()) == ids.1;
                    if sela || Some(shortcut.id()) == ids.0 {
                        let params = if sela {
                            vec![("sela", "1".to_string())]
                        } else {
                            vec![]
                        };
                        run_effects(app, vec![Effect::Open("capture", params)]);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(Controller::new(store))
        .manage(Mutex::new(Hotkeys::default()))
        .invoke_handler(tauri::generate_handler![
            commands::boot,
            commands::hud_view,
            commands::toggle_focus,
            commands::complete_active,
            commands::complete_task,
            commands::set_task_progress,
            commands::return_to_work,
            commands::toggle_compact,
            commands::toggle_pet,
            commands::open_window,
            commands::capture_task,
            commands::task_images,
            commands::get_task,
            commands::active_task,
            commands::update_task,
            commands::save_done_notes,
            commands::add_subtask,
            commands::toggle_subtask,
            commands::delete_subtask,
            commands::link_thread,
            commands::unlink_thread,
            commands::bb_threads,
            commands::open_bb,
            commands::timebox_action,
            commands::overlay_action,
            commands::queue_view,
            commands::calendar_view,
            commands::done_view,
            commands::queue_op,
            commands::quick_add,
            commands::copy_markdown,
            commands::export_markdown,
            commands::settings_view,
            commands::save_settings,
            commands::pet_init,
            commands::activity_sessions,
            commands::import_pet,
            commands::setup_claude_hooks,
            commands::pet_sheet,
            commands::select_pet,
            commands::pet_hide,
            commands::pet_reset_position,
            commands::check_update,
            commands::install_update,
        ])
        .on_window_event(|window, event| match event {
            WindowEvent::Moved(pos) => {
                let key = match window.label() {
                    "hud" => "hud_pos",
                    "pet" => "pet_pos",
                    _ => return,
                };
                if window.is_visible().unwrap_or(false) {
                    let p = windows::logical_pos(window, pos);
                    window
                        .app_handle()
                        .state::<Controller>()
                        .lock()
                        .queue_position(key, p.x, p.y);
                }
            }
            WindowEvent::CloseRequested { api, .. } if window.label() == "hud" => {
                // The HUD lives for the whole session; the tray "Quit" ends the app.
                api.prevent_close();
                let _ = window.hide();
            }
            _ => {}
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            build_tray(&handle)?;

            let (hud_pos, pet_pos, pet_on, hotkey, autostart) = {
                let ctl = handle.state::<Controller>();
                let inner = ctl.lock();
                (
                    inner.store.get_setting("hud_pos"),
                    inner.store.get_setting("pet_pos"),
                    inner.pet_available(),
                    inner.store.get_setting("capture_hotkey"),
                    inner.store.get_bool_setting("autostart"),
                )
            };
            if !pet_on {
                windows::open(&handle, "hud", &[], Some(hud_pos));
            }
            if pet_on {
                windows::open(&handle, "pet", &[], Some(pet_pos));
                handle.state::<Controller>().lock().pet_visible = true;
            }
            register_hotkeys(&handle, &hotkey);
            sync_autostart(&handle, autostart);
            dispatch_action(&handle, initial.clone());

            // 1 s tick: timebox countdown + detour guard.
            let tick_handle = handle.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(1));
                tick_handle.state::<Controller>().tick(&tick_handle);
            });

            // Shared, bounded local readers for BB, Codex, and Claude activity.
            let activity_handle = handle.clone();
            std::thread::spawn(move || {
                let mut collector = focus_anchor_core::activity::Collector::default();
                loop {
                    let sessions = collector.collect();
                    let ctl = activity_handle.state::<Controller>();
                    let changed = {
                        let mut current = ctl.activity.lock().unwrap_or_else(|e| e.into_inner());
                        let changed =
                            !focus_anchor_core::activity::same_display(&current, &sessions);
                        *current = sessions.clone();
                        changed
                    };
                    if changed {
                        let _ = activity_handle.emit("fa://activity", &sessions);
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
            // BB bridge watcher.
            let bb_handle = handle.clone();
            std::thread::spawn(move || {
                let mut watcher = bb_io::BridgeWatcher::new();
                loop {
                    let enabled = bb_handle
                        .state::<Controller>()
                        .lock()
                        .store
                        .get_bool_setting("bb_monitor_enabled");
                    if enabled {
                        if let Some(snap) = watcher.poll() {
                            bb_handle
                                .state::<Controller>()
                                .handle_snapshot(&bb_handle, snap);
                        }
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Focus Anchor")
        .run(|_app, event| {
            // Closing the queue or a dialog must not quit: the HUD and tray keep running.
            if let tauri::RunEvent::ExitRequested {
                api, code: None, ..
            } = event
            {
                api.prevent_exit();
            }
        });
}

fn dispatch_action(app: &AppHandle, action: Option<cli::Action>) {
    let fx = match action {
        Some(cli::Action::Capture) => vec![Effect::Open("capture", vec![])],
        Some(cli::Action::Sela) => vec![Effect::Open("capture", vec![("sela", "1".into())])],
        Some(cli::Action::Queue) => vec![Effect::Open("queue", vec![])],
        Some(cli::Action::Pets) => vec![Effect::Open("queue", vec![("tab", "settings".into())])],
        Some(cli::Action::Activity) => {
            vec![Effect::Open("queue", vec![("tab", "activity".into())])]
        }
        Some(cli::Action::Calendar) => {
            vec![Effect::Open("queue", vec![("tab", "calendar".into())])]
        }
        Some(cli::Action::Quit) => {
            app.exit(0);
            return;
        }
        Some(cli::Action::Show) | None => {
            if let Some(window) = app
                .get_webview_window("pet")
                .or_else(|| app.get_webview_window("hud"))
            {
                let _ = window.show();
            }
            return;
        }
    };
    run_effects(app, fx);
}

/// Execute effects collected by the controller, outside its lock.
pub fn run_effects(app: &AppHandle, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::Open(kind, params) => {
                let handle = app.clone();
                // Build windows off the caller's thread: never block the event loop.
                std::thread::spawn(move || {
                    if kind == "overlay" && windows::exists(&handle, "overlay") {
                        return;
                    }
                    windows::open(&handle, kind, &params, None);
                });
            }
            Effect::Close(kind) => windows::close(app, kind),
            Effect::Activate(id) => {
                winsys::activate_window(id);
            }
            Effect::Pet(payload) => {
                let _ = app.emit_to("pet", "fa://pet", payload);
            }
            Effect::OpenBb(tid) => bb_io::open_bb_thread(&tid),
            Effect::Resolve(ids) => app.state::<Controller>().resolve(app, ids),
            Effect::PetVisible(show) => {
                app.state::<Controller>().lock().pet_visible = show;
                if show {
                    let pos = app
                        .state::<Controller>()
                        .lock()
                        .store
                        .get_setting("pet_pos");
                    match app.get_webview_window("pet") {
                        Some(w) => {
                            let _ = w.show();
                        }
                        None => {
                            let handle = app.clone();
                            std::thread::spawn(move || {
                                windows::open(&handle, "pet", &[], Some(pos));
                            });
                        }
                    }
                } else if let Some(w) = app.get_webview_window("pet") {
                    let _ = w.hide();
                }
            }
            Effect::Hotkey(combo) => register_hotkeys(app, &combo),
            Effect::Autostart(on) => sync_autostart(app, on),
            Effect::LanguageChanged => {
                let _ = build_tray(app);
                let _ = app.emit("fa://lang", ());
            }
        }
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "show", tr("tray.show_hud", &[]), true, None::<&str>)?,
            &MenuItem::with_id(app, "capture", tr("tray.capture", &[]), true, None::<&str>)?,
            &MenuItem::with_id(app, "sela", tr("tray.sela", &[]), true, None::<&str>)?,
            &MenuItem::with_id(app, "queue", tr("tray.queue", &[]), true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", tr("tray.quit", &[]), true, None::<&str>)?,
        ],
    )?;
    if let Some(tray) = app.tray_by_id("main") {
        tray.set_menu(Some(menu))?;
        return Ok(());
    }
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("Focus Anchor")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let action = match event.id().as_ref() {
                "show" => cli::Action::Show,
                "capture" => cli::Action::Capture,
                "sela" => cli::Action::Sela,
                "queue" => cli::Action::Queue,
                "quit" => cli::Action::Quit,
                _ => return,
            };
            dispatch_action(app, Some(action));
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                dispatch_action(tray.app_handle(), Some(cli::Action::Show));
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// "Ctrl+Alt+T" → capture; the same combo plus Shift → interrupt. Empty disables both.
fn register_hotkeys(app: &AppHandle, combo: &str) {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let mut ids = Hotkeys::default();
    let combo = combo.trim();
    if !combo.is_empty() {
        let sela_combo = if combo.to_lowercase().contains("shift") {
            combo.to_string()
        } else {
            format!("Shift+{combo}")
        };
        let mut failed = false;
        for (text, slot) in [(combo.to_string(), 0), (sela_combo, 1)] {
            let parsed = text.parse::<Shortcut>().ok().map(|sc| (sc.id(), sc));
            match parsed {
                Some((id, sc)) if gs.register(sc).is_ok() => {
                    if slot == 0 {
                        ids.capture = Some(id);
                    } else {
                        ids.sela = Some(id);
                    }
                }
                _ => failed = true,
            }
        }
        if failed {
            let ctl = app.state::<Controller>();
            ctl.lock()
                .flash(tr("banner.hotkey_failed", &[("combo", combo)]), 8.0);
            ctl.broadcast(app, false);
        }
    }
    if let Ok(mut slot) = app.state::<Mutex<Hotkeys>>().lock() {
        *slot = ids;
    }
}

fn sync_autostart(app: &AppHandle, on: bool) {
    let launcher = app.autolaunch();
    let enabled = launcher.is_enabled().unwrap_or(false);
    if on && !enabled {
        let _ = launcher.enable();
    } else if !on && enabled {
        let _ = launcher.disable();
    }
}
