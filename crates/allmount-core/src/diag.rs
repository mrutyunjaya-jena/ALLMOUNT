use crate::TransferStatus;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

const MAX_DIAG_LOG_BYTES: u64 = 5 * 1024 * 1024;
static DIAG_FILE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadDiagEntry {
    pub transfer_id: String,
    pub seq: u64,
    pub event_type: String,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub percentage: Option<f64>,
    pub status: String,
    pub timestamp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Calculates a non-misleading percentage for transfer diagnostics (`None` when total size is unknown).
pub fn calculate_transfer_percentage(
    transferred_bytes: u64,
    total_bytes: u64,
    status: TransferStatus,
) -> Option<f64> {
    if status == TransferStatus::Completed {
        return Some(100.0);
    }
    if total_bytes == 0 {
        return None;
    }
    let raw = (transferred_bytes as f64 / total_bytes as f64) * 100.0;
    Some(((raw.min(99.99) * 100.0).round()) / 100.0)
}

pub fn transfer_status_label(status: TransferStatus) -> &'static str {
    match status {
        TransferStatus::Queued => "queued",
        TransferStatus::InProgress => "in_progress",
        TransferStatus::Paused => "paused",
        TransferStatus::Verifying => "verifying",
        TransferStatus::Completed => "completed",
        TransferStatus::Failed => "failed",
        TransferStatus::Cancelled => "cancelled",
    }
}

/// Emits a structured tracing log and optionally appends a JSONL line to `<logs_dir>/upload_diagnostics.jsonl`.
pub fn record_upload_diag(logs_dir: Option<&Path>, entry: &UploadDiagEntry) {
    tracing::info!(
        target: "allmount::upload_diag",
        transfer_id = %entry.transfer_id,
        seq = entry.seq,
        event_type = %entry.event_type,
        transferred_bytes = entry.transferred_bytes,
        total_bytes = entry.total_bytes,
        percentage = ?entry.percentage,
        status = %entry.status,
        timestamp = %entry.timestamp,
        layer = entry.layer.as_deref().unwrap_or("backend"),
        detail = entry.detail.as_deref().unwrap_or(""),
        "upload_diag"
    );

    let Some(dir) = logs_dir else {
        return;
    };
    let lock = DIAG_FILE_LOCK.get_or_init(|| Mutex::new(()));
    let Ok(_guard) = lock.lock() else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let log_path = dir.join("upload_diagnostics.jsonl");
    if let Ok(meta) = std::fs::metadata(&log_path) {
        if meta.len() >= MAX_DIAG_LOG_BYTES {
            let rotated = dir.join("upload_diagnostics.prev.jsonl");
            let _ = std::fs::remove_file(&rotated);
            let _ = std::fs::rename(&log_path, &rotated);
        }
    }
    if let Ok(line) = serde_json::to_string(entry) {
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = writeln!(file, "{line}");
        }
    }
}
