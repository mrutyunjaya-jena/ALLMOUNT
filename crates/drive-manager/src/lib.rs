//! Drive lifecycle, mount management, and platform adapter orchestration.

use allmount_core::{
    AccountId, ActivityEntry, ActivityLevel, AllmountError, AllmountEvent, DriveId, DriveRecord,
    DriveStatus, MountConfig, ProviderKind, Result, StorageProvider,
};
use allmount_database::Database;
#[cfg(windows)]
use allmount_platform_windows::MountedWindowsDrive;
use allmount_virtual_filesystem::VirtualFileSystem;
use chrono::Utc;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio::sync::{broadcast, Mutex, RwLock};
use uuid::Uuid;

pub struct DriveManager {
    db: Database,
    vfs: Arc<VirtualFileSystem>,
    providers: RwLock<HashMap<ProviderKind, Arc<dyn StorageProvider>>>,
    #[cfg(windows)]
    mounted_windows: Mutex<HashMap<DriveId, MountedWindowsDrive>>,
    event_tx: broadcast::Sender<AllmountEvent>,
}

impl DriveManager {
    pub fn new(
        db: Database,
        vfs: Arc<VirtualFileSystem>,
        event_tx: broadcast::Sender<AllmountEvent>,
    ) -> Self {
        Self {
            db,
            vfs,
            providers: RwLock::new(HashMap::new()),
            #[cfg(windows)]
            mounted_windows: Mutex::new(HashMap::new()),
            event_tx,
        }
    }

    pub async fn register_provider(&self, provider: Arc<dyn StorageProvider>) {
        self.providers
            .write()
            .await
            .insert(provider.kind(), provider);
    }

    pub async fn list_drives(&self) -> Result<Vec<DriveRecord>> {
        let mut drives = self.db.list_drives()?;
        #[cfg(windows)]
        {
            let mounted = self.mounted_windows.lock().await;
            for d in &mut drives {
                if mounted.contains_key(&d.id) {
                    d.status = DriveStatus::Mounted;
                } else if d.status == DriveStatus::Mounted {
                    d.status = DriveStatus::Disconnected;
                }
            }
        }
        Ok(drives)
    }

    pub async fn create_drive(
        &self,
        name: String,
        account_id: AccountId,
        windows_drive_letter: Option<char>,
        existing_container_id: Option<String>,
    ) -> Result<DriveRecord> {
        let clean_name = name.trim().to_string();
        if clean_name.is_empty() {
            return Err(AllmountError::InvalidInput(
                "drive name cannot be empty".into(),
            ));
        }

        let account = self
            .db
            .get_account(account_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("account {account_id}")))?;
        let provider = self
            .providers
            .read()
            .await
            .get(&account.provider)
            .cloned()
            .ok_or_else(|| AllmountError::Provider("storage provider not registered".into()))?;

        if !provider.is_account_connected(account_id).await {
            return Err(AllmountError::Auth(
                "selected Telegram account must be connected before creating a drive".into(),
            ));
        }

        let letter = normalize_drive_letter(windows_drive_letter)?;
        let requested_existing = existing_container_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // If the user didn't supply a channel ID (e.g., removed a drive and re-added it by name),
        // automatically reconnect to an unmapped Telegram channel with the matching drive name.
        let matched_existing = if requested_existing.is_some() {
            requested_existing
        } else {
            let existing_drives = self.db.list_drives().unwrap_or_default();
            provider
                .discover_drive_containers(account_id)
                .await
                .unwrap_or_default()
                .into_iter()
                .find(|c| {
                    c.name.eq_ignore_ascii_case(&clean_name)
                        && !existing_drives
                            .iter()
                            .any(|d| d.remote_container_id == c.container_id)
                })
                .map(|c| c.container_id)
        };

        let container_id = provider
            .ensure_drive_container(account_id, &clean_name, matched_existing.as_deref())
            .await?;

