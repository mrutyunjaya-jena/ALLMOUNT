//! Streaming & IDM-style multi-chunk concurrent transfer engine with BLAKE3 integrity verification.

use allmount_core::{
    calculate_transfer_percentage, record_upload_diag, transfer_status_label, AccountId,
    ActivityEntry, ActivityLevel, AllmountError, AllmountEvent, DriveId, NodeId, RemoteFileRef,
    Result, StorageProvider, TransferDirection, TransferId, TransferProgress, TransferRecord,
    TransferStatus, UploadDiagEntry,
};
use allmount_database::Database;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{broadcast, mpsc, Mutex, Notify, RwLock, Semaphore};
use tokio::task::JoinSet;
use uuid::Uuid;

/// Files above 1.95 GB (Telegram's single-document cap) use IDM-style concurrent multi-chunk transfer.
pub const IDM_CHUNK_THRESHOLD_BYTES: u64 = 1_950_000_000;
const IDM_PARALLEL_STREAMS: usize = 6;
const MAX_CHUNK_ATTEMPTS: usize = 3;
const PROGRESS_EMIT_INTERVAL_MS: u128 = 80;
const DB_PROGRESS_PERSIST_INTERVAL_MS: u128 = 500;
const TELEGRAM_SAFE_TEXT_MANIFEST_LEN: usize = 3900;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkPart {
    pub index: usize,
    pub offset: u64,
    pub size: u64,
    pub blake3: String,
    pub message_id: i64,
    pub file_id: String,
    pub unique_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkedManifest {
    pub version: u8,
    pub file_name: String,
    pub total_bytes: u64,
    pub full_blake3: String,
    pub chunk_size: u64,
    pub parts: Vec<ChunkPart>,
}

pub fn choose_idm_chunk_size(total_bytes: u64) -> u64 {
    if total_bytes <= 24 * 1024 * 1024 {
        1024 * 1024
    } else if total_bytes <= 128 * 1024 * 1024 {
        4 * 1024 * 1024
    } else if total_bytes <= 512 * 1024 * 1024 {
        8 * 1024 * 1024
    } else if total_bytes <= 4 * 1024 * 1024 * 1024 {
        32 * 1024 * 1024
    } else {
        total_bytes
            .div_ceil(128)
            .clamp(64 * 1024 * 1024, 1500 * 1024 * 1024)
    }
}

fn log_upload_record_diag(
    logs_dir: Option<&Path>,
    seq_counter: &AtomicU64,
    record: &TransferRecord,
    event_type: &str,
    detail: Option<&str>,
) {
    if record.direction != TransferDirection::Upload {
        return;
    }
    let seq = seq_counter.fetch_add(1, Ordering::SeqCst) + 1;
    let entry = UploadDiagEntry {
        transfer_id: record.id.to_string(),
        seq,
        event_type: event_type.to_string(),
        transferred_bytes: record.transferred_bytes,
        total_bytes: record.total_bytes,
        percentage: calculate_transfer_percentage(
            record.transferred_bytes,
            record.total_bytes,
            record.status,
        ),
        status: transfer_status_label(record.status).to_string(),
        timestamp: Utc::now().to_rfc3339(),
        layer: Some("transfer_engine".to_string()),
        detail: detail.map(|s| s.to_string()),
    };
    record_upload_diag(logs_dir, &entry);
}

fn spawn_progress_forwarder(
    rec_prog: Arc<Mutex<TransferRecord>>,
    db_prog: Database,
    ev_prog: broadcast::Sender<AllmountEvent>,
    started_at: Instant,
    mut prog_rx: mpsc::UnboundedReceiver<TransferProgress>,
    diag_logs_dir: Option<PathBuf>,
    diag_seq: Arc<AtomicU64>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_emit = Instant::now();
        let mut last_db_persist = Instant::now();
        let mut window_start = started_at;
        let mut window_bytes: u64 = 0;
        let mut smoothed_speed: u64 = 0;
        let mut first_non_zero_emitted = false;
        let mut pending_emit = false;

        loop {
            let flush_delay = if pending_emit {
                let elapsed = last_emit.elapsed().as_millis();
                let wait_ms = PROGRESS_EMIT_INTERVAL_MS.saturating_sub(elapsed) as u64;
                tokio::time::sleep(std::time::Duration::from_millis(wait_ms.max(1)))
            } else {
                tokio::time::sleep(std::time::Duration::from_secs(3600))
            };
            tokio::pin!(flush_delay);

            tokio::select! {
                maybe_p = prog_rx.recv() => {
                    let Some(p) = maybe_p else {
                        if pending_emit {
                            let rec = rec_prog.lock().await;
                            if !matches!(
                                rec.status,
                                TransferStatus::Completed
                                    | TransferStatus::Failed
                                    | TransferStatus::Cancelled
                                    | TransferStatus::Paused
                            ) {
                                let _ = db_prog.upsert_transfer(&rec);
                                let _ = ev_prog.send(AllmountEvent::TransferUpdated(rec.clone()));
                                log_upload_record_diag(
                                    diag_logs_dir.as_deref(),
                                    &diag_seq,
                                    &rec,
                                    "transfer_progress",
                                    Some("channel_close_flush"),
                                );
                            }
                        }
                        break;
                    };
                    let mut rec = rec_prog.lock().await;
                    if matches!(
                        rec.status,
                        TransferStatus::Completed
                            | TransferStatus::Failed
                            | TransferStatus::Cancelled
                            | TransferStatus::Paused
                    ) {
                        continue;
                    }
                    if rec.total_bytes == 0 && p.total_bytes > 0 {
                        rec.total_bytes = p.total_bytes;
                    }
                    let clamped = if rec.total_bytes > 0 {
                        p.transferred_bytes.min(rec.total_bytes)
                    } else {
                        p.transferred_bytes
                    };
                    rec.transferred_bytes = rec.transferred_bytes.max(clamped);

                    let win_elapsed = window_start.elapsed().as_secs_f64();
                    if win_elapsed >= 0.4 {
                        let delta_bytes = rec.transferred_bytes.saturating_sub(window_bytes);
                        let inst_speed = (delta_bytes as f64 / win_elapsed) as u64;
                        smoothed_speed = if smoothed_speed == 0 {
                            inst_speed
                        } else {
                            ((smoothed_speed as f64 * 0.4) + (inst_speed as f64 * 0.6)) as u64
                        };
                        window_start = Instant::now();
                        window_bytes = rec.transferred_bytes;
                    } else if smoothed_speed == 0 && rec.transferred_bytes > 0 {
                        let total_elapsed = started_at.elapsed().as_secs_f64().max(0.05);
                        smoothed_speed = (rec.transferred_bytes as f64 / total_elapsed) as u64;
                    }

                    rec.speed_bytes_per_sec = smoothed_speed;
                    rec.updated_at = Utc::now();
                    let hit_first = !first_non_zero_emitted && rec.transferred_bytes > 0;
                    let reached_end = rec.total_bytes > 0 && rec.transferred_bytes >= rec.total_bytes;
                    if hit_first
                        || reached_end
                        || last_emit.elapsed().as_millis() >= PROGRESS_EMIT_INTERVAL_MS
                    {
                        if hit_first {
                            first_non_zero_emitted = true;
                        }
                        if hit_first
                            || reached_end
                            || last_db_persist.elapsed().as_millis() >= DB_PROGRESS_PERSIST_INTERVAL_MS
                        {
                            let _ = db_prog.upsert_transfer(&rec);
                            last_db_persist = Instant::now();
                        }
                        let _ = ev_prog.send(AllmountEvent::TransferUpdated(rec.clone()));
                        log_upload_record_diag(
                            diag_logs_dir.as_deref(),
                            &diag_seq,
                            &rec,
                            "transfer_progress",
                            None,
                        );
                        last_emit = Instant::now();
                        pending_emit = false;
                    } else {
                        pending_emit = true;
                    }
                }
                _ = &mut flush_delay, if pending_emit => {
                    let rec = rec_prog.lock().await;
                    pending_emit = false;
                    if !matches!(
                        rec.status,
                        TransferStatus::Completed
                            | TransferStatus::Failed
                            | TransferStatus::Cancelled
                            | TransferStatus::Paused
                    ) {
                        if last_db_persist.elapsed().as_millis() >= DB_PROGRESS_PERSIST_INTERVAL_MS {
                            let _ = db_prog.upsert_transfer(&rec);
                            last_db_persist = Instant::now();
                        }
                        let _ = ev_prog.send(AllmountEvent::TransferUpdated(rec.clone()));
                        log_upload_record_diag(
                            diag_logs_dir.as_deref(),
                            &diag_seq,
                            &rec,
                            "transfer_progress",
                            Some("trailing_flush"),
                        );
                        last_emit = Instant::now();
                    }
                }
            }
        }
    })
}

struct TransferSlotGuard {
    active_slots: Arc<AtomicUsize>,
    slot_notify: Arc<Notify>,
}

impl Drop for TransferSlotGuard {
    fn drop(&mut self) {
        self.active_slots.fetch_sub(1, Ordering::SeqCst);
        self.slot_notify.notify_waiters();
    }
}

