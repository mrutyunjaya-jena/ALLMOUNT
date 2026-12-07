use allmount_account_manager::AccountManager;
use allmount_cache_engine::CacheEngine;
use allmount_core::{
    calculate_transfer_percentage, record_upload_diag, transfer_status_label, AccountStatus,
    AllmountError, AllmountEvent, AppPaths, Result, StorageProvider, TransferDirection,
    UploadDiagEntry,
};
use allmount_database::Database;
use allmount_drive_manager::DriveManager;
use allmount_telegram_provider::TelegramProvider;
use allmount_transfer_engine::TransferEngine;
use allmount_virtual_filesystem::VirtualFileSystem;
use chrono::Utc;
use directories::ProjectDirs;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast;
use tracing::warn;

pub struct AppState {
    pub db: Database,
    pub cache: CacheEngine,
    pub transfers: TransferEngine,
    pub telegram: Arc<TelegramProvider>,
    pub accounts: Arc<AccountManager>,
    pub vfs: Arc<VirtualFileSystem>,
    pub drives: Arc<DriveManager>,
}

impl AppState {
    pub async fn initialize(app_handle: AppHandle) -> Result<Arc<Self>> {
        let base_dir = resolve_app_data_dir();
        let paths = AppPaths::new(base_dir);
        paths.ensure_dirs()?;
        if let Ok(entries) = std::fs::read_dir(&paths.staging_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let _ = std::fs::remove_dir_all(&path);
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }

        #[cfg(windows)]
        if let Err(err) = allmount_platform_windows::ensure_winfsp_initialized() {
            warn!(%err, "WinFsp runtime not yet available; drive mounting will be unavailable until WinFsp is installed");
        }

        let db = Database::open(&paths.db_path)?;
        let settings = db.load_settings()?;

        let (event_tx, _) = broadcast::channel::<AllmountEvent>(2048);
        let cache = CacheEngine::new(
            &paths.cache_dir,
            &paths.staging_dir,
            settings.max_cache_size_mb,
            settings.cache_ttl_seconds,
        )?;
        let transfers = TransferEngine::new(
            db.clone(),
            event_tx.clone(),
            settings.max_concurrent_transfers,
        );
        transfers.set_diagnostics_dir(paths.logs_dir.clone());
        let telegram = Arc::new(TelegramProvider::new(paths.clone(), event_tx.clone()));
        telegram
            .set_auto_download_enabled(settings.auto_download)
            .await;
        let accounts = Arc::new(AccountManager::new(
            paths.clone(),
            db.clone(),
            Arc::clone(&telegram),
            event_tx.clone(),
        ));
        let vfs = Arc::new(VirtualFileSystem::new(
            paths.clone(),
            db.clone(),
            cache.clone(),
            transfers.clone(),
            event_tx.clone(),
        ));
        let provider_dyn: Arc<dyn StorageProvider> = telegram.clone();
        vfs.register_provider(Arc::clone(&provider_dyn)).await;

        let drives = Arc::new(DriveManager::new(
            db.clone(),
            Arc::clone(&vfs),
            event_tx.clone(),
        ));
        drives.register_provider(provider_dyn).await;

        let state = Arc::new(Self {
            db,
            cache,
            transfers,
            telegram,
            accounts,
            vfs,
            drives,
        });

        // Bridge domain events to SQLite snapshot persistence and Tauri frontend UI.
        let mut rx = event_tx.subscribe();
        let state_for_events = Arc::clone(&state);
        let logs_dir_for_events = paths.logs_dir.clone();
        tokio::spawn(async move {
            let mut tauri_emit_seq: u64 = 0;
            loop {
                let ev = match rx.recv().await {
                    Ok(ev) => ev,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!(skipped, "event bridge lagged behind burst; continuing");
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if let AllmountEvent::AccountUpdated(ref acc) = ev {
                    let sync_ok = match state_for_events.accounts.sync_account_snapshot(acc).await {
                        Ok(()) => true,
                        Err(err) => {
                            warn!(%err, "failed to persist account snapshot");
                            false
                        }
                    };
                    if sync_ok && matches!(acc.status, AccountStatus::Connected) {
                        let drives_mgr = Arc::clone(&state_for_events.drives);
                        let account_id = acc.id;
                        tokio::spawn(async move {
                            if let Err(err) = drives_mgr.restore_drives_for_account(account_id).await {
                                warn!(%account_id, %err, "failed to restore remote Telegram drives/files");
                            }
                            // TDLib may still be syncing server chat lists right after Ready; run a
                            // second pass shortly after so re-login always picks up all channels.
                            tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
                            if let Err(err) = drives_mgr.restore_drives_for_account(account_id).await {
                                warn!(%account_id, %err, "follow-up restore of Telegram drives/files failed");
                            }
                        });
                    }
                }
                let emit_res = app_handle.emit("allmount://event", &ev);
                if let AllmountEvent::TransferUpdated(ref rec) = ev {
                    if rec.direction == TransferDirection::Upload {
                        tauri_emit_seq += 1;
                        let detail = match &emit_res {
                            Ok(()) => Some("emit_ok".to_string()),
                            Err(e) => Some(format!("emit_err:{e}")),
                        };
                        record_upload_diag(
                            Some(&logs_dir_for_events),
                            &UploadDiagEntry {
                                transfer_id: rec.id.to_string(),
                                seq: tauri_emit_seq,
                                event_type: "tauri_emit_transfer_updated".to_string(),
                                transferred_bytes: rec.transferred_bytes,
                                total_bytes: rec.total_bytes,
                                percentage: calculate_transfer_percentage(
                                    rec.transferred_bytes,
                                    rec.total_bytes,
                                    rec.status,
                                ),
                                status: transfer_status_label(rec.status).to_string(),
                                timestamp: Utc::now().to_rfc3339(),
                                layer: Some("tauri_emit".to_string()),
                                detail,
                            },
                        );
                    }
                }
            }
        });

        // Clean up any leftover unauthenticated dummy/abandoned accounts and stale active transfers.
        let _ = state.accounts.cleanup_unauthenticated_accounts();
        let _ = state.transfers.mark_interrupted_on_startup();

        // Attempt to reconnect previously authenticated Telegram sessions in the background.
        let saved_accounts = state.db.list_accounts().unwrap_or_default();
        for acc in saved_accounts {
            if acc.telegram_user_id.is_none() {
                continue;
            }
            let mgr = Arc::clone(&state.accounts);
            let id = acc.id;
            tokio::spawn(async move {
                let _ = mgr.reconnect_account(id).await;
            });
        }

        Ok(state)
    }
}

fn resolve_app_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("ALLMOUNT_DATA_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    ProjectDirs::from("org", "allmount", "ALLMOUNT")
        .map(|d| d.data_local_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("ALLMOUNT"))
}

pub fn map_cmd_err(err: AllmountError) -> String {
    err.to_string()
}
