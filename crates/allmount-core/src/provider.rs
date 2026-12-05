use crate::error::Result;
use crate::models::{AccountId, ProviderKind};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio::sync::{mpsc, watch};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteFileRef {
    pub message_id: i64,
    pub file_id: String,
    pub unique_id: String,
    pub size_bytes: u64,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteEntry {
    pub file_ref: RemoteFileRef,
    pub logical_path: Option<String>,
    pub blake3_hash: Option<String>,
    pub is_folder_marker: bool,
    #[serde(default)]
    pub folder_container_id: Option<String>,
    #[serde(default)]
    pub is_empty_file: bool,
    #[serde(default)]
    pub is_chunked: bool,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredContainer {
    pub container_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredFolder {
    pub container_id: String,
    pub logical_path: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy)]
pub struct TransferProgress {
    pub transferred_bytes: u64,
    pub total_bytes: u64,
}

#[async_trait]
pub trait StorageProvider: Send + Sync {
    fn kind(&self) -> ProviderKind;

    async fn is_account_connected(&self, account_id: AccountId) -> bool;

    async fn ensure_drive_container(
        &self,
        account_id: AccountId,
        drive_name: &str,
        existing_container_id: Option<&str>,
    ) -> Result<String>;

    async fn ensure_folder_container(
        &self,
        _account_id: AccountId,
        _drive_container_id: &str,
        _drive_name: &str,
        _logical_path: &str,
        _folder_name: &str,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    async fn create_folder_marker(
        &self,
        _account_id: AccountId,
        _drive_container_id: &str,
        _logical_path: &str,
        _folder_container_id: Option<&str>,
    ) -> Result<Option<i64>> {
        Ok(None)
    }

    async fn discover_drive_containers(
        &self,
        _account_id: AccountId,
    ) -> Result<Vec<DiscoveredContainer>> {
        Ok(Vec::new())
    }

    async fn discover_folder_containers(
        &self,
        _account_id: AccountId,
        _drive_container_id: &str,
    ) -> Result<Vec<DiscoveredFolder>> {
        Ok(Vec::new())
    }

    async fn update_remote_metadata(
        &self,
        _account_id: AccountId,
        _container_id: &str,
        _message_id: i64,
        _caption_metadata: &str,
    ) -> Result<()> {
        Ok(())
    }

    async fn rename_folder_container(
        &self,
        _account_id: AccountId,
        _folder_container_id: &str,
        _new_title: &str,
    ) -> Result<()> {
        Ok(())
    }

    async fn update_folder_container_meta(
        &self,
        account_id: AccountId,
        folder_container_id: &str,
        _drive_container_id: &str,
        _logical_path: &str,
        _folder_name: &str,
        new_title: &str,
    ) -> Result<()> {
        self.rename_folder_container(account_id, folder_container_id, new_title)
            .await
    }

    async fn upload_text_entry(
        &self,
        _account_id: AccountId,
        _container_id: &str,
        _remote_file_name: &str,
        _size_bytes: u64,
        _body: &str,
    ) -> Result<Option<RemoteFileRef>> {
        Ok(None)
    }

    async fn upload_file(
        &self,
        account_id: AccountId,
        container_id: &str,
        local_path: &Path,
        remote_file_name: &str,
        caption_metadata: &str,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
    ) -> Result<RemoteFileRef>;

    async fn download_file(
        &self,
        account_id: AccountId,
        container_id: &str,
        remote_ref: &RemoteFileRef,
        destination_path: &Path,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
    ) -> Result<()>;

    async fn download_file_cancellable(
        &self,
        account_id: AccountId,
        container_id: &str,
        remote_ref: &RemoteFileRef,
        destination_path: &Path,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<()> {
        if *cancel_rx.borrow() {
            return Err(crate::AllmountError::Cancelled);
        }
        tokio::select! {
            res = self.download_file(account_id, container_id, remote_ref, destination_path, progress_tx) => res,
            _ = cancel_rx.changed() => Err(crate::AllmountError::Cancelled),
        }
    }

    async fn delete_remote_file(
        &self,
        account_id: AccountId,
        container_id: &str,
        message_id: i64,
    ) -> Result<()>;

    async fn delete_folder_container(
        &self,
        _account_id: AccountId,
        _folder_container_id: &str,
    ) -> Result<()> {
        Ok(())
    }

    async fn move_remote_file(
        &self,
        _account_id: AccountId,
        _from_container_id: &str,
        _to_container_id: &str,
        _message_id: i64,
    ) -> Result<Option<RemoteFileRef>> {
        Ok(None)
    }

    async fn upload_file_cancellable(
        &self,
        account_id: AccountId,
        container_id: &str,
        local_path: &Path,
        remote_file_name: &str,
        caption_metadata: &str,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<RemoteFileRef> {
        if *cancel_rx.borrow() {
            return Err(crate::AllmountError::Cancelled);
        }
        tokio::select! {
            res = self.upload_file(account_id, container_id, local_path, remote_file_name, caption_metadata, progress_tx) => res,
            _ = cancel_rx.changed() => Err(crate::AllmountError::Cancelled),
        }
    }

    async fn list_remote_entries(
        &self,
        account_id: AccountId,
        container_id: &str,
    ) -> Result<Vec<RemoteEntry>>;
}

/// Returns `true` for ALLMOUNT-internal marker, manifest, or staging filenames that must never
/// appear as user files in Explorer, the File Manager, or remote listings.
pub fn is_internal_metadata_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if lower == ".allmount-folder.json"
        || lower.ends_with(".allmount-manifest.json")
        || lower.ends_with(".allmount-manifest.bin")
        || (lower.starts_with("folder_marker_") && lower.ends_with(".json"))
        || (lower.starts_with("empty_marker_") && lower.ends_with(".bin"))
        || (lower.starts_with("winfsp_") && lower.ends_with(".tmp"))
        || lower.starts_with("idm_up_")
        || lower.starts_with("idm_dl_")
    {
        return true;
    }
    if let Some((_, suffix)) = lower.rsplit_once(".part") {
        if suffix.len() >= 4 && suffix.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    false
}

/// Returns `true` for transient temporary files created by editors or Windows Explorer before
/// rename/cleanup completes.
pub fn is_transient_temp_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.ends_with(".tmp") || lower.starts_with("~$") || lower.starts_with(".~")
}
