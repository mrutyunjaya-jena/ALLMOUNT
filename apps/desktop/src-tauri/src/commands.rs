use crate::state::{map_cmd_err, AppState};
use allmount_core::{
    AccountAuthMethod, AccountId, AccountRecord, ActivityEntry, AppSettings, DriveId, DriveRecord,
    DriveStatus, NodeId, OverviewStats, TelegramApiCredentialStatus, TransferDirection,
    TransferId, TransferRecord, TransferStatus, VfsNode,
};
use allmount_security::SecretString;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;

type CmdResult<T> = std::result::Result<T, String>;

#[tauri::command]
pub async fn get_overview_stats(state: State<'_, Arc<AppState>>) -> CmdResult<OverviewStats> {
    let drives = state.drives.list_drives().await.map_err(map_cmd_err)?;
    let accounts = state.accounts.list_accounts().await.map_err(map_cmd_err)?;
    let transfers = state.transfers.list_transfers(200).map_err(map_cmd_err)?;

    let mounted_drives = drives
        .iter()
        .filter(|d| d.status == DriveStatus::Mounted)
        .count();
    let connected_accounts = accounts.iter().filter(|a| a.status.is_connected()).count();
    let active_uploads = transfers
        .iter()
        .filter(|t| {
            t.direction == TransferDirection::Upload
                && matches!(
                    t.status,
                    TransferStatus::Queued | TransferStatus::InProgress | TransferStatus::Verifying
                )
        })
        .count();
    let active_downloads = transfers
        .iter()
        .filter(|t| {
            t.direction == TransferDirection::Download
                && matches!(
                    t.status,
                    TransferStatus::Queued | TransferStatus::InProgress | TransferStatus::Verifying
                )
        })
        .count();

    Ok(OverviewStats {
        total_drives: drives.len(),
        mounted_drives,
        connected_accounts,
        total_accounts: accounts.len(),
        active_uploads,
        active_downloads,
        cache_bytes_used: state.cache.bytes_used(),
    })
}

#[tauri::command]
pub async fn get_telegram_api_status(
    state: State<'_, Arc<AppState>>,
) -> CmdResult<TelegramApiCredentialStatus> {
    Ok(state.accounts.api_credential_status())
}

#[tauri::command]
pub async fn save_telegram_api_credentials(
    state: State<'_, Arc<AppState>>,
    api_id: i32,
    api_hash: String,
) -> CmdResult<TelegramApiCredentialStatus> {
    state
        .accounts
        .configure_telegram_api(api_id, SecretString::new(api_hash))
        .map_err(map_cmd_err)?;
    Ok(state.accounts.api_credential_status())
}

#[tauri::command]
pub async fn clear_telegram_api_credentials(
    state: State<'_, Arc<AppState>>,
) -> CmdResult<TelegramApiCredentialStatus> {
    state
        .accounts
        .clear_telegram_api()
        .map_err(map_cmd_err)?;
    Ok(state.accounts.api_credential_status())
}

