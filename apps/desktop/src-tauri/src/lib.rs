mod autostart;
mod commands;
mod state;

use state::AppState;
use std::sync::Arc;
use tauri::{Manager, RunEvent};
use tracing_subscriber::EnvFilter;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    let _single_instance_guard = match allmount_platform_windows::acquire_single_instance_or_focus() {
        Some(guard) => guard,
        None => return,
    };

    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .try_init();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Hide the main window immediately on Windows autostart before initializing services.
            if autostart::launched_from_autostart() {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }

            let handle = app.handle().clone();
            let app_state = tauri::async_runtime::block_on(AppState::initialize(handle))
                .map_err(|e| std::io::Error::other(e.to_string()))?;

            // Keep the per-user Windows startup entry in sync with the saved setting so it
            // always points at the current executable after an install or update.
            match app_state.db.load_settings() {
                Ok(settings) => {
                    if let Err(error) = autostart::set_enabled(settings.launch_on_startup) {
                        tracing::warn!(%error, "failed to update Windows startup entry");
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "failed to load settings for Windows startup entry");
                }
            }

            app.manage(app_state);

            let show_item = tauri::menu::MenuItem::with_id(
                app,
                "tray_show",
                "Open ALLMOUNT",
                true,
                None::<&str>,
            )?;
            let quit_item = tauri::menu::MenuItem::with_id(
                app,
                "tray_quit",
                "Quit ALLMOUNT (Unmount Drives)",
                true,
                None::<&str>,
            )?;
            let tray_menu = tauri::menu::Menu::with_items(app, &[&show_item, &quit_item])?;

            let mut tray_builder = tauri::tray::TrayIconBuilder::with_id("allmount-tray")
                .menu(&tray_menu)
                .tooltip("ALLMOUNT — Virtual Cloud Drives Active")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "tray_show" => {
                        if let Some(window) = tauri::Manager::get_webview_window(app, "main") {
                            let _ = window.show();
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                        }
                    }
                    "tray_quit" => {
                        if let Some(state) = app.try_state::<Arc<AppState>>() {
                            tauri::async_runtime::block_on(state.drives.unmount_all());
                        }
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let tauri::tray::TrayIconEvent::Click {
                        button: tauri::tray::MouseButton::Left,
                        button_state: tauri::tray::MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(window) = tauri::Manager::get_webview_window(app, "main") {
                            let _ = window.show();
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                        }
                    }
                });

            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            tray_builder.build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_overview_stats,
            commands::get_telegram_api_status,
            commands::save_telegram_api_credentials,
            commands::clear_telegram_api_credentials,
            commands::list_accounts,
            commands::add_telegram_account,
            commands::reconnect_account,
            commands::submit_phone_number,
            commands::refresh_qr_code,
            commands::submit_auth_code,
            commands::submit_auth_password,
            commands::disconnect_account,
            commands::logout_account,
            commands::remove_account,
            commands::list_drives,
            commands::create_drive,
            commands::mount_drive,
            commands::unmount_drive,
            commands::rename_drive,
            commands::update_drive_letter,
            commands::remove_drive,
            commands::open_drive_in_explorer,
            commands::list_directory,
            commands::create_folder,
            commands::rename_node,
            commands::delete_node,
            commands::upload_files,
            commands::download_file,
            commands::download_files,
            commands::sync_drive_from_remote,
            commands::list_transfers,
            commands::pause_transfer,
            commands::resume_transfer,
            commands::cancel_transfer,
            commands::clear_finished_transfers,
            commands::list_activity,
            commands::get_settings,
            commands::save_settings,
            commands::clear_cache,
            commands::record_upload_diag,
        ])
        .build(tauri::generate_context!())
        .expect("error while building ALLMOUNT Tauri application");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<Arc<AppState>>() {
                tauri::async_runtime::block_on(state.drives.unmount_all());
            }
        }
    });
}
