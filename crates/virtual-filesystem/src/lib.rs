//! Provider-agnostic virtual filesystem tree and operations for ALLMOUNT.

use allmount_cache_engine::CacheEngine;
use allmount_core::{
    ActivityEntry, ActivityLevel, AllmountError, AllmountEvent, AppPaths, DriveId, DriveRecord,
    NodeId, NodeKind, RemoteFileRef, Result, StorageProvider, VfsNode,
};
use allmount_database::Database;
use allmount_security::{validate_entry_name, validate_relative_vfs_path};
use allmount_transfer_engine::TransferEngine;
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{broadcast, Mutex, RwLock};
use uuid::Uuid;

pub struct VirtualFileSystem {
    paths: AppPaths,
    db: Database,
    cache: CacheEngine,
    transfers: TransferEngine,
    providers: RwLock<HashMap<allmount_core::ProviderKind, Arc<dyn StorageProvider>>>,
    file_locks: RwLock<HashMap<NodeId, Arc<Mutex<()>>>>,
    event_tx: broadcast::Sender<AllmountEvent>,
}

impl VirtualFileSystem {
    pub fn new(
        paths: AppPaths,
        db: Database,
        cache: CacheEngine,
        transfers: TransferEngine,
        event_tx: broadcast::Sender<AllmountEvent>,
    ) -> Self {
        Self {
            paths,
            db,
            cache,
            transfers,
            providers: RwLock::new(HashMap::new()),
            file_locks: RwLock::new(HashMap::new()),
            event_tx,
        }
    }

    pub async fn register_provider(&self, provider: Arc<dyn StorageProvider>) {
        self.providers
            .write()
            .await
            .insert(provider.kind(), provider);
    }

    async fn get_provider(&self, drive: &DriveRecord) -> Result<Arc<dyn StorageProvider>> {
        self.providers
            .read()
            .await
            .get(&drive.provider)
            .cloned()
            .ok_or_else(|| {
                AllmountError::Provider(format!("provider {} not registered", drive.provider))
            })
    }