#[tauri::command]
pub async fn list_accounts(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<AccountRecord>> {
    state.accounts.list_accounts().await.map_err(map_cmd_err)
}

#[tauri::command]
pub async fn add_telegram_account(
    state: State<'_, Arc<AppState>>,
    display_name: Option<String>,
    method: AccountAuthMethod,
    phone_number: Option<String>,
) -> CmdResult<AccountRecord> {
    state
        .accounts
        .add_telegram_account(display_name, method, phone_number)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn reconnect_account(
    state: State<'_, Arc<AppState>>,
    account_id: AccountId,
) -> CmdResult<AccountRecord> {
    state
        .accounts
        .reconnect_account(account_id)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn submit_phone_number(
    state: State<'_, Arc<AppState>>,
    account_id: AccountId,
    phone_number: String,
) -> CmdResult<()> {
    state
        .accounts
        .submit_phone_number(account_id, phone_number)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn refresh_qr_code(
    state: State<'_, Arc<AppState>>,
    account_id: AccountId,
) -> CmdResult<()> {
    state
        .accounts
        .refresh_qr_code(account_id)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn submit_auth_code(
    state: State<'_, Arc<AppState>>,
    account_id: AccountId,
    code: String,
) -> CmdResult<()> {
    state
        .accounts
        .submit_auth_code(account_id, SecretString::new(code))
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn submit_auth_password(
    state: State<'_, Arc<AppState>>,
    account_id: AccountId,
    password: String,
) -> CmdResult<()> {
    state
        .accounts
        .submit_auth_password(account_id, SecretString::new(password))
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn disconnect_account(
    state: State<'_, Arc<AppState>>,
    account_id: AccountId,
) -> CmdResult<()> {
    state
        .accounts
        .disconnect_account(account_id)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn remove_account(
    state: State<'_, Arc<AppState>>,
    account_id: AccountId,
    delete_local_session: bool,
) -> CmdResult<()> {
    state
        .accounts
        .remove_account(account_id, delete_local_session)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn list_drives(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<DriveRecord>> {
    state.drives.list_drives().await.map_err(map_cmd_err)
}

#[tauri::command]
pub async fn create_drive(
    state: State<'_, Arc<AppState>>,
    name: String,
    account_id: AccountId,
    windows_drive_letter: Option<String>,
    existing_container_id: Option<String>,
) -> CmdResult<DriveRecord> {
    let letter = windows_drive_letter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.chars().next());
    state
        .drives
        .create_drive(name, account_id, letter, existing_container_id)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn mount_drive(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
) -> CmdResult<DriveRecord> {
    state.drives.mount_drive(drive_id).await.map_err(map_cmd_err)
}

#[tauri::command]
pub async fn unmount_drive(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
) -> CmdResult<DriveRecord> {
    state
        .drives
        .unmount_drive(drive_id)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn rename_drive(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
    new_name: String,
) -> CmdResult<DriveRecord> {
    state
        .drives
        .rename_drive(drive_id, new_name)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn update_drive_letter(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
    drive_letter: Option<String>,
) -> CmdResult<DriveRecord> {
    let letter = drive_letter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.chars().next());
    state
        .drives
        .update_mount_letter(drive_id, letter)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn remove_drive(state: State<'_, Arc<AppState>>, drive_id: DriveId) -> CmdResult<()> {
    state
        .drives
        .remove_drive(drive_id)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn open_drive_in_explorer(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
) -> CmdResult<()> {
    let drives = state.drives.list_drives().await.map_err(map_cmd_err)?;
    let drive = drives
        .into_iter()
        .find(|d| d.id == drive_id)
        .ok_or_else(|| "Drive not found".to_string())?;
    if drive.status != DriveStatus::Mounted {
        return Err("Mount the drive before opening it in File Explorer".into());
    }
    let letter = drive
        .mount_config
        .windows_drive_letter
        .ok_or_else(|| "Drive has no Windows drive letter".to_string())?;

    #[cfg(windows)]
    {
        let target = format!("{letter}:\\");
        std::process::Command::new("explorer.exe")
            .arg(target)
            .spawn()
            .map_err(|e| format!("Failed to launch Windows File Explorer: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = letter;
        Err("Explorer launch is only supported on Windows".into())
    }
}

#[tauri::command]
pub async fn list_directory(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
    parent_id: Option<NodeId>,
) -> CmdResult<Vec<VfsNode>> {
    state
        .vfs
        .list_directory(drive_id, parent_id)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn create_folder(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
    parent_id: Option<NodeId>,
    name: String,
) -> CmdResult<VfsNode> {
    state
        .vfs
        .create_folder(drive_id, parent_id, &name)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn rename_node(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
    node_id: NodeId,
    new_name: String,
) -> CmdResult<VfsNode> {
    state
        .vfs
        .rename_node(drive_id, node_id, &new_name)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn delete_node(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
    node_id: NodeId,
    delete_remote: bool,
) -> CmdResult<()> {
    state
        .vfs
        .delete_node(drive_id, node_id, delete_remote)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn upload_files(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
    parent_id: Option<NodeId>,
    paths: Vec<String>,
) -> CmdResult<Vec<VfsNode>> {
    let mut created = Vec::new();
    for raw in paths {
        let p = PathBuf::from(&raw);
        let node = state
            .vfs
            .upload_local_file(drive_id, parent_id, &p, None)
            .await
            .map_err(map_cmd_err)?;
        created.push(node);
    }
    Ok(created)
}

#[tauri::command]
pub async fn download_file(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
    node_id: NodeId,
    destination_path: String,
) -> CmdResult<()> {
    state
        .vfs
        .download_file_to(drive_id, node_id, &PathBuf::from(destination_path))
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn sync_drive_from_remote(
    state: State<'_, Arc<AppState>>,
    drive_id: DriveId,
) -> CmdResult<usize> {
    state
        .vfs
        .sync_from_remote(drive_id)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn list_transfers(
    state: State<'_, Arc<AppState>>,
    limit: Option<usize>,
) -> CmdResult<Vec<TransferRecord>> {
    state
        .transfers
        .list_transfers(limit.unwrap_or(200))
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn cancel_transfer(
    state: State<'_, Arc<AppState>>,
    transfer_id: TransferId,
) -> CmdResult<()> {
    state
        .transfers
        .cancel_transfer(transfer_id)
        .await
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn list_activity(
    state: State<'_, Arc<AppState>>,
    limit: Option<usize>,
) -> CmdResult<Vec<ActivityEntry>> {
    state
        .db
        .list_activity(limit.unwrap_or(200))
        .map_err(map_cmd_err)
}

#[tauri::command]
pub async fn get_settings(state: State<'_, Arc<AppState>>) -> CmdResult<AppSettings> {
    state.db.load_settings().map_err(map_cmd_err)
}

#[tauri::command]
pub async fn save_settings(
    state: State<'_, Arc<AppState>>,
    settings: AppSettings,
) -> CmdResult<AppSettings> {
    state.db.save_settings(&settings).map_err(map_cmd_err)?;
    state
        .cache
        .update_limits(settings.max_cache_size_mb, settings.cache_ttl_seconds)
        .await;
    state
        .transfers
        .set_max_concurrent(settings.max_concurrent_transfers)
        .await;
    Ok(settings)
}

#[tauri::command]
pub async fn clear_cache(state: State<'_, Arc<AppState>>) -> CmdResult<u64> {
    state.cache.clear_all().await.map_err(map_cmd_err)?;
    Ok(state.cache.bytes_used())
}
