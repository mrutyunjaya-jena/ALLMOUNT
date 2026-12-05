use allmount_account_manager::AccountManager;
use allmount_cache_engine::CacheEngine;
use allmount_core::{AllmountError, AllmountEvent, AppPaths, Result, StorageProvider};
use allmount_database::Database;
use allmount_drive_manager::DriveManager;
use allmount_telegram_provider::TelegramProvider;
use allmount_transfer_engine::TransferEngine;
use allmount_virtual_filesystem::VirtualFileSystem;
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
    pub accounts: Arc<AccountManager>,
    pub vfs: Arc<VirtualFileSystem>,
    pub drives: Arc<DriveManager>,
}

impl AppState {
    pub async fn initialize(app_handle: AppHandle) -> Result<Arc<Self>> {
        let base_dir = resolve_app_data_dir();
        let paths = AppPaths::new(base_dir);
        paths.ensure_dirs()?;

        #[cfg(windows)]
        if let Err(err) = allmount_platform_windows::ensure_winfsp_initialized() {
            warn!(%err, "WinFsp runtime not yet available; drive mounting will be unavailable until WinFsp is installed");
        }

        let db = Database::open(&paths.db_path)?;
        let settings = db.load_settings()?;

        let (event_tx, _) = broadcast::channel::<AllmountEvent>(512);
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
        let telegram = Arc::new(TelegramProvider::new(paths.clone(), event_tx.clone()));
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
            accounts,
            vfs,
            drives,
        });

        // Bridge domain events to SQLite snapshot persistence and Tauri frontend UI.
        let mut rx = event_tx.subscribe();
        let state_for_events = Arc::clone(&state);
        tokio::spawn(async move {
            while let Ok(ev) = rx.recv().await {
                if let AllmountEvent::AccountUpdated(ref acc) = ev {
                    if let Err(err) = state_for_events.accounts.sync_account_snapshot(acc).await {
                        warn!(%err, "failed to persist account snapshot");
                    }
                }
                let _ = app_handle.emit("allmount://event", &ev);
            }
        });

        // Attempt to reconnect previously saved Telegram sessions in the background.
        let saved_accounts = state.db.list_accounts().unwrap_or_default();
        for acc in saved_accounts {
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
