use allmount_core::{AllmountError, Result};
use rusqlite::Connection;

pub const SCHEMA_SQL: &str = r#"
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;

CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS accounts (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    display_name TEXT NOT NULL,
    username TEXT,
    phone_masked TEXT,
    telegram_user_id INTEGER,
    session_dir TEXT NOT NULL,
    last_status_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    last_connected_at TEXT
);

CREATE TABLE IF NOT EXISTS drives (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    provider TEXT NOT NULL,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE RESTRICT,
    remote_container_id TEXT NOT NULL,
    windows_drive_letter TEXT,
    linux_mount_point TEXT,
    macos_mount_name TEXT,
    android_display_name TEXT,
    status TEXT NOT NULL,
    status_message TEXT,
    created_at TEXT NOT NULL,
    last_activity_at TEXT
);

CREATE TABLE IF NOT EXISTS nodes (
    id TEXT PRIMARY KEY,
    drive_id TEXT NOT NULL REFERENCES drives(id) ON DELETE CASCADE,
    parent_id TEXT REFERENCES nodes(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('folder', 'file')),
    size_bytes INTEGER NOT NULL DEFAULT 0,
    blake3_hash TEXT,
    mime_type TEXT,
    remote_message_id INTEGER,
    remote_file_id TEXT,
    remote_unique_id TEXT,
    remote_container_id TEXT,
    is_synced INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    modified_at TEXT NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_nodes_unique_root_name
    ON nodes(drive_id, name) WHERE parent_id IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_nodes_unique_child_name
    ON nodes(drive_id, parent_id, name) WHERE parent_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_nodes_drive_parent
    ON nodes(drive_id, parent_id);

CREATE TABLE IF NOT EXISTS transfers (
    id TEXT PRIMARY KEY,
    drive_id TEXT NOT NULL REFERENCES drives(id) ON DELETE CASCADE,
    node_id TEXT REFERENCES nodes(id) ON DELETE SET NULL,
    file_name TEXT NOT NULL,
    direction TEXT NOT NULL,
    total_bytes INTEGER NOT NULL,
    transferred_bytes INTEGER NOT NULL,
    speed_bytes_per_sec INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL,
    error_message TEXT,
    local_path TEXT NOT NULL,
    blake3_hash TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS activity_logs (
    id TEXT PRIMARY KEY,
    drive_id TEXT,
    account_id TEXT,
    category TEXT NOT NULL,
    message TEXT NOT NULL,
    level TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_activity_created_at
    ON activity_logs(created_at DESC);

CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;

pub fn apply_migrations(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA_SQL)
        .map_err(|e| AllmountError::Database(format!("failed to initialize schema: {e}")))?;
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
        [&now],
    )
    .map_err(|e| AllmountError::Database(format!("failed to record migration: {e}")))?;

    // Migration v2: ensure nodes.remote_container_id exists for existing databases.
    let mut stmt = conn
        .prepare("PRAGMA table_info(nodes)")
        .map_err(|e| AllmountError::Database(format!("failed to inspect nodes schema: {e}")))?;
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| AllmountError::Database(e.to_string()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| AllmountError::Database(e.to_string()))?;
    if !cols.iter().any(|c| c == "remote_container_id") {
        conn.execute("ALTER TABLE nodes ADD COLUMN remote_container_id TEXT", [])
            .map_err(|e| {
                AllmountError::Database(format!("failed to add nodes.remote_container_id: {e}"))
            })?;
    }
    conn.execute(
        "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (2, ?1)",
        [&now],
    )
    .map_err(|e| AllmountError::Database(format!("failed to record migration v2: {e}")))?;

    // Migration v3: raise legacy default max_concurrent_transfers (3) to 8 once for existing installs.
    let v3_done: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version = 3",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if v3_done == 0 {
        if let Ok(json_str) = conn.query_row(
            "SELECT value_json FROM app_settings WHERE key = 'app_settings'",
            [],
            |r| r.get::<_, String>(0),
        ) {
            if let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&json_str) {
                if val.get("max_concurrent_transfers").and_then(|v| v.as_u64()) == Some(3) {
                    val["max_concurrent_transfers"] = serde_json::json!(8);
                    let _ = conn.execute(
                        "UPDATE app_settings SET value_json = ?1, updated_at = ?2 WHERE key = 'app_settings'",
                        rusqlite::params![val.to_string(), &now],
                    );
                }
            }
        }
        let _ = conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (3, ?1)",
            [&now],
        );
    }
    Ok(())
}
