//! PastePigeon desktop app for Windows (Tauri 2 shell).
//!
//! The Rust side owns everything sensitive: device identity, Noise-encrypted
//! sessions, the local clipboard history and the Windows clipboard itself.
//! The React frontend only renders snapshots and invokes the commands below.

mod autostart;
mod clipboard;
mod commands;
mod dto;
mod net;
mod rate_limit;
mod state;
mod web;

use std::path::PathBuf;

use tauri::{AppHandle, Manager};

use state::AppState;

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let dir = resolve_data_dir(&handle)?;
            let state = AppState::load(dir).map_err(std::io::Error::other)?;
            let listener = state::bind_listener(&state);
            app.manage(state);
            app.manage(std::sync::Mutex::new(None::<web::WebServerHandle>));

            setup_tray(app)?;
            // The main window starts hidden (tauri.conf.json) so the startup
            // entry can launch straight into the tray with `--hidden`.
            let start_hidden = std::env::args().any(|arg| arg == "--hidden");
            if !start_hidden {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                }
            }
            clipboard::spawn_watcher(handle.clone());
            if let Some(listener) = listener {
                net::spawn_listener(handle.clone(), listener);
                net::spawn_discovery_responder(handle.clone());
            }
            web::restart_web_server(&handle);
            net::spawn_reconnect_loop(handle.clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // PastePigeon keeps running in the tray so clipboard sync never
                // stops just because the window was closed.
                let _ = window.hide();
                api.prevent_close();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::get_history,
            commands::update_profile,
            commands::set_settings,
            commands::set_sync_paused,
            commands::set_theme,
            commands::set_auto_reconnect,
            commands::set_lan_discovery,
            commands::set_autostart,
            commands::open_pairing,
            commands::list_network_candidates,
            commands::close_pairing,
            commands::respond_pairing,
            commands::history_action,
            commands::copy_history_item,
            commands::copy_text,
            commands::forget_device,
            commands::update_permissions,
            commands::send_text,
            commands::send_file,
            commands::send_history_item,
            commands::list_received_files,
            commands::open_received_folder,
            commands::connect_trusted_device,
        ])
        .run(tauri::generate_context!())
        .expect("error while running PastePigeon");
}

fn resolve_data_dir(app: &AppHandle) -> std::io::Result<PathBuf> {
    if let Ok(dir) = std::env::var("PIGEON_DATA_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    app.path()
        .app_data_dir()
        .map_err(|e| std::io::Error::other(format!("cannot resolve the app data folder: {e}")))
}

fn setup_tray(app: &mut tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri::Emitter;

    let open_item = MenuItem::with_id(app, "open", "Open PastePigeon", true, None::<&str>)?;
    let pair_item = MenuItem::with_id(app, "pair", "Pair a device…", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit PastePigeon", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open_item,
            &pair_item,
            &PredefinedMenuItem::separator(app)?,
            &quit_item,
        ],
    )?;
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))?;

    TrayIconBuilder::with_id("pastepigeon-tray")
        .icon(icon)
        .tooltip("PastePigeon — One clipboard. All your devices.")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main_window(app),
            "pair" => {
                show_main_window(app);
                let _ = app.emit("navigate", "pair");
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// Bring the main window back from the tray (also used when a pairing request
/// needs the user's attention).
pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}