#[derive(Clone)]
pub struct TransferEngine {
    db: Database,
    event_tx: broadcast::Sender<AllmountEvent>,
    active_slots: Arc<AtomicUsize>,
    slot_notify: Arc<Notify>,
    max_concurrent: Arc<RwLock<usize>>,
    active_cancels: Arc<RwLock<HashMap<TransferId, tokio::sync::watch::Sender<bool>>>>,
    active_pauses: Arc<RwLock<HashMap<TransferId, tokio::sync::watch::Sender<bool>>>>,
    node_transfers: Arc<RwLock<HashMap<NodeId, Vec<TransferId>>>>,
    cancelled_ids: Arc<RwLock<HashSet<TransferId>>>,
    paused_ids: Arc<RwLock<HashSet<TransferId>>>,
    diag_logs_dir: Arc<std::sync::RwLock<Option<PathBuf>>>,
    upload_seqs: Arc<std::sync::Mutex<HashMap<TransferId, Arc<AtomicU64>>>>,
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
            active_slots: Arc::new(AtomicUsize::new(0)),
            slot_notify: Arc::new(Notify::new()),
            max_concurrent: Arc::new(RwLock::new(concurrency)),
            active_cancels: Arc::new(RwLock::new(HashMap::new())),
            active_pauses: Arc::new(RwLock::new(HashMap::new())),
            node_transfers: Arc::new(RwLock::new(HashMap::new())),
            cancelled_ids: Arc::new(RwLock::new(HashSet::new())),
            paused_ids: Arc::new(RwLock::new(HashSet::new())),
            diag_logs_dir: Arc::new(std::sync::RwLock::new(None)),
            upload_seqs: Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    pub fn set_diagnostics_dir(&self, logs_dir: PathBuf) {
        if let Ok(mut guard) = self.diag_logs_dir.write() {
            *guard = Some(logs_dir);
        }
    }

    pub fn diagnostics_dir(&self) -> Option<PathBuf> {
        self.diag_logs_dir.read().ok().and_then(|g| g.clone())
    }

    fn upload_seq_for(&self, transfer_id: TransferId) -> Arc<AtomicU64> {
        if let Ok(mut map) = self.upload_seqs.lock() {
            return Arc::clone(
                map.entry(transfer_id)
                    .or_insert_with(|| Arc::new(AtomicU64::new(0))),
            );
        }
        Arc::new(AtomicU64::new(0))
    }

    fn cleanup_upload_seq(&self, transfer_id: TransferId) {
        if let Ok(mut map) = self.upload_seqs.lock() {
            map.remove(&transfer_id);
        }
    }

    pub async fn set_max_concurrent(&self, max_concurrent: usize) {
        let clamped = max_concurrent.max(1);
        *self.max_concurrent.write().await = clamped;
        self.slot_notify.notify_waiters();
    }

