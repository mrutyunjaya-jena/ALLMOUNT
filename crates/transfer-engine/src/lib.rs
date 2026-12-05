//! Streaming/chunked file transfer engine with BLAKE3 integrity verification.

use allmount_core::{
    ActivityEntry, ActivityLevel, AllmountError, AllmountEvent, DriveId, NodeId, RemoteFileRef,
    Result, StorageProvider, TransferDirection, TransferId, TransferProgress, TransferRecord,
    TransferStatus,
};
use allmount_database::Database;
use chrono::Utc;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::AsyncReadExt;
use tokio::sync::{broadcast, mpsc, Mutex, RwLock, Semaphore};
use uuid::Uuid;

#[derive(Clone)]
pub struct TransferEngine {
    db: Database,
    event_tx: broadcast::Sender<AllmountEvent>,
    semaphore: Arc<Semaphore>,
    max_concurrent: Arc<RwLock<usize>>,
    active_cancels: Arc<RwLock<HashMap<TransferId, tokio::sync::watch::Sender<bool>>>>,
}

impl TransferEngine {
    pub fn new(
        db: Database,
        event_tx: broadcast::Sender<AllmountEvent>,
        max_concurrent: usize,
    ) -> Self {
        let concurrency = max_concurrent.max(1);
        Self {
            db,
            event_tx,
            semaphore: Arc::new(Semaphore::new(concurrency)),
            max_concurrent: Arc::new(RwLock::new(concurrency)),
            active_cancels: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn set_max_concurrent(&self, max_concurrent: usize) {
        let clamped = max_concurrent.max(1);
        *self.max_concurrent.write().await = clamped;
    }

    pub fn list_transfers(&self, limit: usize) -> Result<Vec<TransferRecord>> {
        self.db.list_transfers(limit)
    }

    pub async fn cancel_transfer(&self, transfer_id: TransferId) -> Result<()> {
        if let Some(tx) = self.active_cancels.read().await.get(&transfer_id) {
            let _ = tx.send(true);
        }
        Ok(())
    }

    /// Computes BLAKE3 hash of a file using 1 MiB streaming reads (never loads entire file into RAM).
    pub async fn compute_blake3(path: &Path) -> Result<String> {
        let mut file = tokio::fs::File::open(path).await?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hasher.finalize().to_hex().to_string())
    }

    /// Executes an upload through the transfer queue with streaming BLAKE3 computation and live progress.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_upload(
        &self,
        provider: Arc<dyn StorageProvider>,
        account_id: allmount_core::AccountId,
        drive_id: DriveId,
        node_id: Option<NodeId>,
        container_id: &str,
        local_path: &Path,
        remote_file_name: &str,
        logical_path: &str,
    ) -> Result<(RemoteFileRef, String)> {
        let meta = tokio::fs::metadata(local_path).await?;
        let total_bytes = meta.len();
        let blake3_hash = Self::compute_blake3(local_path).await?;

        let transfer_id = TransferId::new();
        let now = Utc::now();
        let mut record = TransferRecord {
            id: transfer_id,
            drive_id,
            node_id,
            file_name: remote_file_name.to_string(),
            direction: TransferDirection::Upload,
            total_bytes,
            transferred_bytes: 0,
            speed_bytes_per_sec: 0,
            status: TransferStatus::Queued,
            error_message: None,
            local_path: local_path.to_path_buf(),
            blake3_hash: Some(blake3_hash.clone()),
            created_at: now,
            updated_at: now,
        };
        self.persist_and_emit(&record);

        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        self.active_cancels
            .write()
            .await
            .insert(transfer_id, cancel_tx);

        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| AllmountError::Transfer("transfer semaphore closed".into()))?;

        if *cancel_rx.borrow() {
            self.active_cancels.write().await.remove(&transfer_id);
            record.status = TransferStatus::Cancelled;
            record.updated_at = Utc::now();
            self.persist_and_emit(&record);
            return Err(AllmountError::Cancelled);
        }

        record.status = TransferStatus::InProgress;
        record.updated_at = Utc::now();
        self.persist_and_emit(&record);

        let caption = serde_json::json!({
            "path": logical_path,
            "blake3": blake3_hash,
            "size": total_bytes,
            "folder": false
        });
        let caption_metadata = format!("allmount:v1:{caption}");