        let drive = DriveRecord {
            id: DriveId::new(),
            name: clean_name.clone(),
            provider: account.provider,
            account_id,
            remote_container_id: container_id,
            mount_config: MountConfig {
                windows_drive_letter: letter,
                linux_mount_point: None,
                macos_mount_name: Some(clean_name.clone()),
                android_display_name: Some(clean_name.clone()),
            },
            status: DriveStatus::Disconnected,
            status_message: None,
            created_at: Utc::now(),
            last_activity_at: Some(Utc::now()),
        };

        self.db.upsert_drive(&drive)?;
        let _ = self.event_tx.send(AllmountEvent::DriveUpdated(drive.clone()));
        self.log_activity(
            drive.id,
            "drive",
            &format!(
                "{} virtual drive '{}' mapped to Telegram channel {}",
                if matched_existing.is_some() {
                    "Reconnected"
                } else {
                    "Created"
                },
                drive.name,
                drive.remote_container_id
            ),
            ActivityLevel::Info,
        );

        // Always reconcile remote Telegram folders and files (restores prior contents when re-adding).
        if let Ok(restored) = self.vfs.sync_from_remote(drive.id).await {
            if restored > 0 {
                let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
                    drive_id: drive.id,
                    parent_id: None,
                });
            }
        }

        Ok(drive)
    }

    pub async fn rename_drive(&self, drive_id: DriveId, new_name: String) -> Result<DriveRecord> {
        let clean = new_name.trim().to_string();
        if clean.is_empty() {
            return Err(AllmountError::InvalidInput(
                "drive name cannot be empty".into(),
            ));
        }
        let mut drive = self
            .db
            .get_drive(drive_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("drive {drive_id}")))?;
        drive.name = clean.clone();
        drive.mount_config.macos_mount_name = Some(clean.clone());
        drive.mount_config.android_display_name = Some(clean);
        drive.last_activity_at = Some(Utc::now());
        self.db.upsert_drive(&drive)?;
        let _ = self.event_tx.send(AllmountEvent::DriveUpdated(drive.clone()));
        self.log_activity(
            drive.id,
            "drive",
            &format!("Renamed drive to '{}'", drive.name),
            ActivityLevel::Info,
        );
        Ok(drive)
    }

    pub async fn update_mount_letter(
        &self,
        drive_id: DriveId,
        windows_drive_letter: Option<char>,
    ) -> Result<DriveRecord> {
        let mut drive = self
            .db
            .get_drive(drive_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("drive {drive_id}")))?;
        #[cfg(windows)]
        if self.mounted_windows.lock().await.contains_key(&drive_id) {
            return Err(AllmountError::InvalidInput(
                "unmount the drive before changing its Windows drive letter".into(),
            ));
        }
        drive.mount_config.windows_drive_letter = normalize_drive_letter(windows_drive_letter)?;
        self.db.upsert_drive(&drive)?;
        let _ = self.event_tx.send(AllmountEvent::DriveUpdated(drive.clone()));
        Ok(drive)
    }

    pub async fn mount_drive(&self, drive_id: DriveId) -> Result<DriveRecord> {
        let mut drive = self
            .db
            .get_drive(drive_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("drive {drive_id}")))?;

        let provider = self
            .providers
            .read()
            .await
            .get(&drive.provider)
            .cloned()
            .ok_or_else(|| AllmountError::Provider("storage provider not registered".into()))?;
        if !provider.is_account_connected(drive.account_id).await {
            return Err(AllmountError::Auth(
                "associated Telegram account is not connected".into(),
            ));
        }

        #[cfg(windows)]
        {
            if self.mounted_windows.lock().await.contains_key(&drive_id) {
                drive.status = DriveStatus::Mounted;
                return Ok(drive);
            }
            let letter = drive
                .mount_config
                .windows_drive_letter
                .ok_or_else(|| {
                    AllmountError::InvalidInput(
                        "no Windows drive letter configured for this drive".into(),
                    )
                })?;

            // Prevent two ALLMOUNT drives from claiming the same letter.
            for (other_id, mounted) in self.mounted_windows.lock().await.iter() {
                if *other_id != drive_id && mounted.drive_letter() == letter {
                    return Err(AllmountError::AlreadyExists(format!(
                        "drive letter {letter}: is already mounted by another ALLMOUNT drive"
                    )));
                }
            }

            let rt = Handle::current();
            let vfs = Arc::clone(&self.vfs);
            let name = drive.name.clone();
            let mounted = tokio::task::spawn_blocking(move || {
                MountedWindowsDrive::mount(drive_id, name, letter, vfs, rt)
            })
            .await
            .map_err(|e| AllmountError::Platform(format!("mount task failed: {e}")))??;

            self.mounted_windows.lock().await.insert(drive_id, mounted);
            drive.status = DriveStatus::Mounted;
            drive.status_message = None;
            drive.last_activity_at = Some(Utc::now());
            self.db.upsert_drive(&drive)?;
            let _ = self.event_tx.send(AllmountEvent::DriveUpdated(drive.clone()));
            self.log_activity(
                drive_id,
                "mount",
                &format!("Mounted '{}' at {letter}:\\", drive.name),
                ActivityLevel::Info,
            );
            let vfs_sync = Arc::clone(&self.vfs);
            tokio::spawn(async move {
                let _ = vfs_sync.sync_from_remote(drive_id).await;
            });
            Ok(drive)
        }

        #[cfg(not(windows))]
        {
            let _ = &mut drive;
            Err(AllmountError::Platform(
                "Native filesystem mounting for this OS is scheduled in a later phase".into(),
            ))
        }
    }

    pub async fn unmount_drive(&self, drive_id: DriveId) -> Result<DriveRecord> {
        let mut drive = self
            .db
            .get_drive(drive_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("drive {drive_id}")))?;

        #[cfg(windows)]
        {
            if let Some(mounted) = self.mounted_windows.lock().await.remove(&drive_id) {
                let _ = tokio::task::spawn_blocking(move || {
                    mounted.unmount();
                })
                .await;
            }
        }

        drive.status = DriveStatus::Disconnected;
        drive.status_message = None;
        drive.last_activity_at = Some(Utc::now());
        self.db.upsert_drive(&drive)?;
        let _ = self.event_tx.send(AllmountEvent::DriveUpdated(drive.clone()));
        self.log_activity(
            drive_id,
            "mount",
            &format!("Unmounted '{}'", drive.name),
            ActivityLevel::Info,
        );
        Ok(drive)
    }

    pub async fn unmount_all(&self) {
        #[cfg(windows)]
        {
            let handles: Vec<MountedWindowsDrive> = self
                .mounted_windows
                .lock()
                .await
                .drain()
                .map(|(_, h)| h)
                .collect();
            for h in handles {
                let _ = tokio::task::spawn_blocking(move || h.unmount()).await;
            }
        }
    }

    /// Removes a drive configuration without deleting remote Telegram channel data.
    pub async fn remove_drive(&self, drive_id: DriveId) -> Result<()> {
        let _ = self.unmount_drive(drive_id).await;
        let drive = self
            .db
            .get_drive(drive_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("drive {drive_id}")))?;
        self.db.delete_drive(drive_id)?;
        let _ = self
            .event_tx
            .send(AllmountEvent::DriveRemoved { drive_id });
        self.log_activity(
            drive_id,
            "drive",
            &format!(
                "Removed drive configuration '{}' (remote Telegram channel {} preserved)",
                drive.name, drive.remote_container_id
            ),
            ActivityLevel::Info,
        );
        Ok(())
    }

    /// Unmounts all mounted drives belonging to an account while preserving their configurations.
    pub async fn unmount_only_account_drives(&self, account_id: AccountId) -> Result<()> {
        let drives = self.db.list_drives_for_account(account_id)?;
        for drive in drives {
            self.vfs.cancel_and_clear_drive(drive.id).await;
            let _ = self.unmount_drive(drive.id).await;
        }
        Ok(())
    }

    /// Unmounts and removes local drive configurations belonging to an account (preserving Telegram channels).
    pub async fn unmount_account_drives(&self, account_id: AccountId) -> Result<()> {
        let drives = self.db.list_drives_for_account(account_id)?;
        for drive in drives {
            let _ = self.unmount_drive(drive.id).await;
            self.vfs.cancel_and_clear_drive(drive.id).await;
            let _ = self.db.delete_drive(drive.id);
            let _ = self
                .event_tx
                .send(AllmountEvent::DriveRemoved { drive_id: drive.id });
        }
        Ok(())
    }

    /// Discovers existing ALLMOUNT private channels on Telegram after login/reconnect and restores drives & files.
    pub async fn restore_drives_for_account(&self, account_id: AccountId) -> Result<usize> {
        let Some(account) = self.db.get_account(account_id)? else {
            return Ok(0);
        };
        let provider = self
            .providers
            .read()
            .await
            .get(&account.provider)
            .cloned()
            .ok_or_else(|| AllmountError::Provider("storage provider not registered".into()))?;
        if !provider.is_account_connected(account_id).await {
            return Ok(0);
        }

        let discovered = provider
            .discover_drive_containers(account_id)
            .await
            .unwrap_or_default();
        let mut all_drives = self.db.list_drives()?;
        let mut used_letters: Vec<char> = all_drives
            .iter()
            .filter_map(|d| d.mount_config.windows_drive_letter)
            .collect();

        let mut restored_drives = 0usize;
        for item in discovered {
            let existing = all_drives
                .iter()
                .find(|d| d.remote_container_id == item.container_id)
                .cloned();
            if existing.is_none() {
                if self.db.get_account(account_id)?.is_none()
                    || !provider.is_account_connected(account_id).await
                {
                    return Ok(restored_drives);
                }
                let letter = pick_next_drive_letter(&used_letters);
                if let Some(ch) = letter {
                    used_letters.push(ch);
                }
                let drive = DriveRecord {
                    id: DriveId::new(),
                    name: item.name.clone(),
                    provider: account.provider,
                    account_id,
                    remote_container_id: item.container_id,
                    mount_config: MountConfig {
                        windows_drive_letter: letter,
                        linux_mount_point: None,
                        macos_mount_name: Some(item.name.clone()),
                        android_display_name: Some(item.name.clone()),
                    },
                    status: DriveStatus::Disconnected,
                    status_message: None,
                    created_at: Utc::now(),
                    last_activity_at: Some(Utc::now()),
                };
                self.db.upsert_drive(&drive)?;
                let _ = self.event_tx.send(AllmountEvent::DriveUpdated(drive.clone()));
                self.log_activity(
                    drive.id,
                    "drive",
                    &format!(
                        "Restored drive '{}' from Telegram channel {}",
                        drive.name, drive.remote_container_id
                    ),
                    ActivityLevel::Info,
                );
                all_drives.push(drive);
                restored_drives += 1;
            }
        }

        // Reconcile remote folders and files across all drives belonging to this account.
        for drive in all_drives.into_iter().filter(|d| d.account_id == account_id) {
            let _ = self.vfs.sync_from_remote(drive.id).await;
            let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
                drive_id: drive.id,
                parent_id: None,
            });
        }

        Ok(restored_drives)
    }

    fn log_activity(&self, drive_id: DriveId, category: &str, message: &str, level: ActivityLevel) {
        let entry = ActivityEntry {
            id: Uuid::new_v4(),
            drive_id: Some(drive_id),
            account_id: None,
            category: category.to_string(),
            message: message.to_string(),
            level,
            created_at: Utc::now(),
        };
        let _ = self.db.insert_activity(&entry);
        let _ = self.event_tx.send(AllmountEvent::ActivityLogged(entry));
    }
}

fn normalize_drive_letter(letter: Option<char>) -> Result<Option<char>> {
    let Some(c) = letter else {
        return Ok(None);
    };
    let upper = c.to_ascii_uppercase();
    if !upper.is_ascii_alphabetic() {
        return Err(AllmountError::InvalidInput(format!(
            "drive letter must be A-Z, got '{c}'"
        )));
    }
    Ok(Some(upper))
}

fn pick_next_drive_letter(used: &[char]) -> Option<char> {
    ('T'..='Z')
        .chain('D'..='S')
        .find(|c| !used.iter().any(|u| u.eq_ignore_ascii_case(c)))
}
