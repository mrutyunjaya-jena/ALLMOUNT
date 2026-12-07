//! Provider-agnostic virtual filesystem tree and operations for ALLMOUNT.

use allmount_cache_engine::CacheEngine;
use allmount_core::{
    is_internal_metadata_name, is_transient_temp_name, ActivityEntry, ActivityLevel, AllmountError,
    AllmountEvent, AppPaths, DriveId, DriveRecord, NodeId, NodeKind, RemoteFileRef, Result,
    StorageProvider, VfsNode,
};
use allmount_database::Database;
use allmount_security::{validate_entry_name, validate_relative_vfs_path};
use allmount_transfer_engine::{TransferEngine, IDM_CHUNK_THRESHOLD_BYTES};
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, Mutex, RwLock};
use uuid::Uuid;

pub struct VirtualFileSystem {
    paths: AppPaths,
    db: Database,
    cache: CacheEngine,
    transfers: TransferEngine,
    providers: RwLock<HashMap<allmount_core::ProviderKind, Arc<dyn StorageProvider>>>,
    file_locks: RwLock<HashMap<NodeId, Arc<Mutex<()>>>>,
    upload_stage_locks: RwLock<HashMap<(DriveId, Option<NodeId>, String), Arc<Mutex<()>>>>,
    upload_generations: RwLock<HashMap<NodeId, u64>>,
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
            upload_stage_locks: RwLock::new(HashMap::new()),
            upload_generations: RwLock::new(HashMap::new()),
            event_tx,
        }
    }

    async fn acquire_stage_lock(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
        name: &str,
    ) -> Arc<Mutex<()>> {
        let key = (drive_id, parent_id, name.to_ascii_lowercase());
        if let Some(lock) = self.upload_stage_locks.read().await.get(&key).cloned() {
            return lock;
        }
        let mut map = self.upload_stage_locks.write().await;
        Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
    }

    async fn bump_upload_generation(&self, node_id: NodeId) -> u64 {
        let mut map = self.upload_generations.write().await;
        let next = map.get(&node_id).copied().unwrap_or(0) + 1;
        map.insert(node_id, next);
        next
    }

    async fn is_current_upload_gen(&self, node_id: NodeId, gen: u64) -> bool {
        self.upload_generations
            .read()
            .await
            .get(&node_id)
            .copied()
            == Some(gen)
    }

    async fn finish_upload_gen(&self, node_id: NodeId, gen: u64) {
        let mut map = self.upload_generations.write().await;
        if map.get(&node_id).copied() == Some(gen) {
            map.remove(&node_id);
        }
    }

    pub async fn register_provider(&self, provider: Arc<dyn StorageProvider>) {
        self.providers
            .write()
            .await
            .insert(provider.kind(), provider);
    }

    pub async fn cancel_and_clear_drive(&self, drive_id: DriveId) {
        self.transfers.cancel_transfers_for_drive(drive_id).await;
        let _ = self.cache.clear_drive(drive_id).await;
    }

    pub fn is_file_cached(&self, drive_id: DriveId, node_id: NodeId) -> bool {
        self.cache.is_file_cached(drive_id, node_id)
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

    pub fn drive_used_bytes(&self, drive_id: DriveId) -> u64 {
        self.db.sum_drive_bytes(drive_id).unwrap_or(0)
    }

    /// Lists children of a logical directory, consulting the directory cache first.
    pub async fn list_directory(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
    ) -> Result<Vec<VfsNode>> {
        if let Some(cached) = self.cache.get_dir_listing(drive_id, parent_id).await {
            let visible: Vec<VfsNode> = cached
                .into_iter()
                .filter(|n| !is_internal_metadata_name(&n.name))
                .collect();
            return Ok(visible);
        }
        let nodes: Vec<VfsNode> = self
            .db
            .list_children(drive_id, parent_id)?
            .into_iter()
            .filter(|n| !is_internal_metadata_name(&n.name))
            .collect();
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
        let logical_path = self.build_logical_path(drive_id, parent_id, valid_name)?;
        let (folder_container_id, marker_message_id) = if let Ok(drive) = self.get_drive(drive_id) {
            if let Ok(provider) = self.get_provider(&drive).await {
                if provider.is_account_connected(drive.account_id).await {
                    let container_id = provider
                        .ensure_folder_container(
                            drive.account_id,
                            &drive.remote_container_id,
                            &drive.name,
                            &logical_path,
                            valid_name,
                        )
                        .await
                        .ok()
                        .flatten();
                    let msg_id = provider
                        .create_folder_marker(
                            drive.account_id,
                            &drive.remote_container_id,
                            &logical_path,
                            container_id.as_deref(),
                        )
                        .await
                        .ok()
                        .flatten();
                    (container_id, msg_id)
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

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
            remote_message_id: marker_message_id,
            remote_file_id: None,
            remote_unique_id: None,
            remote_container_id: folder_container_id,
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

    /// Creates a folder immediately in SQLite (<2ms so Windows Explorer never freezes),
    /// then provisions its private Telegram channel & marker in the background after allowing
    /// Explorer's immediate "New folder -> User Name" rename to settle.
    pub async fn create_folder_fast(
        self: &Arc<Self>,
        drive_id: DriveId,
        vfs_path: &str,
    ) -> Result<VfsNode> {
        let (parent_id, name) = self.resolve_parent_and_name(drive_id, vfs_path)?;
        let valid_name = validate_entry_name(&name)?;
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
        let node_id = NodeId::new();
        let node = VfsNode {
            id: node_id,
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
            remote_container_id: None,
            is_synced: false,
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

        let initial_name = valid_name.to_string();
        let vfs = Arc::clone(self);
        tokio::spawn(async move {
            // Smart settle window: if Explorer created "New folder", give the user up to 10s
            // to finish typing the real folder name, waking immediately on rename, child write, or delete.
            let is_placeholder = initial_name.eq_ignore_ascii_case("new folder")
                || initial_name.to_ascii_lowercase().starts_with("new folder (");
            if is_placeholder {
                for _ in 0..40 {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    match vfs.db.get_node(node_id) {
                        Ok(Some(n)) => {
                            let has_children = !vfs
                                .db
                                .list_children(drive_id, Some(node_id))
                                .unwrap_or_default()
                                .is_empty();
                            if n.name != initial_name || n.parent_id != parent_id || has_children {
                                break;
                            }
                        }
                        _ => return,
                    }
                }
            } else {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            let Ok(Some(mut latest)) = vfs.db.get_node(node_id) else {
                return;
            };
            let Ok(drive) = vfs.get_drive(drive_id) else {
                return;
            };
            let Ok(provider) = vfs.get_provider(&drive).await else {
                return;
            };
            if !provider.is_account_connected(drive.account_id).await {
                return;
            }
            let Ok(logical_path) = vfs.build_logical_path(drive_id, latest.parent_id, &latest.name)
            else {
                return;
            };
            let folder_cid = match provider
                .ensure_folder_container(
                    drive.account_id,
                    &drive.remote_container_id,
                    &drive.name,
                    &logical_path,
                    &latest.name,
                )
                .await
            {
                Ok(cid) => cid,
                Err(err) => {
                    vfs.log_activity(
                        drive_id,
                        "provider",
                        &format!("Could not create Telegram channel for '{}': {err}", latest.name),
                        ActivityLevel::Warning,
                    );
                    None
                }
            };
            let marker_msg_id = provider
                .create_folder_marker(
                    drive.account_id,
                    &drive.remote_container_id,
                    &logical_path,
                    folder_cid.as_deref(),
                )
                .await
                .ok()
                .flatten();

            if let Ok(Some(mut newest)) = vfs.db.get_node(node_id) {
                let renamed_while_creating =
                    newest.name != latest.name || newest.parent_id != latest.parent_id;
                newest.remote_container_id = folder_cid.clone();
                newest.remote_message_id = marker_msg_id;
                newest.is_synced = true;
                let _ = vfs.db.upsert_node(&newest);
                if renamed_while_creating {
                    vfs.sync_remote_node_metadata(&newest).await;
                    vfs.sync_descendant_metadata(&newest).await;
                }
                latest = newest;
            }
            vfs.cache.invalidate_dir(drive_id, latest.parent_id).await;
            let _ = vfs.event_tx.send(AllmountEvent::DriveTreeChanged {
                drive_id,
                parent_id: latest.parent_id,
            });
        });

        Ok(node)
    }

    pub async fn move_or_rename_by_path_fast(
        self: &Arc<Self>,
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

        let vfs = Arc::clone(self);
        let moved_id = node.id;
        tokio::spawn(async move {
            // If the folder or file is still completing initial remote provisioning, wait for
            // remote IDs before syncing the renamed title and path metadata.
            for _ in 0..50 {
                let Ok(Some(fresh)) = vfs.db.get_node(moved_id) else {
                    return;
                };
                if fresh.is_synced {
                    vfs.sync_remote_node_metadata(&fresh).await;
                    vfs.sync_descendant_metadata(&fresh).await;
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            if let Ok(Some(fresh)) = vfs.db.get_node(moved_id) {
                vfs.sync_remote_node_metadata(&fresh).await;
                vfs.sync_descendant_metadata(&fresh).await;
            }
        });

        Ok(node)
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
        self.sync_remote_node_metadata(&node).await;
        self.sync_descendant_metadata(&node).await;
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
        self.sync_remote_node_metadata(&node).await;
        self.sync_descendant_metadata(&node).await;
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

        let subtree_ids = self.db.collect_subtree_node_ids(node_id)?;
        self.transfers.cancel_transfers_for_nodes(&subtree_ids).await;

        let remote_refs = self.db.collect_subtree_remote_refs(node_id)?;
        let folder_containers = self.db.collect_subtree_folder_containers(node_id)?;
        if delete_remote && (!remote_refs.is_empty() || !folder_containers.is_empty()) {
            let drive = self.get_drive(drive_id)?;
            let provider = self.get_provider(&drive).await?;
            if provider.is_account_connected(drive.account_id).await {
                if node.kind == NodeKind::File && node.size_bytes > IDM_CHUNK_THRESHOLD_BYTES {
                    if let Some(msg_id) = node.remote_message_id {
                        let cid = node
                            .remote_container_id
                            .as_deref()
                            .unwrap_or(&drive.remote_container_id);
                        let mref = RemoteFileRef {
                            message_id: msg_id,
                            file_id: node.remote_file_id.clone().unwrap_or_default(),
                            unique_id: node.remote_unique_id.clone().unwrap_or_default(),
                            size_bytes: 0,
                            file_name: node.name.clone(),
                        };
                        for part_id in TransferEngine::fetch_manifest_chunk_message_ids(
                            Arc::clone(&provider),
                            drive.account_id,
                            cid,
                            &mref,
                            &self.paths.staging_dir,
                        )
                        .await
                        {
                            if let Err(err) = provider
                                .delete_remote_file(drive.account_id, cid, part_id)
                                .await
                            {
                                self.log_activity(
                                    drive_id,
                                    "provider",
                                    &format!("Could not delete remote chunk {part_id}: {err}"),
                                    ActivityLevel::Warning,
                                );
                            }
                        }
                    }
                }
                for (opt_container_id, msg_id) in remote_refs {
                    let container_id = opt_container_id
                        .as_deref()
                        .unwrap_or(&drive.remote_container_id);
                    if let Err(err) = provider
                        .delete_remote_file(drive.account_id, container_id, msg_id)
                        .await
                    {
                        self.log_activity(
                            drive_id,
                            "provider",
                            &format!("Could not delete Telegram message {msg_id}: {err}"),
                            ActivityLevel::Warning,
                        );
                    }
                }
                for folder_cid in folder_containers {
                    if folder_cid == drive.remote_container_id {
                        continue;
                    }
                    if let Err(err) = provider
                        .delete_folder_container(drive.account_id, &folder_cid)
                        .await
                    {
                        self.log_activity(
                            drive_id,
                            "provider",
                            &format!(
                                "Could not delete Telegram folder channel {folder_cid}: {err}"
                            ),
                            ActivityLevel::Warning,
                        );
                    }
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
        let has = self
            .db
            .list_children(drive_id, Some(folder_id))?
            .into_iter()
            .any(|n| !is_internal_metadata_name(&n.name));
        Ok(has)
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

        let target_container_id = self.resolve_target_container_id(&drive, parent_id)?;
        let node_id = existing.as_ref().map(|n| n.id).unwrap_or_else(NodeId::new);
        let now = Utc::now();

        // Telegram rejects 0-byte document uploads; persist empty files remotely via a 1-byte marker payload.
        let (remote_ref, blake3_hash, is_synced) = if meta.len() == 0 {
            let hash = TransferEngine::compute_blake3(local_source_path).await?;
            let marker_path = self
                .paths
                .staging_dir
                .join(format!("empty_marker_{node_id}.bin"));
            tokio::fs::create_dir_all(&self.paths.staging_dir).await?;
            tokio::fs::write(&marker_path, b" ").await?;
            let caption = format!(
                "allmount:v1:{}",
                serde_json::json!({
                    "path": logical_path,
                    "blake3": hash,
                    "size": 0,
                    "empty": true,
                    "folder": false
                })
            );
            let (tx, _rx) = mpsc::unbounded_channel();
            let uploaded = provider
                .upload_file(
                    drive.account_id,
                    &target_container_id,
                    &marker_path,
                    &file_name,
                    &caption,
                    tx,
                )
                .await;
            let _ = tokio::fs::remove_file(&marker_path).await;
            match uploaded {
                Ok(rref) => (Some(rref), Some(hash), true),
                Err(_) => (None, Some(hash), false),
            }
        } else {
            let (rref, hash) = self
                .transfers
                .execute_upload(
                    provider,
                    drive.account_id,
                    drive_id,
                    Some(node_id),
                    &target_container_id,
                    &self.paths.staging_dir,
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
            remote_container_id: if remote_ref.is_some() {
                Some(target_container_id)
            } else {
                None
            },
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

    /// Immediately registers and caches a WinFsp staged file (<5ms so Windows Explorer never stalls),
    /// then uploads it asynchronously to Telegram in the background.
    pub async fn stage_and_enqueue_upload(
        self: &Arc<Self>,
        drive_id: DriveId,
        vfs_path: &str,
        staged_path: &Path,
    ) -> Result<VfsNode> {
        let (parent_id, file_name) = self.resolve_parent_and_name(drive_id, vfs_path)?;
        self.stage_node_and_spawn_upload(drive_id, parent_id, &file_name, staged_path, true)
            .await
    }

    /// Stages a local user file into cache without blocking on Telegram network I/O and enqueues
    /// concurrent background upload (ideal for multi-file uploads from the File Manager).
    pub async fn enqueue_local_file_upload(
        self: &Arc<Self>,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
        local_source_path: &Path,
    ) -> Result<VfsNode> {
        let raw = local_source_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| AllmountError::InvalidPath("invalid source file name".into()))?;
        let valid_name = validate_entry_name(raw)?.to_string();
        self.stage_node_and_spawn_upload(drive_id, parent_id, &valid_name, local_source_path, false)
            .await
    }

    async fn stage_node_and_spawn_upload(
        self: &Arc<Self>,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
        file_name: &str,
        source_path: &Path,
        delete_source_after_cache: bool,
    ) -> Result<VfsNode> {
        let file_name = file_name.to_string();
        let stage_lock = self.acquire_stage_lock(drive_id, parent_id, &file_name).await;
        let _stage_guard = stage_lock.lock().await;

        let drive = self.get_drive(drive_id)?;
        let meta = tokio::fs::metadata(source_path).await?;
        let hash = TransferEngine::compute_blake3(source_path).await?;
        let existing = self.db.find_child_node(drive_id, parent_id, &file_name)?;
        if let Some(ref ex) = existing {
            if ex.kind == NodeKind::Folder {
                return Err(AllmountError::InvalidPath(format!(
                    "'{file_name}' is a folder"
                )));
            }
            let same_content =
                ex.blake3_hash.as_deref() == Some(hash.as_str()) && ex.size_bytes == meta.len();
            let already_synced = ex.is_synced && ex.remote_message_id.is_some();
            let already_uploading = self.upload_generations.read().await.contains_key(&ex.id);
            if same_content && (already_synced || already_uploading) {
                if delete_source_after_cache {
                    let _ = tokio::fs::remove_file(source_path).await;
                }
                return Ok(ex.clone());
            }
        }
        let node_id = existing.as_ref().map(|n| n.id).unwrap_or_else(NodeId::new);
        if existing.is_some() {
            self.transfers.cancel_transfers_for_nodes(&[node_id]).await;
        }
        let my_gen = self.bump_upload_generation(node_id).await;
        let previous_remote = existing.as_ref().and_then(|e| {
            e.remote_message_id
                .map(|msg_id| (e.remote_container_id.clone(), msg_id))
        });

        let target_container_id = self.resolve_target_container_id(&drive, parent_id)?;
        let cached_path = self
            .cache
            .store_cached_file_from(drive_id, node_id, source_path)
            .await?;
        if delete_source_after_cache {
            let _ = tokio::fs::remove_file(source_path).await;
        }

        let now = Utc::now();
        let node = VfsNode {
            id: node_id,
            drive_id,
            parent_id,
            name: file_name.clone(),
            kind: NodeKind::File,
            size_bytes: meta.len(),
            blake3_hash: Some(hash.clone()),
            mime_type: None,
            remote_message_id: existing.as_ref().and_then(|e| e.remote_message_id),
            remote_file_id: existing.as_ref().and_then(|e| e.remote_file_id.clone()),
            remote_unique_id: existing.as_ref().and_then(|e| e.remote_unique_id.clone()),
            remote_container_id: Some(target_container_id.clone()),
            is_synced: false,
            created_at: existing.map(|e| e.created_at).unwrap_or(now),
            modified_at: now,
        };
        self.db.upsert_node(&node)?;
        self.cache.invalidate_dir(drive_id, parent_id).await;
        self.touch_drive_activity(drive_id);
        let _ = self.event_tx.send(AllmountEvent::DriveTreeChanged {
            drive_id,
            parent_id,
        });

        let vfs = Arc::clone(self);
        let initial_file_name = file_name.clone();
        let file_size = meta.len();
        tokio::spawn(async move {
            if is_internal_metadata_name(&initial_file_name) {
                vfs.finish_upload_gen(node_id, my_gen).await;
                return;
            }
            if file_size == 0 {
                // Coalesce empty create+write sequences (e.g. Explorer/WinFsp creates 0-byte then writes).
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                if !vfs.is_current_upload_gen(node_id, my_gen).await {
                    return;
                }
            }
            if is_transient_temp_name(&initial_file_name) {
                tokio::time::sleep(std::time::Duration::from_millis(750)).await;
                if !vfs.is_current_upload_gen(node_id, my_gen).await {
                    return;
                }
            }
            let Ok(drive) = vfs.get_drive(drive_id) else {
                vfs.finish_upload_gen(node_id, my_gen).await;
                return;
            };
            let Ok(provider) = vfs.get_provider(&drive).await else {
                vfs.finish_upload_gen(node_id, my_gen).await;
                return;
            };
            let Ok(Some(cur_pre)) = vfs.db.get_node(node_id) else {
                vfs.finish_upload_gen(node_id, my_gen).await;
                return;
            };
            if is_internal_metadata_name(&cur_pre.name) {
                vfs.finish_upload_gen(node_id, my_gen).await;
                return;
            }
            // Wait if a brand-new parent folder is still creating its Telegram private channel.
            if let Some(pid) = cur_pre.parent_id {
                for _ in 0..60 {
                    if !vfs.is_current_upload_gen(node_id, my_gen).await {
                        return;
                    }
                    if let Ok(Some(parent)) = vfs.db.get_node(pid) {
                        if parent.is_synced {
                            break;
                        }
                    } else {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            }
            if !vfs.is_current_upload_gen(node_id, my_gen).await {
                return;
            }
            let Ok(Some(current)) = vfs.db.get_node(node_id) else {
                vfs.finish_upload_gen(node_id, my_gen).await;
                return;
            };
            if is_internal_metadata_name(&current.name) {
                vfs.finish_upload_gen(node_id, my_gen).await;
                return;
            }
            let mut resolved_container_id = vfs
                .resolve_target_container_id(&drive, current.parent_id)
                .unwrap_or_else(|_| target_container_id.clone());
            if let Some(pid) = current.parent_id {
                if resolved_container_id == drive.remote_container_id {
                    if let Ok(Some(mut parent_node)) = vfs.db.get_node(pid) {
                        if parent_node.kind == NodeKind::Folder
                            && parent_node.remote_container_id.is_none()
                        {
                            if let Ok(parent_logical) = vfs.build_logical_path(
                                drive_id,
                                parent_node.parent_id,
                                &parent_node.name,
                            ) {
                                if let Ok(Some(new_cid)) = provider
                                    .ensure_folder_container(
                                        drive.account_id,
                                        &drive.remote_container_id,
                                        &drive.name,
                                        &parent_logical,
                                        &parent_node.name,
                                    )
                                    .await
                                {
                                    parent_node.remote_container_id = Some(new_cid.clone());
                                    parent_node.is_synced = true;
                                    let _ = vfs.db.upsert_node(&parent_node);
                                    resolved_container_id = new_cid;
                                }
                            }
                        }
                    }
                }
            }
            let logical_path = vfs
                .build_logical_path(drive_id, current.parent_id, &current.name)
                .unwrap_or_else(|_| format!("/{}", current.name));

            let res = if current.size_bytes == 0 {
                let marker_path = vfs
                    .paths
                    .staging_dir
                    .join(format!("empty_marker_{node_id}.bin"));
                let _ = tokio::fs::create_dir_all(&vfs.paths.staging_dir).await;
                let _ = tokio::fs::write(&marker_path, b" ").await;
                let caption = format!(
                    "File: {} ({logical_path})\nallmount:v1:{}",
                    current.name,
                    serde_json::json!({
                        "path": logical_path,
                        "blake3": hash,
                        "size": 0,
                        "empty": true,
                        "folder": false
                    })
                );
                let (tx, _rx) = mpsc::unbounded_channel();
                let r = provider
                    .upload_file(
                        drive.account_id,
                        &resolved_container_id,
                        &marker_path,
                        &current.name,
                        &caption,
                        tx,
                    )
                    .await;
                let _ = tokio::fs::remove_file(&marker_path).await;
                if r.is_ok() {
                    vfs.transfers.record_completed_zero_byte_upload(
                        drive_id,
                        Some(node_id),
                        &current.name,
                        &logical_path,
                        &hash,
                    );
                }
                r.map(|rref| (rref, hash))
            } else {
                let upload_caption = if current.parent_id.is_some()
                    && resolved_container_id == drive.remote_container_id
                {
                    format!("Path: {logical_path}")
                } else {
                    String::new()
                };
                vfs.transfers
                    .execute_upload_with_options(
                        Arc::clone(&provider),
                        drive.account_id,
                        drive_id,
                        Some(node_id),
                        &resolved_container_id,
                        &vfs.paths.staging_dir,
                        &cached_path,
                        &current.name,
                        &logical_path,
                        &upload_caption,
                        Some(hash.clone()),
                        IDM_CHUNK_THRESHOLD_BYTES,
                    )
                    .await
            };

            match res {
                Ok((rref, final_hash)) => {
                    if !vfs.is_current_upload_gen(node_id, my_gen).await {
                        let _ = provider
                            .delete_remote_file(drive.account_id, &resolved_container_id, rref.message_id)
                            .await;
                        return;
                    }
                    if let Some((old_cid_opt, old_msg_id)) = previous_remote {
                        if old_msg_id != rref.message_id {
                            let old_cid = old_cid_opt.as_deref().unwrap_or(&drive.remote_container_id);
                            let _ = provider
                                .delete_remote_file(drive.account_id, old_cid, old_msg_id)
                                .await;
                        }
                    }
                    if let Ok(Some(mut latest)) = vfs.db.get_node(node_id) {
                        let renamed_during_upload =
                            latest.name != current.name || latest.parent_id != current.parent_id;
                        latest.remote_message_id = Some(rref.message_id);
                        latest.remote_file_id = Some(rref.file_id);
                        latest.remote_unique_id = Some(rref.unique_id);
                        latest.remote_container_id = Some(resolved_container_id);
                        latest.blake3_hash = Some(final_hash);
                        latest.is_synced = true;
                        let _ = vfs.db.upsert_node(&latest);
                        if renamed_during_upload {
                            vfs.sync_remote_node_metadata(&latest).await;
                        }
                        vfs.cache.invalidate_dir(drive_id, latest.parent_id).await;
                        let _ = vfs.event_tx.send(AllmountEvent::DriveTreeChanged {
                            drive_id,
                            parent_id: latest.parent_id,
                        });
                    }
                    vfs.finish_upload_gen(node_id, my_gen).await;
                }
                Err(AllmountError::Cancelled) => {
                    vfs.finish_upload_gen(node_id, my_gen).await;
                    if let Ok(Some(cur)) = vfs.db.get_node(node_id) {
                        if !cur.is_synced && cur.remote_message_id.is_none() {
                            let _ = vfs.db.delete_node(node_id);
                            let _ = vfs.cache.remove_cached_file(drive_id, node_id).await;
                            vfs.cache.invalidate_dir(drive_id, cur.parent_id).await;
                            let _ = vfs.event_tx.send(AllmountEvent::DriveTreeChanged {
                                drive_id,
                                parent_id: cur.parent_id,
                            });
                        }
                    }
                }
                Err(err) => {
                    vfs.finish_upload_gen(node_id, my_gen).await;
                    vfs.log_activity(
                        drive_id,
                        "transfer",
                        &format!("Background upload failed for '{}': {err}", current.name),
                        ActivityLevel::Error,
                    );
                }
            }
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
        let container_id = node
            .remote_container_id
            .as_deref()
            .unwrap_or(&drive.remote_container_id);
        self.transfers
            .execute_download(
                provider,
                drive.account_id,
                drive_id,
                Some(node_id),
                container_id,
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

    /// Concurrently downloads multiple selected files or folders into `destination_dir`,
    /// preserving folder hierarchy and tracking progress in the TransferEngine.
    pub async fn enqueue_download_nodes_to_dir(
        self: &Arc<Self>,
        drive_id: DriveId,
        node_ids: Vec<NodeId>,
        destination_dir: &Path,
    ) -> Result<usize> {
        let mut queue: Vec<(NodeId, PathBuf)> = Vec::new();
        let mut files_to_download: Vec<(NodeId, PathBuf, String)> = Vec::new();

        for nid in node_ids {
            if let Some(node) = self.db.get_node(nid)? {
                if node.drive_id != drive_id {
                    continue;
                }
                if node.kind == NodeKind::Folder {
                    queue.push((node.id, destination_dir.join(&node.name)));
                } else {
                    files_to_download.push((
                        node.id,
                        destination_dir.join(&node.name),
                        node.name,
                    ));
                }
            }
        }

        while let Some((folder_id, target_dir)) = queue.pop() {
            let children = self.db.list_children(drive_id, Some(folder_id))?;
            for child in children {
                if is_internal_metadata_name(&child.name) {
                    continue;
                }
                if child.kind == NodeKind::Folder {
                    queue.push((child.id, target_dir.join(&child.name)));
                } else {
                    files_to_download.push((child.id, target_dir.join(&child.name), child.name));
                }
            }
        }

        let count = files_to_download.len();
        for (file_node_id, dest_path, file_name) in files_to_download {
            let vfs = Arc::clone(self);
            tokio::spawn(async move {
                if let Err(err) = vfs.download_file_to(drive_id, file_node_id, &dest_path).await {
                    if !matches!(err, AllmountError::Cancelled) {
                        vfs.log_activity(
                            drive_id,
                            "transfer",
                            &format!("Download failed for '{}': {err}", file_name),
                            ActivityLevel::Error,
                        );
                    }
                }
            });
        }
        Ok(count)
    }

    /// Reconciles remote Telegram channel document messages (drive + folder channels) into local VFS index.
    pub async fn sync_from_remote(&self, drive_id: DriveId) -> Result<usize> {
        let drive = self.get_drive(drive_id)?;
        let provider = self.get_provider(&drive).await?;
        let root_entries = provider
            .list_remote_entries(drive.account_id, &drive.remote_container_id)
            .await?;

        let mut imported = 0usize;
        let mut extra_containers: Vec<String> = Vec::new();
        let mut container_paths: HashMap<String, String> = HashMap::new();
        let mut tagged_entries: Vec<(String, allmount_core::RemoteEntry)> = root_entries
            .into_iter()
            .map(|e| (drive.remote_container_id.clone(), e))
            .collect();

        // Pass 1a: discover dedicated folder channels directly from channel descriptions (clean feed).
        if let Ok(discovered_folders) = provider
            .discover_folder_containers(drive.account_id, &drive.remote_container_id)
            .await
        {
            for df in discovered_folders {
                let Ok(segments) = validate_relative_vfs_path(&df.logical_path) else {
                    continue;
                };
                if segments.is_empty() {
                    continue;
                }
                container_paths.insert(df.container_id.clone(), df.logical_path.clone());
                if !extra_containers.contains(&df.container_id) {
                    extra_containers.push(df.container_id.clone());
                }
                let mut parent_id = None;
                let last_idx = segments.len() - 1;
                for (idx, seg) in segments.iter().enumerate() {
                    let is_leaf = idx == last_idx;
                    if let Some(mut existing) = self.db.find_child_node(drive_id, parent_id, seg)? {
                        if is_leaf && existing.remote_container_id.is_none() {
                            existing.remote_container_id = Some(df.container_id.clone());
                            let _ = self.db.upsert_node(&existing);
                        }
                        parent_id = Some(existing.id);
                    } else {
                        let now = Utc::now();
                        let node = VfsNode {
                            id: NodeId::new(),
                            drive_id,
                            parent_id,
                            name: seg.clone(),
                            kind: NodeKind::Folder,
                            size_bytes: 0,
                            blake3_hash: None,
                            mime_type: None,
                            remote_message_id: None,
                            remote_file_id: None,
                            remote_unique_id: None,
                            remote_container_id: if is_leaf {
                                Some(df.container_id.clone())
                            } else {
                                None
                            },
                            is_synced: true,
                            created_at: now,
                            modified_at: now,
                        };
                        self.db.upsert_node(&node)?;
                        imported += 1;
                        parent_id = Some(node.id);
                    }
                }
            }
        }

        // Pass 1b: recreate folder hierarchy from any legacy/fallback folder markers.
        for (_src_container, entry) in &tagged_entries {
            if !entry.is_folder_marker {
                continue;
            }
            let Some(ref raw_path) = entry.logical_path else {
                continue;
            };
            let Ok(segments) = validate_relative_vfs_path(raw_path) else {
                continue;
            };
            if segments.is_empty() {
                continue;
            }
            let mut parent_id = None;
            let last_idx = segments.len() - 1;
            for (idx, seg) in segments.iter().enumerate() {
                let is_leaf = idx == last_idx;
                let existing = self.db.find_child_node(drive_id, parent_id, seg)?;
                if let Some(mut node) = existing {
                    if is_leaf {
                        let mut changed = false;
                        if node.remote_container_id.is_none() && entry.folder_container_id.is_some()
                        {
                            node.remote_container_id = entry.folder_container_id.clone();
                            changed = true;
                        }
                        if node.remote_message_id.is_none() {
                            node.remote_message_id = Some(entry.file_ref.message_id);
                            changed = true;
                        }
                        if changed {
                            let _ = self.db.upsert_node(&node);
                        }
                    }
                    parent_id = Some(node.id);
                } else {
                    let dt = DateTime::from_timestamp(entry.timestamp, 0).unwrap_or_else(Utc::now);
                    let node = VfsNode {
                        id: NodeId::new(),
                        drive_id,
                        parent_id,
                        name: seg.clone(),
                        kind: NodeKind::Folder,
                        size_bytes: 0,
                        blake3_hash: None,
                        mime_type: None,
                        remote_message_id: if is_leaf {
                            Some(entry.file_ref.message_id)
                        } else {
                            None
                        },
                        remote_file_id: None,
                        remote_unique_id: None,
                        remote_container_id: if is_leaf {
                            entry.folder_container_id.clone()
                        } else {
                            None
                        },
                        is_synced: true,
                        created_at: dt,
                        modified_at: dt,
                    };
                    self.db.upsert_node(&node)?;
                    imported += 1;
                    parent_id = Some(node.id);
                }
            }
            if let Some(ref fc) = entry.folder_container_id {
                if !fc.is_empty() {
                    container_paths
                        .entry(fc.clone())
                        .or_insert_with(|| raw_path.clone());
                    if !extra_containers.contains(fc) {
                        extra_containers.push(fc.clone());
                    }
                }
            }
        }

        // Collect any folder channel IDs already in DB as well.
        self.collect_folder_containers_recursive(drive_id, None, &mut extra_containers)?;
        for fc in extra_containers {
            if fc == drive.remote_container_id {
                continue;
            }
            if let Ok(folder_entries) = provider.list_remote_entries(drive.account_id, &fc).await {
                for e in folder_entries {
                    tagged_entries.push((fc.clone(), e));
                }
            }
        }

        // Pass 2: restore all files from drive channel and folder channels.
        for (source_container, entry) in tagged_entries {
            if entry.is_folder_marker || is_internal_metadata_name(&entry.file_ref.file_name) {
                continue;
            }
            let raw_path = match entry.logical_path {
                Some(ref lp) if lp.starts_with('/') => lp.clone(),
                Some(ref rel_name) => {
                    if let Some(folder_path) = container_paths.get(&source_container) {
                        format!("{folder_path}/{rel_name}")
                    } else {
                        format!("/{rel_name}")
                    }
                }
                None => {
                    if let Some(folder_path) = container_paths.get(&source_container) {
                        format!("{folder_path}/{}", entry.file_ref.file_name)
                    } else {
                        format!("/{}", entry.file_ref.file_name)
                    }
                }
            };
            let Ok(segments) = validate_relative_vfs_path(&raw_path) else {
                continue;
            };
            let Some((file_name, folder_segs)) = segments.split_last() else {
                continue;
            };
            if is_internal_metadata_name(file_name) {
                continue;
            }

            let mut parent_id = None;
            for folder in folder_segs {
                if let Some(existing) = self.db.find_child_node(drive_id, parent_id, folder)? {
                    parent_id = Some(existing.id);
                } else {
                    let now = Utc::now();
                    let created = VfsNode {
                        id: NodeId::new(),
                        drive_id,
                        parent_id,
                        name: folder.clone(),
                        kind: NodeKind::Folder,
                        size_bytes: 0,
                        blake3_hash: None,
                        mime_type: None,
                        remote_message_id: None,
                        remote_file_id: None,
                        remote_unique_id: None,
                        remote_container_id: None,
                        is_synced: true,
                        created_at: now,
                        modified_at: now,
                    };
                    self.db.upsert_node(&created)?;
                    imported += 1;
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
                    size_bytes: if entry.is_empty_file {
                        0
                    } else {
                        entry.file_ref.size_bytes
                    },
                    blake3_hash: entry.blake3_hash,
                    mime_type: None,
                    remote_message_id: Some(entry.file_ref.message_id),
                    remote_file_id: Some(entry.file_ref.file_id),
                    remote_unique_id: Some(entry.file_ref.unique_id),
                    remote_container_id: Some(source_container),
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

    fn resolve_target_container_id(
        &self,
        drive: &DriveRecord,
        parent_id: Option<NodeId>,
    ) -> Result<String> {
        let mut cursor = parent_id;
        while let Some(pid) = cursor {
            if let Some(node) = self.db.get_node(pid)? {
                if let Some(ref cid) = node.remote_container_id {
                    if !cid.trim().is_empty() {
                        return Ok(cid.clone());
                    }
                }
                cursor = node.parent_id;
            } else {
                break;
            }
        }
        Ok(drive.remote_container_id.clone())
    }

    fn collect_folder_containers_recursive(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
        out: &mut Vec<String>,
    ) -> Result<()> {
        for child in self.db.list_children(drive_id, parent_id)? {
            if child.kind == NodeKind::Folder {
                if let Some(ref cid) = child.remote_container_id {
                    if !cid.is_empty() && !out.contains(cid) {
                        out.push(cid.clone());
                    }
                }
                self.collect_folder_containers_recursive(drive_id, Some(child.id), out)?;
            }
        }
        Ok(())
    }

    async fn sync_remote_node_metadata(&self, node: &VfsNode) {
        let Ok(drive) = self.get_drive(node.drive_id) else {
            return;
        };
        let Ok(provider) = self.get_provider(&drive).await else {
            return;
        };
        if !provider.is_account_connected(drive.account_id).await {
            return;
        }
        let Ok(logical_path) = self.build_logical_path(node.drive_id, node.parent_id, &node.name)
        else {
            return;
        };

        if node.kind == NodeKind::Folder {
            if let Some(ref folder_cid) = node.remote_container_id {
                let new_title = format!("{} · {}", drive.name, node.name);
                if let Err(err) = provider
                    .update_folder_container_meta(
                        drive.account_id,
                        folder_cid,
                        &drive.remote_container_id,
                        &logical_path,
                        &node.name,
                        &new_title,
                    )
                    .await
                {
                    self.log_activity(
                        node.drive_id,
                        "provider",
                        &format!("Could not rename Telegram folder channel '{}': {err}", node.name),
                        ActivityLevel::Warning,
                    );
                }
            }
            if let Some(msg_id) = node.remote_message_id {
                let payload = serde_json::json!({
                    "path": logical_path,
                    "folder": true,
                    "channel": node.remote_container_id,
                });
                let caption = format!("Folder: {logical_path}\nallmount:v1:{payload}");
                let _ = provider
                    .update_remote_metadata(
                        drive.account_id,
                        &drive.remote_container_id,
                        msg_id,
                        &caption,
                    )
                    .await;
            }
        } else if let Some(msg_id) = node.remote_message_id {
            let cid = node
                .remote_container_id
                .as_deref()
                .unwrap_or(&drive.remote_container_id);
            let is_chunked = node.size_bytes > IDM_CHUNK_THRESHOLD_BYTES;
            let expected_cid = self
                .resolve_target_container_id(&drive, node.parent_id)
                .unwrap_or_else(|_| drive.remote_container_id.clone());
            if !is_chunked && cid != expected_cid {
                if let Ok(Some(moved_ref)) = provider
                    .move_remote_file(drive.account_id, cid, &expected_cid, msg_id)
                    .await
                {
                    if let Ok(Some(mut latest)) = self.db.get_node(node.id) {
                        latest.remote_container_id = Some(expected_cid.clone());
                        latest.remote_message_id = Some(moved_ref.message_id);
                        if !moved_ref.file_id.is_empty() {
                            latest.remote_file_id = Some(moved_ref.file_id);
                        }
                        if !moved_ref.unique_id.is_empty() {
                            latest.remote_unique_id = Some(moved_ref.unique_id);
                        }
                        let _ = self.db.upsert_node(&latest);
                    }
                    let moved_caption = if node.size_bytes == 0 {
                        format!(
                            "File: {} ({logical_path})\nallmount:v1:{}",
                            node.name,
                            serde_json::json!({
                                "path": logical_path,
                                "blake3": node.blake3_hash,
                                "size": 0,
                                "empty": true,
                                "folder": false
                            })
                        )
                    } else if node.parent_id.is_some() && expected_cid == drive.remote_container_id {
                        format!("Path: {logical_path}")
                    } else {
                        format!("Name: {}", node.name)
                    };
                    let _ = provider
                        .update_remote_metadata(
                            drive.account_id,
                            &expected_cid,
                            moved_ref.message_id,
                            &moved_caption,
                        )
                        .await;
                    return;
                }
            }
            let caption = if is_chunked {
                let payload = serde_json::json!({
                    "path": logical_path,
                    "blake3": node.blake3_hash,
                    "size": node.size_bytes,
                    "empty": node.size_bytes == 0,
                    "chunked": true,
                    "folder": false,
                });
                format!("Path: {logical_path}\nallmount:v1:{payload}")
            } else if cid != expected_cid {
                format!("Path: {logical_path}")
            } else {
                format!("Name: {}", node.name)
            };
            let _ = provider
                .update_remote_metadata(drive.account_id, cid, msg_id, &caption)
                .await;
        }
    }

    async fn sync_descendant_metadata(&self, parent: &VfsNode) {
        if parent.kind != NodeKind::Folder {
            return;
        }
        let mut queue = vec![parent.id];
        while let Some(folder_id) = queue.pop() {
            if let Ok(children) = self.db.list_children(parent.drive_id, Some(folder_id)) {
                for child in children {
                    self.sync_remote_node_metadata(&child).await;
                    if child.kind == NodeKind::Folder {
                        queue.push(child.id);
                    }
                }
            }
        }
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

    pub fn log_activity(&self, drive_id: DriveId, category: &str, message: &str, level: ActivityLevel) {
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
        next_chan_id: AtomicI64,
        objects: tokio::sync::Mutex<HashMap<(String, i64), (String, String, Vec<u8>)>>,
    }

    impl InMemoryMockProvider {
        fn new() -> Self {
            Self {
                next_msg_id: AtomicI64::new(100),
                next_chan_id: AtomicI64::new(-1002000),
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

        async fn ensure_folder_container(
            &self,
            _account_id: AccountId,
            _drive_container_id: &str,
            _drive_name: &str,
            _logical_path: &str,
            _folder_name: &str,
        ) -> Result<Option<String>> {
            let cid = self.next_chan_id.fetch_sub(1, Ordering::SeqCst);
            Ok(Some(cid.to_string()))
        }

        async fn create_folder_marker(
            &self,
            _account_id: AccountId,
            drive_container_id: &str,
            logical_path: &str,
            folder_container_id: Option<&str>,
        ) -> Result<Option<i64>> {
            let msg_id = self.next_msg_id.fetch_add(1, Ordering::SeqCst);
            let caption = format!(
                "allmount:v1:{}",
                serde_json::json!({
                    "path": logical_path,
                    "folder": true,
                    "channel": folder_container_id,
                })
            );
            self.objects.lock().await.insert(
                (drive_container_id.to_string(), msg_id),
                (".allmount-folder.json".to_string(), caption, b"{}".to_vec()),
            );
            Ok(Some(msg_id))
        }

        async fn update_remote_metadata(
            &self,
            _account_id: AccountId,
            container_id: &str,
            message_id: i64,
            caption_metadata: &str,
        ) -> Result<()> {
            let mut guard = self.objects.lock().await;
            if let Some((_, cap, _)) = guard.get_mut(&(container_id.to_string(), message_id)) {
                *cap = caption_metadata.to_string();
            }
            Ok(())
        }

        async fn upload_file(
            &self,
            _account_id: AccountId,
            container_id: &str,
            local_path: &Path,
            remote_file_name: &str,
            caption_metadata: &str,
            progress_tx: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<RemoteFileRef> {
            let bytes = tokio::fs::read(local_path).await?;
            let size = bytes.len() as u64;
            let msg_id = self.next_msg_id.fetch_add(1, Ordering::SeqCst);
            self.objects.lock().await.insert(
                (container_id.to_string(), msg_id),
                (
                    remote_file_name.to_string(),
                    caption_metadata.to_string(),
                    bytes,
                ),
            );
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
            container_id: &str,
            remote_ref: &RemoteFileRef,
            destination_path: &Path,
            progress_tx: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<()> {
            let guard = self.objects.lock().await;
            let (_, _, bytes) = guard
                .get(&(container_id.to_string(), remote_ref.message_id))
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
            container_id: &str,
            message_id: i64,
        ) -> Result<()> {
            self.objects
                .lock()
                .await
                .remove(&(container_id.to_string(), message_id));
            Ok(())
        }

        async fn list_remote_entries(
            &self,
            _account_id: AccountId,
            container_id: &str,
        ) -> Result<Vec<RemoteEntry>> {
            let guard = self.objects.lock().await;
            let mut out = Vec::new();
            for ((cid, msg_id), (fname, caption, bytes)) in guard.iter() {
                if cid != container_id {
                    continue;
                }
                let caption_trim = caption.trim();
                let clean_path = caption_trim
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("Path:"))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let clean_name = caption_trim
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("Name:"))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let json_part = caption
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("allmount:v1:"))
                    .or_else(|| caption.strip_prefix("allmount:v1:"))
                    .unwrap_or("{}");
                let v: serde_json::Value = serde_json::from_str(json_part).unwrap_or_default();
                let is_folder = v.get("folder").and_then(|b| b.as_bool()).unwrap_or(false);
                let is_empty = v.get("empty").and_then(|b| b.as_bool()).unwrap_or(false);
                out.push(RemoteEntry {
                    file_ref: RemoteFileRef {
                        message_id: *msg_id,
                        file_id: format!("fid_{msg_id}"),
                        unique_id: format!("uid_{msg_id}"),
                        size_bytes: if is_empty { 0 } else { bytes.len() as u64 },
                        file_name: fname.clone(),
                    },
                    logical_path: v
                        .get("path")
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string())
                        .or(clean_path)
                        .or(clean_name),
                    blake3_hash: v
                        .get("blake3")
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string()),
                    is_folder_marker: is_folder,
                    folder_container_id: v
                        .get("channel")
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string()),
                    is_empty_file: is_empty,
                    is_chunked: false,
                    timestamp: 1_700_000_000,
                });
            }
            Ok(out)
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
        assert!(folder.remote_container_id.is_some());
        let src = root.join("hello.txt");
        tokio::fs::write(&src, b"ALLMOUNT VFS E2E").await.unwrap();
        let file = vfs
            .upload_local_file(drive.id, Some(folder.id), &src, None)
            .await
            .unwrap();
        assert_eq!(file.name, "hello.txt");
        assert!(file.is_synced);
        assert_eq!(file.remote_container_id, folder.remote_container_id);

        // Evict local cache and verify on-demand download + BLAKE3 verification works.
        cache.clear_all().await.unwrap();
        let dl_dest = root.join("downloaded.txt");
        vfs.download_file_to(drive.id, file.id, &dl_dest)
            .await
            .unwrap();
        assert_eq!(tokio::fs::read(&dl_dest).await.unwrap(), b"ALLMOUNT VFS E2E");

        // Rename, clear local metadata (simulating logout/re-login), and restore via sync_from_remote.
        let renamed = vfs.rename_node(drive.id, file.id, "renamed.txt").await.unwrap();
        assert_eq!(renamed.name, "renamed.txt");
        db.delete_node(folder.id).unwrap();
        cache.clear_all().await.unwrap();
        assert!(vfs.list_directory(drive.id, None).await.unwrap().is_empty());

        let restored_count = vfs.sync_from_remote(drive.id).await.unwrap();
        assert!(restored_count >= 2);
        let root_children = vfs.list_directory(drive.id, None).await.unwrap();
        assert_eq!(root_children.len(), 1);
        assert_eq!(root_children[0].name, "Docs");
        let docs_children = vfs
            .list_directory(drive.id, Some(root_children[0].id))
            .await
            .unwrap();
        assert_eq!(docs_children.len(), 1);
        assert_eq!(docs_children[0].name, "renamed.txt");

        vfs.delete_node(drive.id, root_children[0].id, true)
            .await
            .unwrap();
        assert!(vfs.list_directory(drive.id, None).await.unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn same_file_upload_root_and_folder_both_sync_independently() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_dup_test_{nanos}"));
        let paths = AppPaths::new(&root);
        paths.ensure_dirs().unwrap();

        let db = Database::open(&paths.db_path).unwrap();
        let (event_tx, _) = broadcast::channel(64);
        let cache = CacheEngine::new(&paths.cache_dir, &paths.staging_dir, 64, 60).unwrap();
        let transfers = TransferEngine::new(db.clone(), event_tx.clone(), 4);
        let vfs = Arc::new(VirtualFileSystem::new(
            paths.clone(),
            db.clone(),
            cache,
            transfers.clone(),
            event_tx,
        ));
        let provider = Arc::new(InMemoryMockProvider::new());
        vfs.register_provider(provider).await;

        let acc = AccountRecord {
            id: AccountId::new(),
            provider: ProviderKind::Telegram,
            display_name: "DupTest".into(),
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
            name: "DUP DRIVE".into(),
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

        let folder = vfs.create_folder(drive.id, None, "Archive").await.unwrap();
        let src = root.join("identical.bin");
        tokio::fs::write(&src, vec![7u8; 4096]).await.unwrap();

        let root_node = vfs.enqueue_local_file_upload(drive.id, None, &src).await.unwrap();
        let folder_node = vfs
            .enqueue_local_file_upload(drive.id, Some(folder.id), &src)
            .await
            .unwrap();

        // Wait for both background uploads to settle.
        for _ in 0..30 {
            let r = db.get_node(root_node.id).unwrap().unwrap();
            let f = db.get_node(folder_node.id).unwrap().unwrap();
            if r.is_synced && f.is_synced {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        let r_final = db.get_node(root_node.id).unwrap().unwrap();
        let f_final = db.get_node(folder_node.id).unwrap().unwrap();
        assert!(r_final.is_synced);
        assert!(f_final.is_synced);
        assert_eq!(r_final.remote_container_id.as_deref(), Some("-100999"));
        assert_eq!(f_final.remote_container_id, folder.remote_container_id);
        assert_ne!(r_final.remote_container_id, f_final.remote_container_id);

        let trs = transfers.list_transfers(10).unwrap();
        assert_eq!(
            trs.iter()
                .filter(|t| t.status == allmount_core::TransferStatus::Completed)
                .count(),
            2
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn concurrent_duplicate_upload_same_dir_uploads_once() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_dedup_same_{nanos}"));
        let paths = AppPaths::new(&root);
        paths.ensure_dirs().unwrap();

        let db = Database::open(&paths.db_path).unwrap();
        let (event_tx, _) = broadcast::channel(64);
        let cache = CacheEngine::new(&paths.cache_dir, &paths.staging_dir, 64, 60).unwrap();
        let transfers = TransferEngine::new(db.clone(), event_tx.clone(), 4);
        let vfs = Arc::new(VirtualFileSystem::new(
            paths.clone(),
            db.clone(),
            cache,
            transfers.clone(),
            event_tx,
        ));
        let provider = Arc::new(InMemoryMockProvider::new());
        vfs.register_provider(Arc::clone(&provider) as Arc<dyn StorageProvider>)
            .await;

        let acc = AccountRecord {
            id: AccountId::new(),
            provider: ProviderKind::Telegram,
            display_name: "SameDirTest".into(),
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
            name: "SAME DIR DRIVE".into(),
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

        let src = root.join("single.bin");
        tokio::fs::write(&src, vec![3u8; 4096]).await.unwrap();

        let (n1, n2) = tokio::join!(
            vfs.enqueue_local_file_upload(drive.id, None, &src),
            vfs.enqueue_local_file_upload(drive.id, None, &src)
        );
        let n1 = n1.unwrap();
        let n2 = n2.unwrap();
        assert_eq!(n1.id, n2.id);

        for _ in 0..30 {
            if let Ok(Some(cur)) = db.get_node(n1.id) {
                if cur.is_synced {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        // Only 1 remote message and 1 completed transfer should exist.
        assert_eq!(provider.objects.lock().await.len(), 1);
        let trs = transfers.list_transfers(10).unwrap();
        assert_eq!(trs.len(), 1);
        assert_eq!(trs[0].status, allmount_core::TransferStatus::Completed);

        // Copying the same bytes under a different filename in the same folder MUST still upload as an extra copy.
        let extra_copy = root.join("single_copy.bin");
        tokio::fs::write(&extra_copy, vec![3u8; 4096]).await.unwrap();
        let copy_node = vfs
            .enqueue_local_file_upload(drive.id, None, &extra_copy)
            .await
            .unwrap();
        assert_ne!(copy_node.id, n1.id);

        for _ in 0..30 {
            if let Ok(Some(cur)) = db.get_node(copy_node.id) {
                if cur.is_synced {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        assert_eq!(provider.objects.lock().await.len(), 2);
        let trs_after = transfers.list_transfers(10).unwrap();
        assert_eq!(
            trs_after
                .iter()
                .filter(|t| t.status == allmount_core::TransferStatus::Completed)
                .count(),
            2
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