        let (prog_tx, mut prog_rx) = mpsc::unbounded_channel::<TransferProgress>();
        let rec_shared = Arc::new(Mutex::new(record.clone()));
        let rec_prog = Arc::clone(&rec_shared);
        let db_prog = self.db.clone();
        let ev_prog = self.event_tx.clone();
        let started_at = Instant::now();

        let prog_task = tokio::spawn(async move {
            let mut last_emit = Instant::now();
            while let Some(p) = prog_rx.recv().await {
                let elapsed = started_at.elapsed().as_secs_f64().max(0.05);
                let speed = (p.transferred_bytes as f64 / elapsed) as u64;
                let mut rec = rec_prog.lock().await;
                rec.transferred_bytes = p.transferred_bytes;
                rec.total_bytes = p.total_bytes;
                rec.speed_bytes_per_sec = speed;
                rec.updated_at = Utc::now();
                if last_emit.elapsed().as_millis() >= 250 || p.transferred_bytes >= p.total_bytes {
                    let _ = db_prog.upsert_transfer(&rec);
                    let _ = ev_prog.send(AllmountEvent::TransferUpdated(rec.clone()));
                    last_emit = Instant::now();
                }
            }
        });

        let upload_fut = provider.upload_file(
            account_id,
            container_id,
            local_path,
            remote_file_name,
            &caption_metadata,
            prog_tx,
        );

        let result = tokio::select! {
            res = upload_fut => res,
            _ = cancel_rx.changed() => {
                Err(AllmountError::Cancelled)
            }
        };

        let _ = prog_task.await;
        self.active_cancels.write().await.remove(&transfer_id);

