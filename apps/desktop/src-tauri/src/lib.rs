mod commands;
mod state;

use state::AppState;
use std::sync::Arc;
use tauri::{Manager, RunEvent};
use tracing_subscriber::EnvFilter;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .try_init();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let app_state = tauri::async_runtime::block_on(AppState::initialize(handle))
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            app.manage(app_state);
            Ok(())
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
            commands::sync_drive_from_remote,
            commands::list_transfers,
            commands::cancel_transfer,
            commands::list_activity,
            commands::get_settings,
            commands::save_settings,
            commands::clear_cache,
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
