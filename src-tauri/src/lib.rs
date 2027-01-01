//! Goliath Download Manager — Tauri backend entry point.

pub mod bridge;
pub mod categories;
pub mod clipboard;
mod commands;
pub mod db;
pub mod engine;
pub mod filename;
pub mod integration;
pub mod manager;
pub mod models;
pub mod probe;
pub mod ratelimit;
pub mod startup;
pub mod updater;

#[cfg(test)]
mod manager_tests;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{Manager, RunEvent, WindowEvent};

use crate::commands::AppState;
use crate::manager::{DownloadManager, EventBus};
use crate::models::DATA_DIR_NAME;
use crate::updater::Updater;

/// Resolve the shared per-user data directory:
/// * Windows: `%APPDATA%\GoliathDownloadManager`
/// * macOS: `~/Library/Application Support/GoliathDownloadManager`
/// * Linux: `$XDG_DATA_HOME/GoliathDownloadManager` or `~/.local/share/GoliathDownloadManager`
pub fn app_data_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os("GOLIATH_DATA_DIR") {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    let base = dirs::data_dir().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local")
            .join("share")
    });
    base.join(DATA_DIR_NAME)
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn toggle_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let visible = window.is_visible().unwrap_or(false);
        let minimized = window.is_minimized().unwrap_or(false);
        if visible && !minimized {
            let _ = window.hide();
        } else {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
}

fn setup_tray(app: &mut tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri::Emitter;

    let show = MenuItem::with_id(app, "tray_show", "Show Goliath", true, None::<&str>)?;
    let new_download =
        MenuItem::with_id(app, "tray_new_download", "New Download", true, None::<&str>)?;
    let pause_all = MenuItem::with_id(app, "tray_pause_all", "Pause All", true, None::<&str>)?;
    let resume_all = MenuItem::with_id(app, "tray_resume_all", "Resume All", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray_quit", "Quit Goliath", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &show,
            &new_download,
            &pause_all,
            &resume_all,
            &separator,
            &quit,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id("goliath-tray")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip(crate::models::APP_NAME)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "tray_show" => show_main_window(app),
            "tray_new_download" => {
                show_main_window(app);
                let _ = app.emit("ui://new-download", serde_json::Value::Null);
            }
            "tray_pause_all" => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.manager.pause_all();
                }
            }
            "tray_resume_all" => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.manager.resume_all();
                }
            }
            "tray_quit" => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.quitting.store(true, Ordering::SeqCst);
                    state.manager.shutdown();
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Build and run the Tauri application.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let single_instance = tauri_plugin_single_instance::init(|app, _argv, _cwd| {
        show_main_window(app);
    });

    let builder = tauri::Builder::default()
        // Single-instance must be registered first.
        .plugin(single_instance)
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_app_info,
            commands::get_settings,
            commands::update_settings,
            commands::list_downloads,
            commands::list_grabbed_links,
            commands::add_downloads,
            commands::start_download,
            commands::pause_download,
            commands::resume_download,
            commands::retry_download,
            commands::cancel_download,
            commands::remove_download,
            commands::pause_all,
            commands::resume_all,
            commands::clear_completed,
            commands::set_download_category,
            commands::set_download_speed_limit,
            commands::list_pending_confirmations,
            commands::prepare_download_confirmation,
            commands::get_category_save_dir,
            commands::get_free_space,
            commands::confirm_pending_download,
            commands::cancel_pending_download,
            commands::download_grabbed_link,
            commands::dismiss_grabbed_link,
            commands::clear_grabbed_links,
            commands::grab_clipboard_now,
            commands::read_clipboard_text,
            commands::get_integration_status,
            commands::install_extension_integration,
            commands::uninstall_extension_integration,
            commands::open_browser_extensions_page,
            commands::open_path,
            commands::reveal_path,
            commands::open_url,
            commands::check_for_update,
            commands::download_update,
            commands::apply_update,
        ])
        .setup(|app| {
            let data_dir = app_data_dir();
            std::fs::create_dir_all(&data_dir)?;
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("goliath-download-manager.exe"));
            let exe_dir = exe
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| data_dir.clone());
            let bus = EventBus::Tauri(app.handle().clone());
            let manager = DownloadManager::new(&data_dir, bus.clone())?;
            let updater = Updater::new(&data_dir, bus.clone(), &exe)?;
            let settings = manager.settings_snapshot();

            app.manage(AppState {
                manager: manager.clone(),
                updater: updater.clone(),
                quitting: AtomicBool::new(false),
                exe_dir,
            });

            // Keep the Windows startup entry in sync with the saved setting
            // (and pointed at the current executable for portable installs).
            startup::sync(settings.launch_at_startup, &exe);

            setup_tray(app)?;

            // Remove any stale descriptor left by a previous crash before the bridge binds.
            bridge::cleanup_bridge_file(&data_dir);

            // Start scheduler/ticker and the loopback bridge inside the Tauri runtime.
            let mgr_for_start = manager.clone();
            let data_dir_for_bridge = data_dir.clone();
            tauri::async_runtime::spawn(async move {
                mgr_for_start.start();
                match bridge::start_bridge(mgr_for_start.clone(), &data_dir_for_bridge).await {
                    Ok(handle) => {
                        eprintln!("[goliath] local bridge listening on 127.0.0.1:{}", handle.port);
                    }
                    Err(e) => eprintln!("[goliath] {e}"),
                }
            });

            // Clipboard monitor thread (never blocks the Tokio runtime).
            clipboard::spawn_monitor(manager.clone());

            // Background update check after ~3 s.
            let updater_for_check = updater.clone();
            let manifest_url = settings.effective_manifest_url();
            let auto_check = settings.auto_check_updates;
            tauri::async_runtime::spawn(async move {
                updater::startup_check(updater_for_check, manifest_url, auto_check).await;
            });

            // Show or keep hidden (start minimized) the main window.
            if let Some(window) = app.get_webview_window("main") {
                if settings.start_minimized {
                    let _ = window.hide();
                } else {
                    let _ = window.show();
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                if !state.quitting.load(Ordering::SeqCst) && state.manager.close_to_tray() {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building Goliath Download Manager");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<AppState>() {
                state.manager.shutdown();
                bridge::cleanup_bridge_file(&state.manager.data_dir);
            }
        }
    });
}