    async fn acquire_transfer_slot(&self) -> TransferSlotGuard {
        loop {
            let notified = self.slot_notify.notified();
            let limit = *self.max_concurrent.read().await;
            let cur = self.active_slots.load(Ordering::SeqCst);
            if cur < limit
                && self
                    .active_slots
                    .compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                return TransferSlotGuard {
                    active_slots: Arc::clone(&self.active_slots),
                    slot_notify: Arc::clone(&self.slot_notify),
                };
            }
            notified.await;
        }
    }

    pub fn list_transfers(&self, limit: usize) -> Result<Vec<TransferRecord>> {
        self.db.list_transfers(limit)
    }

    pub fn mark_interrupted_on_startup(&self) -> Result<usize> {
        self.db.mark_interrupted_transfers_cancelled()
    }

    pub async fn pause_transfer(&self, transfer_id: TransferId) -> Result<()> {
        self.paused_ids.write().await.insert(transfer_id);
        if let Some(tx) = self.active_pauses.read().await.get(&transfer_id) {
            let _ = tx.send(true);
        }
        if let Ok(Some(mut rec)) = self.db.get_transfer(transfer_id) {
            if matches!(
                rec.status,
                TransferStatus::Queued | TransferStatus::InProgress
            ) {
                rec.status = TransferStatus::Paused;
                rec.speed_bytes_per_sec = 0;
                rec.updated_at = Utc::now();
                self.persist_and_emit(&rec);
            }
        }
        Ok(())
    }

    pub async fn resume_transfer(&self, transfer_id: TransferId) -> Result<()> {
        self.paused_ids.write().await.remove(&transfer_id);
        if let Some(tx) = self.active_pauses.read().await.get(&transfer_id) {
            let _ = tx.send(false);
        }
        if let Ok(Some(mut rec)) = self.db.get_transfer(transfer_id) {
            if rec.status == TransferStatus::Paused {
                rec.status = TransferStatus::Queued;
                rec.updated_at = Utc::now();
                self.persist_and_emit(&rec);
            }
        }
        Ok(())
    }

    pub async fn cancel_transfer(&self, transfer_id: TransferId) -> Result<()> {
        self.cancelled_ids.write().await.insert(transfer_id);
        self.paused_ids.write().await.remove(&transfer_id);
        if let Some(tx) = self.active_cancels.read().await.get(&transfer_id) {
            let _ = tx.send(true);
        }
        if let Ok(Some(rec)) = self.db.get_transfer(transfer_id) {
            if matches!(
                rec.status,
                TransferStatus::Queued
                    | TransferStatus::InProgress
                    | TransferStatus::Paused
                    | TransferStatus::Verifying
            ) {
                self.log_activity(
                    rec.drive_id,
                    "transfer",
                    &format!(
                        "Cancelled {} '{}'",
                        match rec.direction {
                            TransferDirection::Upload => "upload",
                            TransferDirection::Download => "download",
                        },
                        rec.file_name
                    ),
                    ActivityLevel::Info,
                );
            }
        }
        self.db.delete_transfer(transfer_id)?;
        let _ = self
            .event_tx
            .send(AllmountEvent::TransferRemoved { transfer_id });
        Ok(())
    }

    pub fn clear_finished_transfers(&self) -> Result<usize> {
        let all = self.db.list_transfers(500)?;
        let removed_ids: Vec<TransferId> = all
            .into_iter()
            .filter(|t| {
                matches!(
                    t.status,
                    TransferStatus::Completed | TransferStatus::Failed | TransferStatus::Cancelled
                )
            })
            .map(|t| t.id)
            .collect();
        let count = self.db.clear_inactive_transfers()?;
        for transfer_id in removed_ids {
            let _ = self
                .event_tx
                .send(AllmountEvent::TransferRemoved { transfer_id });
        }
        Ok(count)
    }

    pub async fn cancel_transfers_for_nodes(&self, node_ids: &[NodeId]) {
        if node_ids.is_empty() {
            return;
        }
        let mut to_cancel = Vec::new();
        {
            let map = self.node_transfers.read().await;
            for nid in node_ids {
                if let Some(tids) = map.get(nid) {
                    to_cancel.extend(tids.iter().copied());
                }
            }
        }
        for tid in to_cancel {
            let _ = self.cancel_transfer(tid).await;
        }
    }

    pub async fn cancel_transfers_for_drive(&self, drive_id: DriveId) {
        let Ok(records) = self.db.list_transfers(1000) else {
            return;
        };
        for rec in records {
            if rec.drive_id == drive_id
                && matches!(
                    rec.status,
                    TransferStatus::Queued
                        | TransferStatus::InProgress
                        | TransferStatus::Paused
                        | TransferStatus::Verifying
                )
            {
                let _ = self.cancel_transfer(rec.id).await;
            }
        }
    }

    async fn unregister_transfer_handle(&self, transfer_id: TransferId, node_id: Option<NodeId>) {
        self.active_cancels.write().await.remove(&transfer_id);
        self.active_pauses.write().await.remove(&transfer_id);
        self.cancelled_ids.write().await.remove(&transfer_id);
        self.paused_ids.write().await.remove(&transfer_id);
        if let Some(nid) = node_id {
            let mut map = self.node_transfers.write().await;
            if let Some(list) = map.get_mut(&nid) {
                list.retain(|id| *id != transfer_id);
                if list.is_empty() {
                    map.remove(&nid);
                }
            }
        }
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

    /// Executes an upload using single-stream for small files or IDM multi-chunk concurrent streams
    /// for files larger than 2 MiB, with full BLAKE3 integrity verification.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_upload(
        &self,
        provider: Arc<dyn StorageProvider>,
        account_id: AccountId,
        drive_id: DriveId,
        node_id: Option<NodeId>,
        container_id: &str,
        staging_dir: &Path,
        local_path: &Path,
        remote_file_name: &str,
        logical_path: &str,
    ) -> Result<(RemoteFileRef, String)> {
        self.execute_upload_with_threshold(
            provider,
            account_id,
            drive_id,
            node_id,
            container_id,
            staging_dir,
            local_path,
            remote_file_name,
            logical_path,
            IDM_CHUNK_THRESHOLD_BYTES,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn execute_upload_with_threshold(
        &self,
        provider: Arc<dyn StorageProvider>,
        account_id: AccountId,
        drive_id: DriveId,
        node_id: Option<NodeId>,
        container_id: &str,
        staging_dir: &Path,
        local_path: &Path,
        remote_file_name: &str,
        logical_path: &str,
        idm_threshold_bytes: u64,
    ) -> Result<(RemoteFileRef, String)> {
        self.execute_upload_with_options(
            provider,
            account_id,
            drive_id,
            node_id,
            container_id,
            staging_dir,
            local_path,
            remote_file_name,
            logical_path,
            "",
            None,
            idm_threshold_bytes,
        )
        .await
    }

    pub fn record_completed_zero_byte_upload(
        &self,
        drive_id: DriveId,
        node_id: Option<NodeId>,
        file_name: &str,
        logical_path: &str,
        blake3_hash: &str,
    ) {
        let now = Utc::now();
        let rec = TransferRecord {
            id: TransferId::new(),
            drive_id,
            node_id,
            file_name: file_name.to_string(),
            direction: TransferDirection::Upload,
            total_bytes: 0,
            transferred_bytes: 0,
            speed_bytes_per_sec: 0,
            status: TransferStatus::Completed,
            error_message: None,
            local_path: PathBuf::from(logical_path),
            blake3_hash: Some(blake3_hash.to_string()),
            created_at: now,
            updated_at: now,
        };
        self.persist_and_emit(&rec);
        self.log_activity(
            drive_id,
            "transfer",
            &format!("Uploaded '{}' (0 bytes)", file_name),
            ActivityLevel::Info,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn execute_upload_with_options(
        &self,
        provider: Arc<dyn StorageProvider>,
        account_id: AccountId,
        drive_id: DriveId,
        node_id: Option<NodeId>,
        container_id: &str,
        staging_dir: &Path,
        local_path: &Path,
        remote_file_name: &str,
        logical_path: &str,
        caption_metadata: &str,
        precomputed_blake3: Option<String>,
        idm_threshold_bytes: u64,
    ) -> Result<(RemoteFileRef, String)> {
        let meta = tokio::fs::metadata(local_path).await?;
        let total_bytes = meta.len();
        let blake3_hash = match precomputed_blake3 {
            Some(h) => h,
            None => Self::compute_blake3(local_path).await?,
        };

        let transfer_id = TransferId::new();
        let now = Utc::now();
        let record = TransferRecord {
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
            local_path: PathBuf::from(logical_path),
            blake3_hash: Some(blake3_hash.clone()),
            created_at: now,
            updated_at: now,
        };
        self.persist_and_emit(&record);

        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        let (pause_tx, mut pause_rx) = tokio::sync::watch::channel(false);
        self.active_cancels
            .write()
            .await
            .insert(transfer_id, cancel_tx);
        self.active_pauses.write().await.insert(transfer_id, pause_tx);
        if let Some(nid) = node_id {
            self.node_transfers
                .write()
                .await
                .entry(nid)
                .or_default()
                .push(transfer_id);
        }

        let rec_shared = Arc::new(Mutex::new(record.clone()));
        let mut final_result: Option<Result<RemoteFileRef>> = None;

        loop {
            while *pause_rx.borrow() || self.paused_ids.read().await.contains(&transfer_id) {
                {
                    let mut r = rec_shared.lock().await;
                    r.status = TransferStatus::Paused;
                    r.speed_bytes_per_sec = 0;
                    r.updated_at = Utc::now();
                    self.persist_and_emit(&r);
                }
                tokio::select! {
                    _ = pause_rx.changed() => {}
                    _ = cancel_rx.changed() => {
                        final_result = Some(Err(AllmountError::Cancelled));
                        break;
                    }
                }
                if *cancel_rx.borrow() || self.cancelled_ids.read().await.contains(&transfer_id) {
                    final_result = Some(Err(AllmountError::Cancelled));
                    break;
                }
            }
            if final_result.is_some() {
                break;
            }

            let permit = tokio::select! {
                guard = self.acquire_transfer_slot() => guard,
                _ = cancel_rx.changed() => {
                    final_result = Some(Err(AllmountError::Cancelled));
                    break;
                }
            };

            if *cancel_rx.borrow() || self.cancelled_ids.read().await.contains(&transfer_id) {
                drop(permit);
                final_result = Some(Err(AllmountError::Cancelled));
                break;
            }
            if *pause_rx.borrow() || self.paused_ids.read().await.contains(&transfer_id) {
                drop(permit);
                continue;
            }

            {
                let mut r = rec_shared.lock().await;
                r.status = TransferStatus::InProgress;
                r.updated_at = Utc::now();
                self.persist_and_emit(&r);
            }

            let (prog_tx, prog_rx) = mpsc::unbounded_channel::<TransferProgress>();
            let prog_task = spawn_progress_forwarder(
                Arc::clone(&rec_shared),
                self.db.clone(),
                self.event_tx.clone(),
                Instant::now(),
                prog_rx,
                self.diagnostics_dir(),
                self.upload_seq_for(transfer_id),
            );

            let (attempt_abort_tx, attempt_abort_rx) = tokio::sync::watch::channel(false);
            let provider_c = Arc::clone(&provider);
            let container_s = container_id.to_string();
            let local_p = local_path.to_path_buf();
            let staging_p = staging_dir.to_path_buf();
            let remote_s = remote_file_name.to_string();
            let logical_s = logical_path.to_string();
            let caption_s = caption_metadata.to_string();
            let blake3_for_upload = blake3_hash.clone();

            let mut upload_fut = Box::pin(async move {
                if total_bytes > idm_threshold_bytes {
                    let mut abort_rx2 = attempt_abort_rx;
                    tokio::select! {
                        res = Self::upload_idm_chunked(
                            provider_c,
                            account_id,
                            &container_s,
                            transfer_id,
                            &staging_p,
                            &local_p,
                            &remote_s,
                            &logical_s,
                            total_bytes,
                            &blake3_for_upload,
                            prog_tx,
                        ) => res,
                        _ = abort_rx2.changed() => Err(AllmountError::Cancelled),
                    }
                } else {
                    provider_c
                        .upload_file_cancellable(
                            account_id,
                            &container_s,
                            &local_p,
                            &remote_s,
                            &caption_s,
                            prog_tx,
                            attempt_abort_rx,
                        )
                        .await
                }
            });

            enum AttemptOutcome {
                Done(Result<RemoteFileRef>),
                Paused,
                Cancelled,
            }

            let outcome = tokio::select! {
                res = &mut upload_fut => AttemptOutcome::Done(res),
                _ = async {
                    loop {
                        let _ = pause_rx.changed().await;
                        if *pause_rx.borrow() {
                            break;
                        }
                    }
                } => {
                    let _ = attempt_abort_tx.send(true);
                    let _ = tokio::time::timeout(std::time::Duration::from_millis(1200), &mut upload_fut).await;
                    AttemptOutcome::Paused
                }
                _ = cancel_rx.changed() => {
                    let _ = attempt_abort_tx.send(true);
                    let _ = tokio::time::timeout(std::time::Duration::from_millis(1200), &mut upload_fut).await;
                    AttemptOutcome::Cancelled
                }
            };
            drop(permit);

            match outcome {
                AttemptOutcome::Paused => {
                    prog_task.abort();
                    continue;
                }
                AttemptOutcome::Cancelled => {
                    prog_task.abort();
                    final_result = Some(Err(AllmountError::Cancelled));
                    break;
                }
                AttemptOutcome::Done(res) => {
                    if matches!(res, Err(AllmountError::Cancelled)) {
                        prog_task.abort();
                    } else {
                        let _ = prog_task.await;
                    }
                    final_result = Some(res);
                    break;
                }
            }
        }

        let result = final_result.unwrap_or(Err(AllmountError::Cancelled));
        let was_cancelled = self.cancelled_ids.read().await.contains(&transfer_id);
        self.unregister_transfer_handle(transfer_id, node_id).await;

        let mut final_rec = rec_shared.lock().await;
        if was_cancelled || matches!(result, Err(AllmountError::Cancelled)) {
            final_rec.status = TransferStatus::Cancelled;
            final_rec.speed_bytes_per_sec = 0;
            final_rec.updated_at = Utc::now();
            let seq = self.upload_seq_for(transfer_id);
            log_upload_record_diag(
                self.diagnostics_dir().as_deref(),
                &seq,
                &final_rec,
                "transfer_removed",
                Some("cancelled"),
            );
            self.cleanup_upload_seq(transfer_id);
            drop(final_rec);
            let _ = tokio::fs::remove_dir_all(staging_dir.join(format!("idm_up_{transfer_id}"))).await;
            let _ = self.db.delete_transfer(transfer_id);
            let _ = self
                .event_tx
                .send(AllmountEvent::TransferRemoved { transfer_id });
            return Err(AllmountError::Cancelled);
        }
        match result {
            Ok(remote_ref) => {
                final_rec.status = TransferStatus::Verifying;
                if total_bytes > 0 {
                    final_rec.total_bytes = total_bytes;
                    final_rec.transferred_bytes = total_bytes;
                }
                final_rec.speed_bytes_per_sec = 0;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);

                let remote_size_mismatch = total_bytes > 0
                    && total_bytes <= idm_threshold_bytes
                    && remote_ref.size_bytes > 0
                    && remote_ref.size_bytes != total_bytes;
                if remote_ref.message_id == 0 || remote_ref.file_id.is_empty() || remote_size_mismatch
                {
                    let reason = if remote_size_mismatch {
                        format!(
                            "remote size verification failed (expected {total_bytes} bytes, got {})",
                            remote_ref.size_bytes
                        )
                    } else {
                        "remote upload confirmation missing valid message reference".to_string()
                    };
                    final_rec.status = TransferStatus::Failed;
                    final_rec.error_message = Some(reason.clone());
                    final_rec.speed_bytes_per_sec = 0;
                    final_rec.updated_at = Utc::now();
                    self.persist_and_emit(&final_rec);
                    self.cleanup_upload_seq(transfer_id);
                    self.log_activity(
                        drive_id,
                        "transfer",
                        &format!("Upload verification failed for '{}': {reason}", remote_file_name),
                        ActivityLevel::Error,
                    );
                    return Err(AllmountError::Transfer(reason));
                }

                let final_total = if total_bytes > 0 {
                    total_bytes
                } else if final_rec.total_bytes > 0 {
                    final_rec.total_bytes.max(final_rec.transferred_bytes)
                } else if remote_ref.size_bytes > 0 {
                    remote_ref.size_bytes
                } else {
                    final_rec.transferred_bytes
                };
                final_rec.status = TransferStatus::Completed;
                final_rec.total_bytes = final_total;
                final_rec.transferred_bytes = final_total;
                final_rec.speed_bytes_per_sec = 0;
                final_rec.error_message = None;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                self.cleanup_upload_seq(transfer_id);
                self.log_activity(
                    drive_id,
                    "transfer",
                    &format!(
                        "Uploaded '{}' ({} bytes{})",
                        remote_file_name,
                        final_total,
                        if final_total > idm_threshold_bytes {
                            ", IDM multi-chunk"
                        } else {
                            ""
                        }
                    ),
                    ActivityLevel::Info,
                );
                Ok((remote_ref, blake3_hash))
            }
            Err(AllmountError::Cancelled) => {
                let _ = tokio::fs::remove_dir_all(staging_dir.join(format!("idm_up_{transfer_id}"))).await;
                final_rec.status = TransferStatus::Cancelled;
                final_rec.speed_bytes_per_sec = 0;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                self.cleanup_upload_seq(transfer_id);
                Err(AllmountError::Cancelled)
            }
            Err(err) => {
                let _ = tokio::fs::remove_dir_all(staging_dir.join(format!("idm_up_{transfer_id}"))).await;
                final_rec.status = TransferStatus::Failed;
                final_rec.error_message = Some(err.to_string());
                final_rec.speed_bytes_per_sec = 0;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                self.cleanup_upload_seq(transfer_id);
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

    #[allow(clippy::too_many_arguments)]
    async fn upload_idm_chunked(
        provider: Arc<dyn StorageProvider>,
        account_id: AccountId,
        container_id: &str,
        transfer_id: TransferId,
        staging_dir: &Path,
        local_path: &Path,
        remote_file_name: &str,
        logical_path: &str,
        total_bytes: u64,
        full_blake3: &str,
        prog_tx: mpsc::UnboundedSender<TransferProgress>,
    ) -> Result<RemoteFileRef> {
        let chunk_size = choose_idm_chunk_size(total_bytes);
        let work_dir = staging_dir.join(format!("idm_up_{transfer_id}"));
        tokio::fs::create_dir_all(&work_dir).await?;

        let mut ranges = Vec::new();
        let mut offset = 0u64;
        let mut index = 0usize;
        while offset < total_bytes {
            let size = (total_bytes - offset).min(chunk_size);
            ranges.push((index, offset, size));
            offset += size;
            index += 1;
        }
        let total_parts = ranges.len();
        let chunk_progress: Arc<Vec<AtomicU64>> =
            Arc::new((0..total_parts).map(|_| AtomicU64::new(0)).collect());
        let sem = Arc::new(Semaphore::new(IDM_PARALLEL_STREAMS));
        let mut join_set: JoinSet<Result<ChunkPart>> = JoinSet::new();

        for (idx, off, len) in ranges {
            let provider = Arc::clone(&provider);
            let container = container_id.to_string();
            let src_path = local_path.to_path_buf();
            let part_path = work_dir.join(format!("{remote_file_name}.part{:04}", idx + 1));
            let part_name = format!("{remote_file_name}.part{:04}", idx + 1);
            let sem = Arc::clone(&sem);
            let progress_vec = Arc::clone(&chunk_progress);
            let agg_tx = prog_tx.clone();

            join_set.spawn(async move {
                let _permit = sem
                    .acquire()
                    .await
                    .map_err(|_| AllmountError::Transfer("chunk semaphore closed".into()))?;
                let part_hash = slice_file_range(&src_path, &part_path, off, len).await?;
                let chunk_caption = format!(
                    "Chunk {}/{total_parts}: {part_name}\nallmount:v1:{}",
                    idx + 1,
                    serde_json::json!({
                        "chunk": true,
                        "upload_id": transfer_id.to_string(),
                        "index": idx,
                        "total": total_parts,
                        "offset": off,
                        "size": len,
                        "blake3": part_hash,
                        "folder": false
                    })
                );

                let mut last_err = None;
                let mut uploaded_ref = None;
                for attempt in 1..=MAX_CHUNK_ATTEMPTS {
                    let (local_tx, mut local_rx) = mpsc::unbounded_channel::<TransferProgress>();
                    let p_vec = Arc::clone(&progress_vec);
                    let p_agg = agg_tx.clone();
                    let bridge = tokio::spawn(async move {
                        while let Some(p) = local_rx.recv().await {
                            p_vec[idx].store(p.transferred_bytes.min(len), Ordering::Relaxed);
                            let sum: u64 = p_vec.iter().map(|a| a.load(Ordering::Relaxed)).sum();
                            let _ = p_agg.send(TransferProgress {
                                transferred_bytes: sum.min(total_bytes),
                                total_bytes,
                            });
                        }
                    });

                    let res = provider
                        .upload_file(
                            account_id,
                            &container,
                            &part_path,
                            &part_name,
                            &chunk_caption,
                            local_tx,
                        )
                        .await;
                    let _ = bridge.await;
                    match res {
                        Ok(rref) => {
                            progress_vec[idx].store(len, Ordering::Relaxed);
                            let sum: u64 = progress_vec.iter().map(|a| a.load(Ordering::Relaxed)).sum();
                            let _ = agg_tx.send(TransferProgress {
                                transferred_bytes: sum.min(total_bytes),
                                total_bytes,
                            });
                            uploaded_ref = Some(rref);
                            break;
                        }
                        Err(e) => {
                            progress_vec[idx].store(0, Ordering::Relaxed);
                            last_err = Some(e);
                            if attempt < MAX_CHUNK_ATTEMPTS {
                                tokio::time::sleep(std::time::Duration::from_millis(
                                    400 * attempt as u64,
                                ))
                                .await;
                            }
                        }
                    }
                }
                let _ = tokio::fs::remove_file(&part_path).await;
                let rref = uploaded_ref.ok_or_else(|| {
                    last_err.unwrap_or_else(|| AllmountError::Transfer("chunk upload failed".into()))
                })?;
                Ok(ChunkPart {
                    index: idx,
                    offset: off,
                    size: len,
                    blake3: part_hash,
                    message_id: rref.message_id,
                    file_id: rref.file_id,
                    unique_id: rref.unique_id,
                })
            });
        }

        let mut parts = Vec::with_capacity(total_parts);
        while let Some(joined) = join_set.join_next().await {
            let part = joined
                .map_err(|e| AllmountError::Transfer(format!("chunk worker panicked: {e}")))??;
            parts.push(part);
        }
        parts.sort_by_key(|p| p.index);

        let manifest = ChunkedManifest {
            version: 1,
            file_name: remote_file_name.to_string(),
            total_bytes,
            full_blake3: full_blake3.to_string(),
            chunk_size,
            parts,
        };
        let manifest_json = serde_json::to_string(&manifest)
            .map_err(|e| AllmountError::Transfer(format!("manifest serialization failed: {e}")))?;

        let meta_json = serde_json::json!({
            "path": logical_path,
            "blake3": full_blake3,
            "size": total_bytes,
            "chunked": true,
            "parts": total_parts,
            "folder": false
        });
        let manifest_caption = format!(
            "File: {remote_file_name} ({logical_path}) [IDM {total_parts} chunks]\nallmount:v1:{meta_json}"
        );
        let inline_text_body = format!("{manifest_caption}\nallmount-manifest:v1:{manifest_json}");

        if inline_text_body.len() <= TELEGRAM_SAFE_TEXT_MANIFEST_LEN {
            if let Ok(Some(mref)) = provider
                .upload_text_entry(
                    account_id,
                    container_id,
                    remote_file_name,
                    total_bytes,
                    &inline_text_body,
                )
                .await
            {
                let _ = tokio::fs::remove_dir_all(&work_dir).await;
                return Ok(RemoteFileRef {
                    message_id: mref.message_id,
                    file_id: mref.file_id,
                    unique_id: mref.unique_id,
                    size_bytes: total_bytes,
                    file_name: remote_file_name.to_string(),
                });
            }
        }

        let manifest_path = work_dir.join(format!("{remote_file_name}.allmount-manifest.bin"));
        tokio::fs::write(&manifest_path, manifest_json.as_bytes()).await?;

        let (m_tx, _m_rx) = mpsc::unbounded_channel();
        let manifest_ref = provider
            .upload_file(
                account_id,
                container_id,
                &manifest_path,
                remote_file_name,
                &manifest_caption,
                m_tx,
            )
            .await;
        let _ = tokio::fs::remove_dir_all(&work_dir).await;
        let mref = manifest_ref?;

        Ok(RemoteFileRef {
            message_id: mref.message_id,
            file_id: mref.file_id,
            unique_id: mref.unique_id,
            size_bytes: total_bytes,
            file_name: remote_file_name.to_string(),
        })
    }

    /// Executes a staged download with automatic IDM-style multi-chunk concurrent assembly and BLAKE3 verification.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_download(
        &self,
        provider: Arc<dyn StorageProvider>,
        account_id: AccountId,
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

        let record = TransferRecord {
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
        let (pause_tx, mut pause_rx) = tokio::sync::watch::channel(false);
        self.active_cancels
            .write()
            .await
            .insert(transfer_id, cancel_tx);
        self.active_pauses.write().await.insert(transfer_id, pause_tx);
        if let Some(nid) = node_id {
            self.node_transfers
                .write()
                .await
                .entry(nid)
                .or_default()
                .push(transfer_id);
        }

        let rec_shared = Arc::new(Mutex::new(record.clone()));
        let mut final_result: Option<Result<bool>> = None;

        loop {
            while *pause_rx.borrow() || self.paused_ids.read().await.contains(&transfer_id) {
                {
                    let mut r = rec_shared.lock().await;
                    r.status = TransferStatus::Paused;
                    r.speed_bytes_per_sec = 0;
                    r.updated_at = Utc::now();
                    self.persist_and_emit(&r);
                }
                tokio::select! {
                    _ = pause_rx.changed() => {}
                    _ = cancel_rx.changed() => {
                        final_result = Some(Err(AllmountError::Cancelled));
                        break;
                    }
                }
                if *cancel_rx.borrow() || self.cancelled_ids.read().await.contains(&transfer_id) {
                    final_result = Some(Err(AllmountError::Cancelled));
                    break;
                }
            }
            if final_result.is_some() {
                break;
            }

            let permit = tokio::select! {
                guard = self.acquire_transfer_slot() => guard,
                _ = cancel_rx.changed() => {
                    final_result = Some(Err(AllmountError::Cancelled));
                    break;
                }
            };

            if *cancel_rx.borrow() || self.cancelled_ids.read().await.contains(&transfer_id) {
                drop(permit);
                final_result = Some(Err(AllmountError::Cancelled));
                break;
            }
            if *pause_rx.borrow() || self.paused_ids.read().await.contains(&transfer_id) {
                drop(permit);
                continue;
            }

            {
                let mut r = rec_shared.lock().await;
                r.status = TransferStatus::InProgress;
                r.updated_at = Utc::now();
                self.persist_and_emit(&r);
            }

            let (prog_tx, prog_rx) = mpsc::unbounded_channel::<TransferProgress>();
            let prog_task = spawn_progress_forwarder(
                Arc::clone(&rec_shared),
                self.db.clone(),
                self.event_tx.clone(),
                Instant::now(),
                prog_rx,
                self.diagnostics_dir(),
                self.upload_seq_for(transfer_id),
            );

            let (attempt_abort_tx, attempt_abort_rx) = tokio::sync::watch::channel(false);
            let mut dl_fut = Box::pin(Self::download_maybe_idm_chunked(
                Arc::clone(&provider),
                account_id,
                container_id,
                transfer_id,
                remote_ref,
                staging_dir,
                &staged_part,
                expected_blake3,
                prog_tx,
                attempt_abort_rx,
            ));

            enum DlOutcome {
                Done(Result<bool>),
                Paused,
                Cancelled,
            }

            let outcome = tokio::select! {
                res = &mut dl_fut => DlOutcome::Done(res),
                _ = async {
                    loop {
                        let _ = pause_rx.changed().await;
                        if *pause_rx.borrow() {
                            break;
                        }
                    }
                } => {
                    let _ = attempt_abort_tx.send(true);
                    let _ = tokio::time::timeout(std::time::Duration::from_millis(1200), &mut dl_fut).await;
                    DlOutcome::Paused
                }
                _ = cancel_rx.changed() => {
                    let _ = attempt_abort_tx.send(true);
                    let _ = tokio::time::timeout(std::time::Duration::from_millis(1200), &mut dl_fut).await;
                    DlOutcome::Cancelled
                }
            };
            drop(permit);

            match outcome {
                DlOutcome::Paused => {
                    prog_task.abort();
                    continue;
                }
                DlOutcome::Cancelled => {
                    prog_task.abort();
                    final_result = Some(Err(AllmountError::Cancelled));
                    break;
                }
                DlOutcome::Done(res) => {
                    if matches!(res, Err(AllmountError::Cancelled)) {
                        prog_task.abort();
                    } else {
                        let _ = prog_task.await;
                    }
                    final_result = Some(res);
                    break;
                }
            }
        }

        let result = final_result.unwrap_or(Err(AllmountError::Cancelled));
        let was_cancelled = self.cancelled_ids.read().await.contains(&transfer_id);
        self.unregister_transfer_handle(transfer_id, node_id).await;

        let mut final_rec = rec_shared.lock().await;
        if was_cancelled || matches!(result, Err(AllmountError::Cancelled)) {
            final_rec.status = TransferStatus::Cancelled;
            final_rec.speed_bytes_per_sec = 0;
            final_rec.updated_at = Utc::now();
            drop(final_rec);
            let _ = tokio::fs::remove_file(&staged_part).await;
            let _ = tokio::fs::remove_dir_all(staging_dir.join(format!("idm_dl_{transfer_id}"))).await;
            let _ = self.db.delete_transfer(transfer_id);
            let _ = self
                .event_tx
                .send(AllmountEvent::TransferRemoved { transfer_id });
            return Err(AllmountError::Cancelled);
        }
        match result {
            Ok(used_idm) => {
                final_rec.status = TransferStatus::Verifying;
                final_rec.speed_bytes_per_sec = 0;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);

                let actual_len = tokio::fs::metadata(&staged_part).await?.len();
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
                        final_rec.speed_bytes_per_sec = 0;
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

                let final_total = if final_rec.total_bytes > 0 {
                    final_rec.total_bytes.max(actual_len)
                } else {
                    actual_len
                };
                final_rec.blake3_hash = Some(actual_hash);
                final_rec.status = TransferStatus::Completed;
                final_rec.total_bytes = final_total;
                final_rec.transferred_bytes = final_total;
                final_rec.speed_bytes_per_sec = 0;
                final_rec.error_message = None;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                self.log_activity(
                    drive_id,
                    "transfer",
                    &format!(
                        "Downloaded '{}'{}",
                        remote_ref.file_name,
                        if used_idm { " (IDM multi-chunk)" } else { "" }
                    ),
                    ActivityLevel::Info,
                );
                Ok(destination_path.to_path_buf())
            }
            Err(AllmountError::Cancelled) => {
                let _ = tokio::fs::remove_file(&staged_part).await;
                let _ = tokio::fs::remove_dir_all(staging_dir.join(format!("idm_dl_{transfer_id}"))).await;
                final_rec.status = TransferStatus::Cancelled;
                final_rec.speed_bytes_per_sec = 0;
                final_rec.updated_at = Utc::now();
                self.persist_and_emit(&final_rec);
                Err(AllmountError::Cancelled)
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&staged_part).await;
                let _ = tokio::fs::remove_dir_all(staging_dir.join(format!("idm_dl_{transfer_id}"))).await;
                final_rec.status = TransferStatus::Failed;
                final_rec.error_message = Some(err.to_string());
                final_rec.speed_bytes_per_sec = 0;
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

    #[allow(clippy::too_many_arguments)]
    async fn download_maybe_idm_chunked(
        provider: Arc<dyn StorageProvider>,
        account_id: AccountId,
        container_id: &str,
        transfer_id: TransferId,
        remote_ref: &RemoteFileRef,
        staging_dir: &Path,
        staged_part: &Path,
        expected_blake3: Option<&str>,
        prog_tx: mpsc::UnboundedSender<TransferProgress>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<bool> {
        let (probe_tx, mut probe_rx) = mpsc::unbounded_channel();
        let agg_tx = prog_tx.clone();
        let probe_bridge = tokio::spawn(async move {
            while let Some(p) = probe_rx.recv().await {
                let _ = agg_tx.send(p);
            }
        });
        provider
            .download_file_cancellable(
                account_id,
                container_id,
                remote_ref,
                staged_part,
                probe_tx,
                cancel_rx,
            )
            .await?;
        let _ = probe_bridge.await;

        let staged_len = tokio::fs::metadata(staged_part).await?.len();
        if staged_len <= IDM_CHUNK_THRESHOLD_BYTES {
            if let Ok(bytes) = tokio::fs::read(staged_part).await {
                if let Ok(manifest) = serde_json::from_slice::<ChunkedManifest>(&bytes) {
                    if manifest.version == 1
                        && !manifest.parts.is_empty()
                        && expected_blake3
                            .map(|h| h == manifest.full_blake3)
                            .unwrap_or(true)
                    {
                        Self::assemble_idm_chunks(
                            provider,
                            account_id,
                            container_id,
                            transfer_id,
                            staging_dir,
                            staged_part,
                            manifest,
                            prog_tx,
                        )
                        .await?;
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    #[allow(clippy::too_many_arguments)]
    async fn assemble_idm_chunks(
        provider: Arc<dyn StorageProvider>,
        account_id: AccountId,
        container_id: &str,
        transfer_id: TransferId,
        staging_dir: &Path,
        staged_part: &Path,
        manifest: ChunkedManifest,
        prog_tx: mpsc::UnboundedSender<TransferProgress>,
    ) -> Result<()> {
        let work_dir = staging_dir.join(format!("idm_dl_{transfer_id}"));
        tokio::fs::create_dir_all(&work_dir).await?;
        let assembled_path = staging_dir.join(format!("{transfer_id}.idm"));
        {
            let file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .read(true)
                .write(true)
                .open(&assembled_path)?;
            file.set_len(manifest.total_bytes)?;
        }

        let total_bytes = manifest.total_bytes;
        let total_parts = manifest.parts.len();
        let chunk_progress: Arc<Vec<AtomicU64>> =
            Arc::new((0..total_parts).map(|_| AtomicU64::new(0)).collect());
        let sem = Arc::new(Semaphore::new(IDM_PARALLEL_STREAMS));
        let write_lock = Arc::new(std::sync::Mutex::new(()));
        let mut join_set: JoinSet<Result<()>> = JoinSet::new();

        for (slot, part) in manifest.parts.into_iter().enumerate() {
            let provider = Arc::clone(&provider);
            let container = container_id.to_string();
            let part_path = work_dir.join(format!("chunk_{:04}.part", part.index));
            let target_path = assembled_path.clone();
            let sem = Arc::clone(&sem);
            let progress_vec = Arc::clone(&chunk_progress);
            let agg_tx = prog_tx.clone();
            let wlock = Arc::clone(&write_lock);

            join_set.spawn(async move {
                let _permit = sem
                    .acquire()
                    .await
                    .map_err(|_| AllmountError::Transfer("download semaphore closed".into()))?;
                let part_ref = RemoteFileRef {
                    message_id: part.message_id,
                    file_id: part.file_id.clone(),
                    unique_id: part.unique_id.clone(),
                    size_bytes: part.size,
                    file_name: format!("part_{:04}", part.index),
                };

                let mut last_err = None;
                let mut ok = false;
                for attempt in 1..=MAX_CHUNK_ATTEMPTS {
                    let (local_tx, mut local_rx) = mpsc::unbounded_channel::<TransferProgress>();
                    let p_vec = Arc::clone(&progress_vec);
                    let p_agg = agg_tx.clone();
                    let p_len = part.size;
                    let bridge = tokio::spawn(async move {
                        while let Some(p) = local_rx.recv().await {
                            p_vec[slot].store(p.transferred_bytes.min(p_len), Ordering::Relaxed);
                            let sum: u64 = p_vec.iter().map(|a| a.load(Ordering::Relaxed)).sum();
                            let _ = p_agg.send(TransferProgress {
                                transferred_bytes: sum.min(total_bytes),
                                total_bytes,
                            });
                        }
                    });

                    let res = provider
                        .download_file(account_id, &container, &part_ref, &part_path, local_tx)
                        .await;
                    let _ = bridge.await;
                    if let Err(e) = res {
                        progress_vec[slot].store(0, Ordering::Relaxed);
                        last_err = Some(e);
                        if attempt < MAX_CHUNK_ATTEMPTS {
                            tokio::time::sleep(std::time::Duration::from_millis(
                                400 * attempt as u64,
                            ))
                            .await;
                        }
                        continue;
                    }

                    let actual_hash = Self::compute_blake3(&part_path).await?;
                    if actual_hash != part.blake3 {
                        progress_vec[slot].store(0, Ordering::Relaxed);
                        last_err = Some(AllmountError::IntegrityMismatch {
                            expected: part.blake3.clone(),
                            actual: actual_hash,
                        });
                        let _ = tokio::fs::remove_file(&part_path).await;
                        continue;
                    }
                    ok = true;
                    break;
                }

                if !ok {
                    return Err(last_err
                        .unwrap_or_else(|| AllmountError::Transfer("chunk download failed".into())));
                }

                let p_path = part_path.clone();
                let t_path = target_path.clone();
                let off = part.offset;
                tokio::task::spawn_blocking(move || write_chunk_at_offset(&p_path, &t_path, off, &wlock))
                    .await
                    .map_err(|e| AllmountError::Transfer(format!("chunk write task failed: {e}")))??;

                let _ = tokio::fs::remove_file(&part_path).await;
                progress_vec[slot].store(part.size, Ordering::Relaxed);
                let sum: u64 = progress_vec.iter().map(|a| a.load(Ordering::Relaxed)).sum();
                let _ = agg_tx.send(TransferProgress {
                    transferred_bytes: sum.min(total_bytes),
                    total_bytes,
                });
                Ok(())
            });
        }

        while let Some(joined) = join_set.join_next().await {
            joined
                .map_err(|e| AllmountError::Transfer(format!("download worker panicked: {e}")))??;
        }

        if staged_part.exists() {
            let _ = tokio::fs::remove_file(staged_part).await;
        }
        if tokio::fs::rename(&assembled_path, staged_part)
            .await
            .is_err()
        {
            tokio::fs::copy(&assembled_path, staged_part).await?;
            let _ = tokio::fs::remove_file(&assembled_path).await;
        }
        let _ = tokio::fs::remove_dir_all(&work_dir).await;
        Ok(())
    }

    pub async fn fetch_manifest_chunk_message_ids(
        provider: Arc<dyn StorageProvider>,
        account_id: AccountId,
        container_id: &str,
        remote_ref: &RemoteFileRef,
        staging_dir: &Path,
    ) -> Vec<i64> {
        let probe = staging_dir.join(format!("del_probe_{}.json", Uuid::new_v4()));
        let (tx, _rx) = mpsc::unbounded_channel();
        let ids = if provider
            .download_file(account_id, container_id, remote_ref, &probe, tx)
            .await
            .is_ok()
        {
            if let Ok(bytes) = tokio::fs::read(&probe).await {
                if let Ok(manifest) = serde_json::from_slice::<ChunkedManifest>(&bytes) {
                    manifest.parts.into_iter().map(|p| p.message_id).collect()
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let _ = tokio::fs::remove_file(&probe).await;
        ids
    }

    fn persist_and_emit(&self, record: &TransferRecord) {
        let db_err = self.db.upsert_transfer(record).err().map(|e| format!("db_err:{e}"));
        let _ = self
            .event_tx
            .send(AllmountEvent::TransferUpdated(record.clone()));
        if record.direction == TransferDirection::Upload {
            let event_type = match record.status {
                TransferStatus::Queued => "transfer_queued",
                TransferStatus::InProgress => "transfer_in_progress",
                TransferStatus::Paused => "transfer_paused",
                TransferStatus::Verifying => "transfer_verifying",
                TransferStatus::Completed => "transfer_completed",
                TransferStatus::Failed => "transfer_failed",
                TransferStatus::Cancelled => "transfer_cancelled",
            };
            let detail = db_err
                .as_deref()
                .or(record.error_message.as_deref());
            let seq = self.upload_seq_for(record.id);
            log_upload_record_diag(
                self.diagnostics_dir().as_deref(),
                &seq,
                record,
                event_type,
                detail,
            );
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

async fn slice_file_range(src: &Path, dst: &Path, offset: u64, size: u64) -> Result<String> {
    let mut reader = tokio::fs::File::open(src).await?;
    reader.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut writer = tokio::fs::File::create(dst).await?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut remaining = size;
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = reader.read(&mut buf[..to_read]).await?;
        if n == 0 {
            return Err(AllmountError::Transfer(
                "unexpected EOF while slicing IDM chunk".into(),
            ));
        }
        hasher.update(&buf[..n]);
        tokio::io::AsyncWriteExt::write_all(&mut writer, &buf[..n]).await?;
        remaining -= n as u64;
    }
    tokio::io::AsyncWriteExt::flush(&mut writer).await?;
    Ok(hasher.finalize().to_hex().to_string())
}

fn write_chunk_at_offset(
    part_path: &Path,
    target_path: &Path,
    offset: u64,
    lock: &std::sync::Mutex<()>,
) -> Result<()> {
    let mut src = std::fs::File::open(part_path)?;
    let _guard = lock
        .lock()
        .map_err(|_| AllmountError::Transfer("chunk assembly mutex poisoned".into()))?;
    let mut dst = std::fs::OpenOptions::new().write(true).open(target_path)?;
    std::io::Seek::seek(&mut dst, std::io::SeekFrom::Start(offset))?;
    let mut buf = [0u8; 256 * 1024];
    loop {
        let n = std::io::Read::read(&mut src, &mut buf)?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n])?;
    }
    dst.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use allmount_core::{ProviderKind, RemoteEntry};
    use async_trait::async_trait;
    use std::sync::atomic::AtomicI64;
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

    struct MockChunkProvider {
        next_id: AtomicI64,
        objects: tokio::sync::Mutex<HashMap<i64, Vec<u8>>>,
    }

    #[async_trait]
    impl StorageProvider for MockChunkProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Telegram
        }
        async fn is_account_connected(&self, _: AccountId) -> bool {
            true
        }
        async fn ensure_drive_container(&self, _: AccountId, _: &str, e: Option<&str>) -> Result<String> {
            Ok(e.unwrap_or("-1001").to_string())
        }
        async fn upload_file(
            &self,
            _: AccountId,
            _: &str,
            local_path: &Path,
            remote_file_name: &str,
            _: &str,
            progress_tx: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<RemoteFileRef> {
            let bytes = tokio::fs::read(local_path).await?;
            let len = bytes.len() as u64;
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            self.objects.lock().await.insert(id, bytes);
            let _ = progress_tx.send(TransferProgress {
                transferred_bytes: len,
                total_bytes: len,
            });
            Ok(RemoteFileRef {
                message_id: id,
                file_id: format!("f{id}"),
                unique_id: format!("u{id}"),
                size_bytes: len,
                file_name: remote_file_name.to_string(),
            })
        }
        async fn download_file(
            &self,
            _: AccountId,
            _: &str,
            remote_ref: &RemoteFileRef,
            destination_path: &Path,
            progress_tx: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<()> {
            let bytes = self
                .objects
                .lock()
                .await
                .get(&remote_ref.message_id)
                .cloned()
                .ok_or_else(|| AllmountError::NotFound("missing mock object".into()))?;
            tokio::fs::write(destination_path, &bytes).await?;
            let len = bytes.len() as u64;
            let _ = progress_tx.send(TransferProgress {
                transferred_bytes: len,
                total_bytes: len,
            });
            Ok(())
        }
        async fn delete_remote_file(&self, _: AccountId, _: &str, msg_id: i64) -> Result<()> {
            self.objects.lock().await.remove(&msg_id);
            Ok(())
        }
        async fn list_remote_entries(&self, _: AccountId, _: &str) -> Result<Vec<RemoteEntry>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn idm_chunked_upload_and_download_roundtrip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_idm_test_{nanos}"));
        let staging = root.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let db = Database::open_in_memory().unwrap();
        let (tx, _) = broadcast::channel(64);
        let engine = TransferEngine::new(db, tx, 2);
        let provider = Arc::new(MockChunkProvider {
            next_id: AtomicI64::new(1),
            objects: tokio::sync::Mutex::new(HashMap::new()),
        });

        // 5 MiB payload with 1 MiB threshold => 6 concurrent IDM chunks + 1 manifest = 7 remote objects
        let payload: Vec<u8> = (0..(5 * 1024 * 1024 + 123))
            .map(|i| ((i * 31) % 251) as u8)
            .collect();
        let src = root.join("large_video.bin");
        tokio::fs::write(&src, &payload).await.unwrap();

        let (remote_ref, hash) = engine
            .execute_upload_with_threshold(
                provider.clone(),
                AccountId::new(),
                DriveId::new(),
                None,
                "-1001",
                &staging,
                &src,
                "large_video.bin",
                "/Videos/large_video.bin",
                1024 * 1024,
            )
            .await
            .unwrap();

        assert_eq!(provider.objects.lock().await.len(), 7);
        assert_eq!(remote_ref.size_bytes, payload.len() as u64);

        let dst = root.join("restored_video.bin");
        engine
            .execute_download(
                provider,
                AccountId::new(),
                DriveId::new(),
                None,
                "-1001",
                &remote_ref,
                &staging,
                &dst,
                Some(&hash),
            )
            .await
            .unwrap();

        assert_eq!(tokio::fs::read(&dst).await.unwrap(), payload);
        let _ = std::fs::remove_dir_all(&root);
    }

    enum LifecycleMode {
        SuccessWithOutOfOrderProgress,
        RemoteFailure,
        CancelMidFlight,
    }

    struct LifecycleTestProvider {
        mode: LifecycleMode,
    }

    #[async_trait]
    impl StorageProvider for LifecycleTestProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Telegram
        }
        async fn is_account_connected(&self, _: AccountId) -> bool {
            true
        }
        async fn ensure_drive_container(&self, _: AccountId, _: &str, e: Option<&str>) -> Result<String> {
            Ok(e.unwrap_or("-1001").to_string())
        }
        async fn upload_file(
            &self,
            _: AccountId,
            _: &str,
            local_path: &Path,
            remote_file_name: &str,
            _: &str,
            progress_tx: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<RemoteFileRef> {
            let len = tokio::fs::metadata(local_path).await?.len();
            match self.mode {
                LifecycleMode::SuccessWithOutOfOrderProgress => {
                    let _ = progress_tx.send(TransferProgress {
                        transferred_bytes: len / 2,
                        total_bytes: len,
                    });
                    // Stale/out-of-order smaller progress must never regress.
                    let _ = progress_tx.send(TransferProgress {
                        transferred_bytes: len / 4,
                        total_bytes: len,
                    });
                    tokio::time::sleep(std::time::Duration::from_millis(95)).await;
                    let _ = progress_tx.send(TransferProgress {
                        transferred_bytes: len,
                        total_bytes: len,
                    });
                    Ok(RemoteFileRef {
                        message_id: 42,
                        file_id: "remote_42".into(),
                        unique_id: "uniq_42".into(),
                        size_bytes: len,
                        file_name: remote_file_name.to_string(),
                    })
                }
                LifecycleMode::RemoteFailure => {
                    let _ = progress_tx.send(TransferProgress {
                        transferred_bytes: len / 3,
                        total_bytes: len,
                    });
                    Err(AllmountError::Provider("simulated network drop".into()))
                }
                LifecycleMode::CancelMidFlight => {
                    let _ = progress_tx.send(TransferProgress {
                        transferred_bytes: len / 5,
                        total_bytes: len,
                    });
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    unreachable!()
                }
            }
        }
        async fn download_file(
            &self,
            _: AccountId,
            _: &str,
            _: &RemoteFileRef,
            _: &Path,
            _: mpsc::UnboundedSender<TransferProgress>,
        ) -> Result<()> {
            Ok(())
        }
        async fn delete_remote_file(&self, _: AccountId, _: &str, _: i64) -> Result<()> {
            Ok(())
        }
        async fn list_remote_entries(&self, _: AccountId, _: &str) -> Result<Vec<RemoteEntry>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn upload_lifecycle_emits_verifying_then_completed_atomically() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_lc_ok_{nanos}"));
        let staging = root.join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let src = root.join("doc.bin");
        let payload = vec![9u8; 64 * 1024];
        tokio::fs::write(&src, &payload).await.unwrap();

        let db = Database::open_in_memory().unwrap();
        let acc = allmount_core::AccountRecord {
            id: AccountId::new(),
            provider: ProviderKind::Telegram,
            display_name: "Test".into(),
            username: None,
            phone_masked: None,
            telegram_user_id: Some(1),
            session_dir: root.join("acc"),
            status: allmount_core::AccountStatus::Connected,
            created_at: Utc::now(),
            last_connected_at: None,
        };
        db.upsert_account(&acc).unwrap();
        let drive = allmount_core::DriveRecord {
            id: DriveId::new(),
            name: "LC_DRIVE".into(),
            provider: ProviderKind::Telegram,
            account_id: acc.id,
            remote_container_id: "-1001".into(),
            mount_config: allmount_core::MountConfig::default(),
            status: allmount_core::DriveStatus::Disconnected,
            status_message: None,
            created_at: Utc::now(),
            last_activity_at: None,
        };
        db.upsert_drive(&drive).unwrap();
        let (tx, mut rx) = broadcast::channel(64);
        let engine = TransferEngine::new(db.clone(), tx, 2);
        let provider = Arc::new(LifecycleTestProvider {
            mode: LifecycleMode::SuccessWithOutOfOrderProgress,
        });

        let (rref, _) = engine
            .execute_upload(
                provider,
                acc.id,
                drive.id,
                None,
                "-1001",
                &staging,
                &src,
                "doc.bin",
                "/doc.bin",
            )
            .await
            .unwrap();
        assert_eq!(rref.message_id, 42);

        let mut statuses = Vec::new();
        let mut max_seen = 0u64;
        while let Ok(ev) = rx.try_recv() {
            if let AllmountEvent::TransferUpdated(rec) = ev {
                assert!(
                    rec.transferred_bytes >= max_seen,
                    "progress regressed from {max_seen} to {}",
                    rec.transferred_bytes
                );
                max_seen = rec.transferred_bytes;
                statuses.push((rec.status, rec.transferred_bytes, rec.total_bytes, rec.speed_bytes_per_sec));
            }
        }
        assert_eq!(statuses.first().unwrap().0, TransferStatus::Queued);
        assert!(statuses.iter().any(|s| s.0 == TransferStatus::InProgress));
        assert!(statuses.iter().any(|s| s.0 == TransferStatus::Verifying));
        let last = statuses.last().unwrap();
        assert_eq!(last.0, TransferStatus::Completed);
        assert_eq!(last.1, payload.len() as u64);
        assert_eq!(last.2, payload.len() as u64);
        assert_eq!(last.3, 0);

        let saved = db.list_transfers(10).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].status, TransferStatus::Completed);
        assert_eq!(saved[0].transferred_bytes, payload.len() as u64);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn upload_failure_emits_failed_state_without_completed() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_lc_fail_{nanos}"));
        let staging = root.join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let src = root.join("bad.bin");
        tokio::fs::write(&src, b"fail payload").await.unwrap();

        let db = Database::open_in_memory().unwrap();
        let (tx, mut rx) = broadcast::channel(64);
        let engine = TransferEngine::new(db.clone(), tx, 2);
        let provider = Arc::new(LifecycleTestProvider {
            mode: LifecycleMode::RemoteFailure,
        });

        let err = engine
            .execute_upload(
                provider,
                AccountId::new(),
                DriveId::new(),
                None,
                "-1001",
                &staging,
                &src,
                "bad.bin",
                "/bad.bin",
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("simulated network drop"));

        let mut saw_completed = false;
        let mut last_status = None;
        while let Ok(ev) = rx.try_recv() {
            if let AllmountEvent::TransferUpdated(rec) = ev {
                if rec.status == TransferStatus::Completed {
                    saw_completed = true;
                }
                last_status = Some(rec.status);
            }
        }
        assert!(!saw_completed);
        assert_eq!(last_status, Some(TransferStatus::Failed));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn upload_cancellation_emits_removed_and_never_completes() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_lc_cancel_{nanos}"));
        let staging = root.join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let src = root.join("cancel.bin");
        tokio::fs::write(&src, b"cancel payload").await.unwrap();

        let db = Database::open_in_memory().unwrap();
        let acc = allmount_core::AccountRecord {
            id: AccountId::new(),
            provider: ProviderKind::Telegram,
            display_name: "Test".into(),
            username: None,
            phone_masked: None,
            telegram_user_id: Some(1),
            session_dir: root.join("acc"),
            status: allmount_core::AccountStatus::Connected,
            created_at: Utc::now(),
            last_connected_at: None,
        };
        db.upsert_account(&acc).unwrap();
        let drive = allmount_core::DriveRecord {
            id: DriveId::new(),
            name: "LC_CANCEL".into(),
            provider: ProviderKind::Telegram,
            account_id: acc.id,
            remote_container_id: "-1001".into(),
            mount_config: allmount_core::MountConfig::default(),
            status: allmount_core::DriveStatus::Disconnected,
            status_message: None,
            created_at: Utc::now(),
            last_activity_at: None,
        };
        db.upsert_drive(&drive).unwrap();
        let (tx, mut rx) = broadcast::channel(64);
        let engine = Arc::new(TransferEngine::new(db.clone(), tx, 2));
        let provider = Arc::new(LifecycleTestProvider {
            mode: LifecycleMode::CancelMidFlight,
        });

        let eng_clone = Arc::clone(&engine);
        let src_c = src.clone();
        let staging_c = staging.clone();
        let acc_id = acc.id;
        let drive_id = drive.id;
        let handle = tokio::spawn(async move {
            eng_clone
                .execute_upload(
                    provider,
                    acc_id,
                    drive_id,
                    None,
                    "-1001",
                    &staging_c,
                    &src_c,
                    "cancel.bin",
                    "/cancel.bin",
                )
                .await
        });

        let mut transfer_id = None;
        for _ in 0..30 {
            if let Ok(list) = engine.list_transfers(10) {
                if let Some(t) = list.first() {
                    transfer_id = Some(t.id);
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let tid = transfer_id.expect("transfer should be queued");
        engine.cancel_transfer(tid).await.unwrap();

        let res = handle.await.unwrap();
        assert!(matches!(res, Err(AllmountError::Cancelled)));

        let mut saw_completed = false;
        let mut saw_removed = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AllmountEvent::TransferUpdated(rec) if rec.status == TransferStatus::Completed => {
                    saw_completed = true;
                }
                AllmountEvent::TransferRemoved { transfer_id } if transfer_id == tid => {
                    saw_removed = true;
                }
                _ => {}
            }
        }
        assert!(!saw_completed);
        assert!(saw_removed);
        assert!(engine.list_transfers(10).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn late_or_out_of_order_progress_does_not_overwrite_completed_state() {
        let db = Database::open_in_memory().unwrap();
        let (tx, mut rx) = broadcast::channel(64);
        let now = Utc::now();
        let rec = TransferRecord {
            id: TransferId::new(),
            drive_id: DriveId::new(),
            node_id: None,
            file_name: "done.bin".into(),
            direction: TransferDirection::Upload,
            total_bytes: 1000,
            transferred_bytes: 1000,
            speed_bytes_per_sec: 0,
            status: TransferStatus::Completed,
            error_message: None,
            local_path: PathBuf::from("/done.bin"),
            blake3_hash: None,
            created_at: now,
            updated_at: now,
        };
        let rec_shared = Arc::new(Mutex::new(rec.clone()));
        let (prog_tx, prog_rx) = mpsc::unbounded_channel();
        let task = spawn_progress_forwarder(
            Arc::clone(&rec_shared),
            db.clone(),
            tx.clone(),
            Instant::now(),
            prog_rx,
            None,
            Arc::new(AtomicU64::new(0)),
        );
        // Simulate a late progress tick arriving after Completed was already set.
        prog_tx
            .send(TransferProgress {
                transferred_bytes: 400,
                total_bytes: 1200,
            })
            .unwrap();
        drop(prog_tx);
        task.await.unwrap();

        let locked = rec_shared.lock().await;
        assert_eq!(locked.status, TransferStatus::Completed);
        assert_eq!(locked.transferred_bytes, 1000);
        assert_eq!(locked.total_bytes, 1000);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn small_concurrent_and_unknown_size_uploads_emit_diagnostics_and_complete() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_diag_suite_{nanos}"));
        let staging = root.join("staging");
        let logs_dir = root.join("logs");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::create_dir_all(&logs_dir).unwrap();

        let db = Database::open_in_memory().unwrap();
        let acc = allmount_core::AccountRecord {
            id: AccountId::new(),
            provider: ProviderKind::Telegram,
            display_name: "Test".into(),
            username: None,
            phone_masked: None,
            telegram_user_id: Some(1),
            session_dir: root.join("acc"),
            status: allmount_core::AccountStatus::Connected,
            created_at: Utc::now(),
            last_connected_at: None,
        };
        db.upsert_account(&acc).unwrap();
        let drive = allmount_core::DriveRecord {
            id: DriveId::new(),
            name: "DIAG".into(),
            provider: ProviderKind::Telegram,
            account_id: acc.id,
            remote_container_id: "-1001".into(),
            mount_config: allmount_core::MountConfig::default(),
            status: allmount_core::DriveStatus::Disconnected,
            status_message: None,
            created_at: Utc::now(),
            last_activity_at: None,
        };
        db.upsert_drive(&drive).unwrap();

        let (tx, _rx) = broadcast::channel(128);
        let engine = Arc::new(TransferEngine::new(db.clone(), tx.clone(), 4));
        engine.set_diagnostics_dir(logs_dir.clone());

        let provider = Arc::new(LifecycleTestProvider {
            mode: LifecycleMode::SuccessWithOutOfOrderProgress,
        });

        // 1. Multiple simultaneous small uploads
        let mut set = JoinSet::new();
        for idx in 0..4 {
            let eng = Arc::clone(&engine);
            let prov = Arc::clone(&provider);
            let src = root.join(format!("small_{idx}.bin"));
            tokio::fs::write(&src, vec![(idx + 1) as u8; 256]).await.unwrap();
            let stg = staging.clone();
            let acc_id = acc.id;
            let drive_id = drive.id;
            set.spawn(async move {
                eng.execute_upload(
                    prov,
                    acc_id,
                    drive_id,
                    None,
                    "-1001",
                    &stg,
                    &src,
                    &format!("small_{idx}.bin"),
                    &format!("/small_{idx}.bin"),
                )
                .await
            });
        }
        while let Some(joined) = set.join_next().await {
            joined.unwrap().unwrap();
        }

        // Verify all 4 transfers completed cleanly and diagnostics JSONL has monotonic seqs per transfer.
        let list = engine.list_transfers(20).unwrap();
        assert_eq!(list.len(), 4);
        assert!(list.iter().all(|t| t.status == TransferStatus::Completed && t.transferred_bytes == 256));

        let raw_diag = std::fs::read_to_string(logs_dir.join("upload_diagnostics.jsonl")).unwrap();
        let entries: Vec<UploadDiagEntry> = raw_diag
            .lines()
            .map(|l| serde_json::from_str::<UploadDiagEntry>(l).unwrap())
            .collect();
        for tid in list.iter().map(|t| t.id.to_string()) {
            let per_tx: Vec<&UploadDiagEntry> =
                entries.iter().filter(|e| e.transfer_id == tid).collect();
            assert!(per_tx.len() >= 4, "expected queued/in_progress/verifying/completed logs");
            let mut prev_seq = 0;
            for e in &per_tx {
                assert!(e.seq > prev_seq);
                prev_seq = e.seq;
            }
            let last = per_tx.last().unwrap();
            assert_eq!(last.status, "completed");
            assert_eq!(last.percentage, Some(100.0));
        }

        // 2. Upload progress forwarding when total_bytes is initially unknown (0)
        let unknown_tid = TransferId::new();
        let now = Utc::now();
        let unknown_rec = Arc::new(Mutex::new(TransferRecord {
            id: unknown_tid,
            drive_id: drive.id,
            node_id: None,
            file_name: "stream.bin".into(),
            direction: TransferDirection::Upload,
            total_bytes: 0,
            transferred_bytes: 0,
            speed_bytes_per_sec: 0,
            status: TransferStatus::InProgress,
            error_message: None,
            local_path: PathBuf::from("/stream.bin"),
            blake3_hash: None,
            created_at: now,
            updated_at: now,
        }));
        let (utx, urx) = mpsc::unbounded_channel();
        let ftask = spawn_progress_forwarder(
            Arc::clone(&unknown_rec),
            db.clone(),
            tx.clone(),
            Instant::now(),
            urx,
            Some(logs_dir.clone()),
            engine.upload_seq_for(unknown_tid),
        );
        utx.send(TransferProgress {
            transferred_bytes: 4096,
            total_bytes: 0,
        })
        .unwrap();
        drop(utx);
        ftask.await.unwrap();
        let u_locked = unknown_rec.lock().await;
        assert_eq!(u_locked.transferred_bytes, 4096);
        assert_eq!(u_locked.total_bytes, 0);
        assert_eq!(
            calculate_transfer_percentage(
                u_locked.transferred_bytes,
                u_locked.total_bytes,
                u_locked.status
            ),
            None
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