        let mut final_rec = rec_shared.lock().await.clone();
        match result {
            Ok(remote_ref) => {
                final_rec.status = TransferStatus::Completed;
                final_rec.transferred_bytes = total_bytes;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                self.log_activity(
                    drive_id,
                    "transfer",
                    &format!("Uploaded '{}' ({total_bytes} bytes)", remote_file_name),
                    ActivityLevel::Info,
                );
                Ok((remote_ref, blake3_hash))
            }
            Err(AllmountError::Cancelled) => {
                final_rec.status = TransferStatus::Cancelled;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                Err(AllmountError::Cancelled)
            }
            Err(err) => {
                final_rec.status = TransferStatus::Failed;
                final_rec.error_message = Some(err.to_string());
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                self.log_activity(
                    drive_id,
                    "transfer",
                    &format!("Upload failed for '{}': {err}", remote_file_name),
                    ActivityLevel::Error,
                );
                Err(err)
            }
        }
    }

    /// Executes a staged download with optional BLAKE3 verification.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_download(
        &self,
        provider: Arc<dyn StorageProvider>,
        account_id: allmount_core::AccountId,
        drive_id: DriveId,
        node_id: Option<NodeId>,
        container_id: &str,
        remote_ref: &RemoteFileRef,
        staging_dir: &Path,
        destination_path: &Path,
        expected_blake3: Option<&str>,
    ) -> Result<PathBuf> {
        let transfer_id = TransferId::new();
        let now = Utc::now();
        let staged_part = staging_dir.join(format!("{transfer_id}.part"));
        tokio::fs::create_dir_all(staging_dir).await?;

        let mut record = TransferRecord {
            id: transfer_id,
            drive_id,
            node_id,
            file_name: remote_ref.file_name.clone(),
            direction: TransferDirection::Download,
            total_bytes: remote_ref.size_bytes,
            transferred_bytes: 0,
            speed_bytes_per_sec: 0,
            status: TransferStatus::Queued,
            error_message: None,
            local_path: destination_path.to_path_buf(),
            blake3_hash: expected_blake3.map(|s| s.to_string()),
            created_at: now,
            updated_at: now,
        };
        self.persist_and_emit(&record);

        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        self.active_cancels
            .write()
            .await
            .insert(transfer_id, cancel_tx);

        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| AllmountError::Transfer("transfer semaphore closed".into()))?;

        if *cancel_rx.borrow() {
            self.active_cancels.write().await.remove(&transfer_id);
            record.status = TransferStatus::Cancelled;
            record.updated_at = Utc::now();
            self.persist_and_emit(&record);
            return Err(AllmountError::Cancelled);
        }

        record.status = TransferStatus::InProgress;
        record.updated_at = Utc::now();
        self.persist_and_emit(&record);

        let (prog_tx, mut prog_rx) = mpsc::unbounded_channel::<TransferProgress>();
        let rec_shared = Arc::new(Mutex::new(record.clone()));
        let rec_prog = Arc::clone(&rec_shared);
        let db_prog = self.db.clone();
        let ev_prog = self.event_tx.clone();
        let started_at = Instant::now();

        let prog_task = tokio::spawn(async move {
            let mut last_emit = Instant::now();
            while let Some(p) = prog_rx.recv().await {
                let elapsed = started_at.elapsed().as_secs_f64().max(0.05);
                let speed = (p.transferred_bytes as f64 / elapsed) as u64;
                let mut rec = rec_prog.lock().await;
                rec.transferred_bytes = p.transferred_bytes;
                rec.total_bytes = p.total_bytes;
                rec.speed_bytes_per_sec = speed;
                rec.updated_at = Utc::now();
                if last_emit.elapsed().as_millis() >= 250 || p.transferred_bytes >= p.total_bytes {
                    let _ = db_prog.upsert_transfer(&rec);
                    let _ = ev_prog.send(AllmountEvent::TransferUpdated(rec.clone()));
                    last_emit = Instant::now();
                }
            }
        });

        let dl_fut = provider.download_file(
            account_id,
            container_id,
            remote_ref,
            &staged_part,
            prog_tx,
        );

        let result = tokio::select! {
            res = dl_fut => res,
            _ = cancel_rx.changed() => {
                Err(AllmountError::Cancelled)
            }
        };

        let _ = prog_task.await;
        self.active_cancels.write().await.remove(&transfer_id);

        let mut final_rec = rec_shared.lock().await.clone();
        match result {
            Ok(()) => {
                final_rec.status = TransferStatus::Verifying;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);

                let actual_hash = Self::compute_blake3(&staged_part).await?;
                if let Some(expected) = expected_blake3 {
                    if actual_hash != expected {
                        let _ = tokio::fs::remove_file(&staged_part).await;
                        let err = AllmountError::IntegrityMismatch {
                            expected: expected.to_string(),
                            actual: actual_hash,
                        };
                        final_rec.status = TransferStatus::Failed;
                        final_rec.error_message = Some(err.to_string());
                        final_rec.updated_at = Utc::now();
                        self.persist_and_emit(&final_rec);
                        return Err(err);
                    }
                }

                if let Some(parent) = destination_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                if destination_path.exists() {
                    let _ = tokio::fs::remove_file(destination_path).await;
                }
                if tokio::fs::rename(&staged_part, destination_path)
                    .await
                    .is_err()
                {
                    tokio::fs::copy(&staged_part, destination_path).await?;
                    let _ = tokio::fs::remove_file(&staged_part).await;
                }

                final_rec.blake3_hash = Some(actual_hash);
                final_rec.status = TransferStatus::Completed;
                final_rec.transferred_bytes = final_rec.total_bytes;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                self.log_activity(
                    drive_id,
                    "transfer",
                    &format!("Downloaded '{}'", remote_ref.file_name),
                    ActivityLevel::Info,
                );
                Ok(destination_path.to_path_buf())
            }
            Err(AllmountError::Cancelled) => {
                let _ = tokio::fs::remove_file(&staged_part).await;
                final_rec.status = TransferStatus::Cancelled;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                Err(AllmountError::Cancelled)
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&staged_part).await;
                final_rec.status = TransferStatus::Failed;
                final_rec.error_message = Some(err.to_string());
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                self.log_activity(
                    drive_id,
                    "transfer",
                    &format!("Download failed for '{}': {err}", remote_ref.file_name),
                    ActivityLevel::Error,
                );
                Err(err)
            }
        }
    }

    fn persist_and_emit(&self, record: &TransferRecord) {
        let _ = self.db.upsert_transfer(record);
        let _ = self
            .event_tx
            .send(AllmountEvent::TransferUpdated(record.clone()));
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
    use std::time::{SystemTime, UNIX_EPOCH};

    #[tokio::test]
    async fn computes_streaming_blake3() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("allmount_b3_{nanos}.bin"));
        let data = b"hello allmount blake3 streaming verification";
        std::fs::write(&path, data).unwrap();
        let actual = TransferEngine::compute_blake3(&path).await.unwrap();
        let expected = blake3::hash(data).to_hex().to_string();
        assert_eq!(actual, expected);
        let _ = std::fs::remove_file(&path);
    }
}