    fn get_drive(&self, drive_id: DriveId) -> Result<DriveRecord> {
        self.db
            .get_drive(drive_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("drive {drive_id}")))
    }

    pub fn cache(&self) -> &CacheEngine {
        &self.cache
    }

    pub fn staging_dir(&self) -> &Path {
        &self.paths.staging_dir
    }

    /// Lists children of a logical directory, consulting the directory cache first.
    pub async fn list_directory(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
    ) -> Result<Vec<VfsNode>> {
        if let Some(cached) = self.cache.get_dir_listing(drive_id, parent_id).await {
            return Ok(cached);
        }
        let nodes = self.db.list_children(drive_id, parent_id)?;
        self.cache
            .put_dir_listing(drive_id, parent_id, nodes.clone())
            .await;
        Ok(nodes)
    }

    /// Resolves a normalized VFS path (e.g., `/Projects/2026/spec.pdf`) to its `VfsNode`.
    /// Returns `Ok(None)` for the root path `/` or `\`.
    pub fn resolve_path(&self, drive_id: DriveId, vfs_path: &str) -> Result<Option<VfsNode>> {
        let segments = validate_relative_vfs_path(vfs_path)?;
        if segments.is_empty() {
            return Ok(None);
        }
        let mut parent_id: Option<NodeId> = None;
        let mut current: Option<VfsNode> = None;
        for seg in segments {
            let child = self
                .db
                .find_child_node(drive_id, parent_id, &seg)?
                .ok_or_else(|| AllmountError::NotFound(format!("path '{vfs_path}' not found")))?;
            parent_id = Some(child.id);
            current = Some(child);
        }
        Ok(current)
    }

    /// Splits a VFS path into `(parent_node_id, final_entry_name)`, ensuring all parent folders exist.
    pub fn resolve_parent_and_name(
        &self,
        drive_id: DriveId,
        vfs_path: &str,
    ) -> Result<(Option<NodeId>, String)> {
        let segments = validate_relative_vfs_path(vfs_path)?;
        let (last, parents) = segments
            .split_last()
            .ok_or_else(|| AllmountError::InvalidPath("cannot operate on root path".into()))?;

        let mut parent_id: Option<NodeId> = None;
        for seg in parents {
            let folder = self
                .db
                .find_child_node(drive_id, parent_id, seg)?
                .ok_or_else(|| {
                    AllmountError::NotFound(format!("parent folder '{seg}' not found"))
                })?;
            if folder.kind != NodeKind::Folder {
                return Err(AllmountError::InvalidPath(format!(
                    "'{seg}' is a file, not a folder"
                )));
            }
            parent_id = Some(folder.id);
        }
        Ok((parent_id, last.clone()))
    }

    pub async fn create_folder(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
        name: &str,
    ) -> Result<VfsNode> {
        let valid_name = validate_entry_name(name)?;
        if let Some(pid) = parent_id {
            let parent = self
                .db
                .get_node(pid)?
                .ok_or_else(|| AllmountError::NotFound("parent folder not found".into()))?;
            if parent.kind != NodeKind::Folder {
                return Err(AllmountError::InvalidPath(
                    "parent node is not a folder".into(),
                ));
            }
        }
        if self
            .db
            .find_child_node(drive_id, parent_id, valid_name)?
            .is_some()
        {
            return Err(AllmountError::AlreadyExists(format!(
                "entry '{valid_name}' already exists"
            )));
        }
        let now = Utc::now();
        let node = VfsNode {
            id: NodeId::new(),
            drive_id,
            parent_id,
            name: valid_name.to_string(),
            kind: NodeKind::Folder,
            size_bytes: 0,
            blake3_hash: None,
            mime_type: None,
            remote_message_id: None,
            remote_file_id: None,
            remote_unique_id: None,
            is_synced: true,
            created_at: now,
            modified_at: now,
        };
        self.db.upsert_node(&node)?;
        self.cache.invalidate_dir(drive_id, parent_id).await;
        self.touch_drive_activity(drive_id);
        let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
            drive_id,
            parent_id,
        });
        Ok(node)
    }

    pub async fn create_folder_by_path(&self, drive_id: DriveId, vfs_path: &str) -> Result<VfsNode> {
        let (parent_id, name) = self.resolve_parent_and_name(drive_id, vfs_path)?;
        self.create_folder(drive_id, parent_id, &name).await
    }

    pub async fn rename_node(
        &self,
        drive_id: DriveId,
        node_id: NodeId,
        new_name: &str,
    ) -> Result<VfsNode> {
        let valid_name = validate_entry_name(new_name)?;
        let mut node = self
            .db
            .get_node(node_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("node {node_id}")))?;
        if node.drive_id != drive_id {
            return Err(AllmountError::InvalidInput("node belongs to another drive".into()));
        }
        if !node.name.eq_ignore_ascii_case(valid_name)
            && self
                .db
                .find_child_node(drive_id, node.parent_id, valid_name)?
                .is_some()
        {
            return Err(AllmountError::AlreadyExists(format!(
                "target '{valid_name}' already exists"
            )));
        }
        node.name = valid_name.to_string();
        node.modified_at = Utc::now();
        self.db.upsert_node(&node)?;
        self.cache.invalidate_dir(drive_id, node.parent_id).await;
        self.touch_drive_activity(drive_id);
        let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
            drive_id,
            parent_id: node.parent_id,
        });
        Ok(node)
    }

    pub async fn move_or_rename_by_path(
        &self,
        drive_id: DriveId,
        old_path: &str,
        new_path: &str,
        replace_if_exists: bool,
    ) -> Result<VfsNode> {
        let mut node = self
            .resolve_path(drive_id, old_path)?
            .ok_or_else(|| AllmountError::InvalidPath("cannot rename root".into()))?;
        let old_parent = node.parent_id;
        let (new_parent, new_name) = self.resolve_parent_and_name(drive_id, new_path)?;

        if let Some(existing) = self.db.find_child_node(drive_id, new_parent, &new_name)? {
            if existing.id != node.id {
                if replace_if_exists && existing.kind == NodeKind::File {
                    self.delete_node(drive_id, existing.id, true).await?;
                } else {
                    return Err(AllmountError::AlreadyExists(format!(
                        "destination '{new_path}' already exists"
                    )));
                }
            }
        }

        node.parent_id = new_parent;
        node.name = new_name;
        node.modified_at = Utc::now();
        self.db.upsert_node(&node)?;
        self.cache.invalidate_dir(drive_id, old_parent).await;
        self.cache.invalidate_dir(drive_id, new_parent).await;
        self.touch_drive_activity(drive_id);
        let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
            drive_id,
            parent_id: old_parent,
        });
        if new_parent != old_parent {
            let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
                drive_id,
                parent_id: new_parent,
            });
        }
        Ok(node)
    }

    pub async fn delete_node(
        &self,
        drive_id: DriveId,
        node_id: NodeId,
        delete_remote: bool,
    ) -> Result<()> {
        let node = self
            .db
            .get_node(node_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("node {node_id}")))?;
        if node.drive_id != drive_id {
            return Err(AllmountError::InvalidInput("node belongs to another drive".into()));
        }

        let remote_msg_ids = self.db.collect_subtree_remote_message_ids(node_id)?;
        if delete_remote && !remote_msg_ids.is_empty() {
            let drive = self.get_drive(drive_id)?;
            let provider = self.get_provider(&drive).await?;
            if provider.is_account_connected(drive.account_id).await {
                for msg_id in remote_msg_ids {
                    let _ = provider
                        .delete_remote_file(drive.account_id, &drive.remote_container_id, msg_id)
                        .await;
                }
            }
        }

        self.db.delete_node(node_id)?;
        let _ = self.cache.remove_cached_file(drive_id, node_id).await;
        self.cache.invalidate_drive(drive_id).await;
        self.touch_drive_activity(drive_id);
        let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
            drive_id,
            parent_id: node.parent_id,
        });
        self.log_activity(
            drive_id,
            "filesystem",
            &format!("Deleted '{}'", node.name),
            ActivityLevel::Info,
        );
        Ok(())
    }

    pub fn has_children(&self, drive_id: DriveId, folder_id: NodeId) -> Result<bool> {
        Ok(!self.db.list_children(drive_id, Some(folder_id))?.is_empty())
    }

    /// Uploads a local file to the drive's remote Telegram channel and registers/updates its `VfsNode`.
    pub async fn upload_local_file(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
        local_source_path: &Path,
        target_name: Option<&str>,
    ) -> Result<VfsNode> {
        let drive = self.get_drive(drive_id)?;
        let provider = self.get_provider(&drive).await?;
        let file_name = match target_name {
            Some(n) => validate_entry_name(n)?.to_string(),
            None => {
                let raw = local_source_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| AllmountError::InvalidPath("invalid source file name".into()))?;
                validate_entry_name(raw)?.to_string()
            }
        };

        let meta = tokio::fs::metadata(local_source_path).await?;
        let logical_path = self.build_logical_path(drive_id, parent_id, &file_name)?;
        let existing = self.db.find_child_node(drive_id, parent_id, &file_name)?;
        if let Some(ref ex) = existing {
            if ex.kind == NodeKind::Folder {
                return Err(AllmountError::InvalidPath(format!(
                    "'{file_name}' is a folder"
                )));
            }
        }

        let node_id = existing.as_ref().map(|n| n.id).unwrap_or_else(NodeId::new);
        let now = Utc::now();

        // Zero-byte files are stored cleanly in metadata/cache (Telegram rejects 0-byte document uploads).
        let (remote_ref, blake3_hash, is_synced) = if meta.len() == 0 {
            let hash = TransferEngine::compute_blake3(local_source_path).await?;
            (None, Some(hash), false)
        } else {
            let (rref, hash) = self
                .transfers
                .execute_upload(
                    provider,
                    drive.account_id,
                    drive_id,
                    Some(node_id),
                    &drive.remote_container_id,
                    local_source_path,
                    &file_name,
                    &logical_path,
                )
                .await?;
            (Some(rref), Some(hash), true)
        };

        let node = VfsNode {
            id: node_id,
            drive_id,
            parent_id,
            name: file_name,
            kind: NodeKind::File,
            size_bytes: meta.len(),
            blake3_hash,
            mime_type: None,
            remote_message_id: remote_ref.as_ref().map(|r| r.message_id),
            remote_file_id: remote_ref.as_ref().map(|r| r.file_id.clone()),
            remote_unique_id: remote_ref.as_ref().map(|r| r.unique_id.clone()),
            is_synced,
            created_at: existing.map(|e| e.created_at).unwrap_or(now),
            modified_at: now,
        };

        self.db.upsert_node(&node)?;
        let _ = self
            .cache
            .store_cached_file_from(drive_id, node.id, local_source_path)
            .await;
        self.cache.invalidate_dir(drive_id, parent_id).await;
        self.touch_drive_activity(drive_id);
        let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
            drive_id,
            parent_id,
        });
        Ok(node)
    }

    /// Commits a staged local file from a WinFsp write handle into the VFS & remote provider.
    pub async fn commit_staged_file(
        &self,
        drive_id: DriveId,
        vfs_path: &str,
        staged_path: &Path,
    ) -> Result<VfsNode> {
        let (parent_id, name) = self.resolve_parent_and_name(drive_id, vfs_path)?;
        self.upload_local_file(drive_id, parent_id, staged_path, Some(&name))
            .await
    }

    /// Ensures a file node is available in the local cache (downloading on demand from Telegram if needed).
    pub async fn open_file_cached(&self, drive_id: DriveId, node_id: NodeId) -> Result<PathBuf> {
        let lock = {
            let mut map = self.file_locks.write().await;
            Arc::clone(
                map.entry(node_id)
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        let _guard = lock.lock().await;

        let node = self
            .db
            .get_node(node_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("node {node_id}")))?;
        if node.kind != NodeKind::File {
            return Err(AllmountError::InvalidPath("cannot open folder as file".into()));
        }

        if let Some(cached) = self.cache.get_cached_file(drive_id, node_id).await {
            return Ok(cached);
        }

        if node.size_bytes == 0 {
            let tmp = self.paths.staging_dir.join(format!("empty_{node_id}.bin"));
            tokio::fs::write(&tmp, &[]).await?;
            let cached = self
                .cache
                .store_cached_file_from(drive_id, node_id, &tmp)
                .await?;
            let _ = tokio::fs::remove_file(&tmp).await;
            return Ok(cached);
        }

        let message_id = node.remote_message_id.ok_or_else(|| {
            AllmountError::NotFound("file has no remote Telegram message reference".into())
        })?;
        let drive = self.get_drive(drive_id)?;
        let provider = self.get_provider(&drive).await?;
        let remote_ref = RemoteFileRef {
            message_id,
            file_id: node.remote_file_id.clone().unwrap_or_default(),
            unique_id: node.remote_unique_id.clone().unwrap_or_default(),
            size_bytes: node.size_bytes,
            file_name: node.name.clone(),
        };

        let cache_dest = self.cache.cached_file_path(drive_id, node_id);
        self.transfers
            .execute_download(
                provider,
                drive.account_id,
                drive_id,
                Some(node_id),
                &drive.remote_container_id,
                &remote_ref,
                &self.paths.staging_dir,
                &cache_dest,
                node.blake3_hash.as_deref(),
            )
            .await
    }

    pub async fn download_file_to(
        &self,
        drive_id: DriveId,
        node_id: NodeId,
        destination_path: &Path,
    ) -> Result<()> {
        let cached = self.open_file_cached(drive_id, node_id).await?;
        if let Some(parent) = destination_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::copy(cached, destination_path).await?;
        self.touch_drive_activity(drive_id);
        Ok(())
    }

    /// Reconciles remote Telegram channel document messages into the local VFS index.
    pub async fn sync_from_remote(&self, drive_id: DriveId) -> Result<usize> {
        let drive = self.get_drive(drive_id)?;
        let provider = self.get_provider(&drive).await?;
        let remote_entries = provider
            .list_remote_entries(drive.account_id, &drive.remote_container_id)
            .await?;

        let mut imported = 0usize;
        for entry in remote_entries {
            if entry.is_folder_marker {
                continue;
            }
            let raw_path = entry
                .logical_path
                .unwrap_or_else(|| format!("/{}", entry.file_ref.file_name));
            let Ok(segments) = validate_relative_vfs_path(&raw_path) else {
                continue;
            };
            let Some((file_name, folder_segs)) = segments.split_last() else {
                continue;
            };

            let mut parent_id = None;
            for folder in folder_segs {
                if let Some(existing) = self.db.find_child_node(drive_id, parent_id, folder)? {
                    parent_id = Some(existing.id);
                } else {
                    let created = self.create_folder(drive_id, parent_id, folder).await?;
                    parent_id = Some(created.id);
                }
            }

            if self
                .db
                .find_child_node(drive_id, parent_id, file_name)?
                .is_none()
            {
                let dt = DateTime::from_timestamp(entry.timestamp, 0).unwrap_or_else(Utc::now);
                let node = VfsNode {
                    id: NodeId::new(),
                    drive_id,
                    parent_id,
                    name: file_name.clone(),
                    kind: NodeKind::File,
                    size_bytes: entry.file_ref.size_bytes,
                    blake3_hash: entry.blake3_hash,
                    mime_type: None,
                    remote_message_id: Some(entry.file_ref.message_id),
                    remote_file_id: Some(entry.file_ref.file_id),
                    remote_unique_id: Some(entry.file_ref.unique_id),
                    is_synced: true,
                    created_at: dt,
                    modified_at: dt,
                };
                self.db.upsert_node(&node)?;
                imported += 1;
            }
        }

        if imported > 0 {
            self.cache.invalidate_drive(drive_id).await;
            let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
                drive_id,
                parent_id: None,
            });
        }
        Ok(imported)
    }

    fn build_logical_path(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
        leaf_name: &str,
    ) -> Result<String> {
        let mut parts = vec![leaf_name.to_string()];
        let mut cursor = parent_id;
        while let Some(pid) = cursor {
            let node = self
                .db
                .get_node(pid)?
                .ok_or_else(|| AllmountError::NotFound("broken parent chain".into()))?;
            if node.drive_id != drive_id {
                return Err(AllmountError::InvalidInput("cross-drive parent".into()));
            }
            parts.push(node.name);
            cursor = node.parent_id;
        }
        parts.reverse();
        Ok(format!("/{}", parts.join("/")))
    }

    fn touch_drive_activity(&self, drive_id: DriveId) {
        if let Ok(Some(mut drive)) = self.db.get_drive(drive_id) {
            drive.last_activity_at = Some(Utc::now());
            let _ = self.db.upsert_drive(&drive);
            let _ = self.event_tx.send(AllmountEvent::DriveUpdated(drive));
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use allmount_core::{
        AccountId, AccountRecord, AccountStatus, DriveStatus, MountConfig, ProviderKind,
        RemoteEntry, TransferProgress,
    };
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::sync::mpsc;

    struct InMemoryMockProvider {
        next_msg_id: AtomicI64,
        objects: tokio::sync::Mutex<HashMap<i64, (String, Vec<u8>)>>,
    }

    impl InMemoryMockProvider {
        fn new() -> Self {
            Self {
                next_msg_id: AtomicI64::new(100),
                objects: tokio::sync::Mutex::new(HashMap::new()),
            }
        }
    }

    #[async_trait]
    impl StorageProvider for InMemoryMockProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Telegram
        }

        async fn is_account_connected(&self, _account_id: AccountId) -> bool {
            true
        }

        async fn ensure_drive_container(
            &self,
            _account_id: AccountId,
            _drive_name: &str,
            existing: Option<&str>,
        ) -> Result<String> {
            Ok(existing.unwrap_or("-100999").to_string())
        }

        async fn upload_file(
            &self,
            _account_id: AccountId,
            _container_id: &str,
            local_path: &Path,
            remote_file_name: &str,
            _caption_metadata: &str,
            progress_tx: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<RemoteFileRef> {
            let bytes = tokio::fs::read(local_path).await?;
            let size = bytes.len() as u64;
            let msg_id = self.next_msg_id.fetch_add(1, Ordering::SeqCst);
            self.objects
                .lock()
                .await
                .insert(msg_id, (remote_file_name.to_string(), bytes));
            let _ = progress_tx.send(TransferProgress {
                transferred_bytes: size,
                total_bytes: size,
            });
            Ok(RemoteFileRef {
                message_id: msg_id,
                file_id: format!("fid_{msg_id}"),
                unique_id: format!("uid_{msg_id}"),
                size_bytes: size,
                file_name: remote_file_name.to_string(),
            })
        }

        async fn download_file(
            &self,
            _account_id: AccountId,
            _container_id: &str,
            remote_ref: &RemoteFileRef,
            destination_path: &Path,
            progress_tx: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<()> {
            let guard = self.objects.lock().await;
            let (_, bytes) = guard
                .get(&remote_ref.message_id)
                .ok_or_else(|| AllmountError::NotFound("mock remote object".into()))?;
            if let Some(p) = destination_path.parent() {
                tokio::fs::create_dir_all(p).await?;
            }
            tokio::fs::write(destination_path, bytes).await?;
            let size = bytes.len() as u64;
            let _ = progress_tx.send(TransferProgress {
                transferred_bytes: size,
                total_bytes: size,
            });
            Ok(())
        }

        async fn delete_remote_file(
            &self,
            _account_id: AccountId,
            _container_id: &str,
            message_id: i64,
        ) -> Result<()> {
            self.objects.lock().await.remove(&message_id);
            Ok(())
        }

        async fn list_remote_entries(
            &self,
            _account_id: AccountId,
            _container_id: &str,
        ) -> Result<Vec<RemoteEntry>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn vfs_crud_upload_cache_evict_and_redownload() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_vfs_test_{nanos}"));
        let paths = AppPaths::new(&root);
        paths.ensure_dirs().unwrap();

        let db = Database::open(&paths.db_path).unwrap();
        let (event_tx, _) = broadcast::channel(64);
        let cache = CacheEngine::new(&paths.cache_dir, &paths.staging_dir, 64, 60).unwrap();
        let transfers = TransferEngine::new(db.clone(), event_tx.clone(), 2);
        let vfs = VirtualFileSystem::new(paths.clone(), db.clone(), cache.clone(), transfers, event_tx);
        let provider = Arc::new(InMemoryMockProvider::new());
        vfs.register_provider(provider).await;

        let acc = AccountRecord {
            id: AccountId::new(),
            provider: ProviderKind::Telegram,
            display_name: "Test".into(),
            username: None,
            phone_masked: None,
            telegram_user_id: Some(1),
            session_dir: paths.accounts_dir.join("acc1"),
            status: AccountStatus::Connected,
            created_at: Utc::now(),
            last_connected_at: None,
        };
        db.upsert_account(&acc).unwrap();
        let drive = DriveRecord {
            id: DriveId::new(),
            name: "TEST DRIVE".into(),
            provider: ProviderKind::Telegram,
            account_id: acc.id,
            remote_container_id: "-100999".into(),
            mount_config: MountConfig::default(),
            status: DriveStatus::Disconnected,
            status_message: None,
            created_at: Utc::now(),
            last_activity_at: None,
        };
        db.upsert_drive(&drive).unwrap();

        let folder = vfs.create_folder(drive.id, None, "Docs").await.unwrap();
        let src = root.join("hello.txt");
        tokio::fs::write(&src, b"ALLMOUNT VFS E2E").await.unwrap();
        let file = vfs
            .upload_local_file(drive.id, Some(folder.id), &src, None)
            .await
            .unwrap();
        assert_eq!(file.name, "hello.txt");
        assert!(file.is_synced);

        // Evict local cache and verify on-demand download + BLAKE3 verification works.
        cache.clear_all().await.unwrap();
        let dl_dest = root.join("downloaded.txt");
        vfs.download_file_to(drive.id, file.id, &dl_dest)
            .await
            .unwrap();
        assert_eq!(tokio::fs::read(&dl_dest).await.unwrap(), b"ALLMOUNT VFS E2E");

        // Rename and delete
        let renamed = vfs.rename_node(drive.id, file.id, "renamed.txt").await.unwrap();
        assert_eq!(renamed.name, "renamed.txt");
        vfs.delete_node(drive.id, folder.id, true).await.unwrap();
        assert!(vfs.list_directory(drive.id, None).await.unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }
}
