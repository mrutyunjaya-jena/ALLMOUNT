use crate::error::Result;
use crate::models::{AccountId, ProviderKind};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio::sync::mpsc;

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
    pub timestamp: i64,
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

    async fn delete_remote_file(
        &self,
        account_id: AccountId,
        container_id: &str,
        message_id: i64,
    ) -> Result<()>;

    async fn list_remote_entries(
        &self,
        account_id: AccountId,
        container_id: &str,
    ) -> Result<Vec<RemoteEntry>>;
}
