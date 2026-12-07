use crate::schema::apply_migrations;
use allmount_core::{
    AccountId, AccountRecord, AccountStatus, ActivityEntry, ActivityLevel, AllmountError,
    AppSettings, DriveId, DriveRecord, DriveStatus, MountConfig, NodeId, NodeKind, ProviderKind,
    Result, TransferDirection, TransferId, TransferRecord, TransferStatus, VfsNode,
};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .map_err(|e| AllmountError::Database(format!("failed to open sqlite: {e}")))?;
        conn.busy_timeout(std::time::Duration::from_secs(10))
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        apply_migrations(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()
            .map_err(|e| AllmountError::Database(format!("failed to open memory sqlite: {e}")))?;
        apply_migrations(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| AllmountError::Database("database mutex poisoned".into()))
    }

    // ---- Accounts ----

    pub fn upsert_account(&self, account: &AccountRecord) -> Result<()> {
        let conn = self.lock()?;
        let status_json = serde_json::to_string(&account.status)
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        conn.execute(
            r#"
            INSERT INTO accounts (
                id, provider, display_name, username, phone_masked,
                telegram_user_id, session_dir, last_status_json, created_at, last_connected_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(id) DO UPDATE SET
                display_name = excluded.display_name,
                username = excluded.username,
                phone_masked = excluded.phone_masked,
                telegram_user_id = excluded.telegram_user_id,
                session_dir = excluded.session_dir,
                last_status_json = excluded.last_status_json,
                last_connected_at = excluded.last_connected_at
            "#,
            params![
                account.id.to_string(),
                account.provider.to_string(),
                account.display_name,
                account.username,
                account.phone_masked,
                account.telegram_user_id,
                account.session_dir.to_string_lossy().to_string(),
                status_json,
                account.created_at.to_rfc3339(),
                account.last_connected_at.map(|d| d.to_rfc3339()),
            ],
        )
        .map_err(|e| AllmountError::Database(format!("upsert_account failed: {e}")))?;
        Ok(())
    }

    pub fn list_accounts(&self) -> Result<Vec<AccountRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT id, provider, display_name, username, phone_masked, telegram_user_id, session_dir, last_status_json, created_at, last_connected_at FROM accounts ORDER BY created_at ASC")
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], row_to_account)
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn get_account(&self, id: AccountId) -> Result<Option<AccountRecord>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, provider, display_name, username, phone_masked, telegram_user_id, session_dir, last_status_json, created_at, last_connected_at FROM accounts WHERE id = ?1",
            [id.to_string()],
            row_to_account,
        )
        .optional()
        .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn find_account_by_telegram_user_id(
        &self,
        telegram_user_id: i64,
    ) -> Result<Option<AccountRecord>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, provider, display_name, username, phone_masked, telegram_user_id, session_dir, last_status_json, created_at, last_connected_at FROM accounts WHERE telegram_user_id = ?1 ORDER BY created_at ASC LIMIT 1",
            [telegram_user_id],
            row_to_account,
        )
        .optional()
        .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn delete_account(&self, id: AccountId) -> Result<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM drives WHERE account_id = ?1", [id.to_string()])
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        conn.execute("DELETE FROM accounts WHERE id = ?1", [id.to_string()])
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_unauthenticated_accounts(&self) -> Result<usize> {
        let conn = self.lock()?;
        // Remove unauthenticated phantom rows that have no drives referencing them.
        let count = conn
            .execute(
                "DELETE FROM accounts WHERE telegram_user_id IS NULL AND id NOT IN (SELECT account_id FROM drives)",
                [],
            )
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(count)
    }

    pub fn list_drives_for_account(&self, account_id: AccountId) -> Result<Vec<DriveRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT id, name, provider, account_id, remote_container_id, windows_drive_letter, linux_mount_point, macos_mount_name, android_display_name, status, status_message, created_at, last_activity_at FROM drives WHERE account_id = ?1 ORDER BY created_at ASC")
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([account_id.to_string()], row_to_drive)
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| AllmountError::Database(e.to_string()))
    }

    // ---- Drives ----

    pub fn upsert_drive(&self, drive: &DriveRecord) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            r#"
            INSERT INTO drives (
                id, name, provider, account_id, remote_container_id,
                windows_drive_letter, linux_mount_point, macos_mount_name, android_display_name,
                status, status_message, created_at, last_activity_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                account_id = excluded.account_id,
                remote_container_id = excluded.remote_container_id,
                windows_drive_letter = excluded.windows_drive_letter,
                linux_mount_point = excluded.linux_mount_point,
                macos_mount_name = excluded.macos_mount_name,
                android_display_name = excluded.android_display_name,
                status = excluded.status,
                status_message = excluded.status_message,
                last_activity_at = excluded.last_activity_at
            "#,
            params![
                drive.id.to_string(),
                drive.name,
                drive.provider.to_string(),
                drive.account_id.to_string(),
                drive.remote_container_id,
                drive.mount_config.windows_drive_letter.map(|c| c.to_string()),
                drive
                    .mount_config
                    .linux_mount_point
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string()),
                drive.mount_config.macos_mount_name,
                drive.mount_config.android_display_name,
                drive_status_to_str(drive.status),
                drive.status_message,
                drive.created_at.to_rfc3339(),
                drive.last_activity_at.map(|d| d.to_rfc3339()),
            ],
        )
        .map_err(|e| AllmountError::Database(format!("upsert_drive failed: {e}")))?;
        Ok(())
    }

    pub fn list_drives(&self) -> Result<Vec<DriveRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT id, name, provider, account_id, remote_container_id, windows_drive_letter, linux_mount_point, macos_mount_name, android_display_name, status, status_message, created_at, last_activity_at FROM drives ORDER BY created_at ASC")
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], row_to_drive)
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn get_drive(&self, id: DriveId) -> Result<Option<DriveRecord>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, name, provider, account_id, remote_container_id, windows_drive_letter, linux_mount_point, macos_mount_name, android_display_name, status, status_message, created_at, last_activity_at FROM drives WHERE id = ?1",
            [id.to_string()],
            row_to_drive,
        )
        .optional()
        .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn delete_drive(&self, id: DriveId) -> Result<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM drives WHERE id = ?1", [id.to_string()])
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(())
    }

    // ---- VFS Nodes ----

    pub fn upsert_node(&self, node: &VfsNode) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            r#"
            INSERT INTO nodes (
                id, drive_id, parent_id, name, kind, size_bytes, blake3_hash, mime_type,
                remote_message_id, remote_file_id, remote_unique_id, remote_container_id, is_synced, created_at, modified_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
            ON CONFLICT(id) DO UPDATE SET
                parent_id = excluded.parent_id,
                name = excluded.name,
                size_bytes = excluded.size_bytes,
                blake3_hash = excluded.blake3_hash,
                mime_type = excluded.mime_type,
                remote_message_id = excluded.remote_message_id,
                remote_file_id = excluded.remote_file_id,
                remote_unique_id = excluded.remote_unique_id,
                remote_container_id = excluded.remote_container_id,
                is_synced = excluded.is_synced,
                modified_at = excluded.modified_at
            "#,
            params![
                node.id.to_string(),
                node.drive_id.to_string(),
                node.parent_id.map(|id| id.to_string()),
                node.name,
                node_kind_to_str(node.kind),
                i64::try_from(node.size_bytes).unwrap_or(i64::MAX),
                node.blake3_hash,
                node.mime_type,
                node.remote_message_id,
                node.remote_file_id,
                node.remote_unique_id,
                node.remote_container_id,
                if node.is_synced { 1i32 } else { 0i32 },
                node.created_at.to_rfc3339(),
                node.modified_at.to_rfc3339(),
            ],
        )
        .map_err(|e| AllmountError::Database(format!("upsert_node failed: {e}")))?;
        Ok(())
    }

    pub fn get_node(&self, id: NodeId) -> Result<Option<VfsNode>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, drive_id, parent_id, name, kind, size_bytes, blake3_hash, mime_type, remote_message_id, remote_file_id, remote_unique_id, remote_container_id, is_synced, created_at, modified_at FROM nodes WHERE id = ?1",
            [id.to_string()],
            row_to_node,
        )
        .optional()
        .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn find_child_node(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
        name: &str,
    ) -> Result<Option<VfsNode>> {
        let conn = self.lock()?;
        match parent_id {
            Some(pid) => conn.query_row(
                "SELECT id, drive_id, parent_id, name, kind, size_bytes, blake3_hash, mime_type, remote_message_id, remote_file_id, remote_unique_id, remote_container_id, is_synced, created_at, modified_at FROM nodes WHERE drive_id = ?1 AND parent_id = ?2 AND LOWER(name) = LOWER(?3)",
                params![drive_id.to_string(), pid.to_string(), name],
                row_to_node,
            ),
            None => conn.query_row(
                "SELECT id, drive_id, parent_id, name, kind, size_bytes, blake3_hash, mime_type, remote_message_id, remote_file_id, remote_unique_id, remote_container_id, is_synced, created_at, modified_at FROM nodes WHERE drive_id = ?1 AND parent_id IS NULL AND LOWER(name) = LOWER(?2)",
                params![drive_id.to_string(), name],
                row_to_node,
            ),
        }
        .optional()
        .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn list_children(&self, drive_id: DriveId, parent_id: Option<NodeId>) -> Result<Vec<VfsNode>> {
        let conn = self.lock()?;
        let sql = if parent_id.is_some() {
            "SELECT id, drive_id, parent_id, name, kind, size_bytes, blake3_hash, mime_type, remote_message_id, remote_file_id, remote_unique_id, remote_container_id, is_synced, created_at, modified_at FROM nodes WHERE drive_id = ?1 AND parent_id = ?2 ORDER BY kind DESC, name COLLATE NOCASE ASC"
        } else {
            "SELECT id, drive_id, parent_id, name, kind, size_bytes, blake3_hash, mime_type, remote_message_id, remote_file_id, remote_unique_id, remote_container_id, is_synced, created_at, modified_at FROM nodes WHERE drive_id = ?1 AND parent_id IS NULL ORDER BY kind DESC, name COLLATE NOCASE ASC"
        };
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let rows = if let Some(pid) = parent_id {
            stmt.query_map(params![drive_id.to_string(), pid.to_string()], row_to_node)
        } else {
            stmt.query_map(params![drive_id.to_string()], row_to_node)
        }
        .map_err(|e| AllmountError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn sum_drive_bytes(&self, drive_id: DriveId) -> Result<u64> {
        let conn = self.lock()?;
        let total: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(size_bytes), 0) FROM nodes WHERE drive_id = ?1 AND kind = 'file'",
                [drive_id.to_string()],
                |r| r.get(0),
            )
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(u64::try_from(total).unwrap_or(0))
    }

    pub fn delete_node(&self, id: NodeId) -> Result<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM nodes WHERE id = ?1", [id.to_string()])
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn collect_subtree_remote_refs(&self, id: NodeId) -> Result<Vec<(Option<String>, i64)>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                r#"
                WITH RECURSIVE sub(id, kind, remote_container_id, remote_message_id) AS (
                    SELECT id, kind, remote_container_id, remote_message_id FROM nodes WHERE id = ?1
                    UNION ALL
                    SELECT n.id, n.kind, n.remote_container_id, n.remote_message_id FROM nodes n JOIN sub s ON n.parent_id = s.id
                )
                SELECT CASE WHEN kind = 'folder' THEN NULL ELSE remote_container_id END, remote_message_id
                FROM sub
                WHERE remote_message_id IS NOT NULL
                "#,
            )
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([id.to_string()], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn collect_subtree_folder_containers(&self, id: NodeId) -> Result<Vec<String>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                r#"
                WITH RECURSIVE sub(id, kind, remote_container_id) AS (
                    SELECT id, kind, remote_container_id FROM nodes WHERE id = ?1
                    UNION ALL
                    SELECT n.id, n.kind, n.remote_container_id FROM nodes n JOIN sub s ON n.parent_id = s.id
                )
                SELECT DISTINCT remote_container_id
                FROM sub
                WHERE kind = 'folder' AND remote_container_id IS NOT NULL AND remote_container_id != ''
                "#,
            )
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([id.to_string()], |r| r.get::<_, String>(0))
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| AllmountError::Database(e.to_string()))
    }

    pub fn collect_subtree_node_ids(&self, id: NodeId) -> Result<Vec<NodeId>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                r#"
                WITH RECURSIVE sub(id) AS (
                    SELECT id FROM nodes WHERE id = ?1
                    UNION ALL
                    SELECT n.id FROM nodes n JOIN sub s ON n.parent_id = s.id
                )
                SELECT id FROM sub
                "#,
            )
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([id.to_string()], |r| {
                let s: String = r.get(0)?;
                parse_uuid(&s, NodeId)
            })
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| AllmountError::Database(e.to_string()))
    }

    // ---- Transfers ----

    pub fn upsert_transfer(&self, transfer: &TransferRecord) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            r#"
            INSERT INTO transfers (
                id, drive_id, node_id, file_name, direction, total_bytes, transferred_bytes,
                speed_bytes_per_sec, status, error_message, local_path, blake3_hash, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
            ON CONFLICT(id) DO UPDATE SET
                node_id = excluded.node_id,
                total_bytes = excluded.total_bytes,
                transferred_bytes = excluded.transferred_bytes,
                speed_bytes_per_sec = excluded.speed_bytes_per_sec,
                status = excluded.status,
                error_message = excluded.error_message,
                blake3_hash = excluded.blake3_hash,
                updated_at = excluded.updated_at
            "#,
            params![
                transfer.id.to_string(),
                transfer.drive_id.to_string(),
                transfer.node_id.map(|id| id.to_string()),
                transfer.file_name,
                transfer_direction_to_str(transfer.direction),
                i64::try_from(transfer.total_bytes).unwrap_or(i64::MAX),
                i64::try_from(transfer.transferred_bytes).unwrap_or(i64::MAX),
                i64::try_from(transfer.speed_bytes_per_sec).unwrap_or(i64::MAX),
                transfer_status_to_str(transfer.status),
                transfer.error_message,
                transfer.local_path.to_string_lossy().to_string(),
                transfer.blake3_hash,
                transfer.created_at.to_rfc3339(),
                transfer.updated_at.to_rfc3339(),
            ],
        )
        .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn get_transfer(&self, id: TransferId) -> Result<Option<TransferRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT id, drive_id, node_id, file_name, direction, total_bytes, transferred_bytes, speed_bytes_per_sec, status, error_message, local_path, blake3_hash, created_at, updated_at FROM transfers WHERE id = ?1")
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let mut rows = stmt
            .query_map([id.to_string()], row_to_transfer)
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        match rows.next() {
            Some(r) => Ok(Some(r.map_err(|e| AllmountError::Database(e.to_string()))?)),
            None => Ok(None),
        }
    }

    pub fn delete_transfer(&self, id: TransferId) -> Result<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM transfers WHERE id = ?1", [id.to_string()])
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn clear_inactive_transfers(&self) -> Result<usize> {
        let conn = self.lock()?;
        let affected = conn
            .execute(
                "DELETE FROM transfers WHERE status IN ('completed', 'failed', 'cancelled')",
                [],
            )
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(affected)
    }

    pub fn mark_interrupted_transfers_cancelled(&self) -> Result<usize> {
        let conn = self.lock()?;
        let affected = conn
            .execute(
                "UPDATE transfers SET status = 'cancelled', speed_bytes_per_sec = 0, error_message = COALESCE(error_message, 'Interrupted when app closed'), updated_at = ?1 WHERE status IN ('queued', 'in_progress', 'verifying')",
                params![Utc::now().to_rfc3339()],
            )
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(affected)
    }

    pub fn list_transfers(&self, limit: usize) -> Result<Vec<TransferRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT id, drive_id, node_id, file_name, direction, total_bytes, transferred_bytes, speed_bytes_per_sec, status, error_message, local_path, blake3_hash, created_at, updated_at FROM transfers ORDER BY created_at DESC LIMIT ?1")
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([i64::try_from(limit).unwrap_or(200)], row_to_transfer)
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| AllmountError::Database(e.to_string()))
    }

    // ---- Activity ----

    pub fn insert_activity(&self, entry: &ActivityEntry) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO activity_logs (id, drive_id, account_id, category, message, level, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                entry.id.to_string(),
                entry.drive_id.map(|d| d.to_string()),
                entry.account_id.map(|a| a.to_string()),
                entry.category,
                entry.message,
                activity_level_to_str(entry.level),
                entry.created_at.to_rfc3339(),
            ],
        )
        .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn list_activity(&self, limit: usize) -> Result<Vec<ActivityEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT id, drive_id, account_id, category, message, level, created_at FROM activity_logs ORDER BY created_at DESC LIMIT ?1")
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([i64::try_from(limit).unwrap_or(200)], row_to_activity)
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| AllmountError::Database(e.to_string()))
    }

    // ---- Settings ----

    pub fn load_settings(&self) -> Result<AppSettings> {
        let conn = self.lock()?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = 'app_settings'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| AllmountError::Database(e.to_string()))?;
        match raw {
            Some(json) => serde_json::from_str(&json)
                .map_err(|e| AllmountError::Database(format!("corrupt app_settings: {e}"))),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        let conn = self.lock()?;
        let json =
            serde_json::to_string(settings).map_err(|e| AllmountError::Database(e.to_string()))?;
        conn.execute(
            "INSERT INTO app_settings (key, value_json, updated_at) VALUES ('app_settings', ?1, ?2) ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![json, Utc::now().to_rfc3339()],
        )
        .map_err(|e| AllmountError::Database(e.to_string()))?;
        Ok(())
    }
}

fn parse_dt(s: String) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

fn parse_uuid<T>(s: &str, f: impl FnOnce(Uuid) -> T) -> rusqlite::Result<T> {
    Uuid::parse_str(s)
        .map(f)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

fn row_to_account(row: &Row<'_>) -> rusqlite::Result<AccountRecord> {
    let id_str: String = row.get(0)?;
    let _provider_str: String = row.get(1)?;
    let status_json: String = row.get(7)?;
    let created_str: String = row.get(8)?;
    let last_conn_str: Option<String> = row.get(9)?;
    let status: AccountStatus =
        serde_json::from_str(&status_json).unwrap_or(AccountStatus::Disconnected);

    Ok(AccountRecord {
        id: parse_uuid(&id_str, AccountId)?,
        provider: ProviderKind::Telegram,
        display_name: row.get(2)?,
        username: row.get(3)?,
        phone_masked: row.get(4)?,
        telegram_user_id: row.get(5)?,
        session_dir: PathBuf::from(row.get::<_, String>(6)?),
        status,
        created_at: parse_dt(created_str)?,
        last_connected_at: last_conn_str.map(parse_dt).transpose()?,
    })
}

fn row_to_drive(row: &Row<'_>) -> rusqlite::Result<DriveRecord> {
    let id_str: String = row.get(0)?;
    let account_str: String = row.get(3)?;
    let win_letter: Option<String> = row.get(5)?;
    let linux_mp: Option<String> = row.get(6)?;
    let status_str: String = row.get(9)?;
    let created_str: String = row.get(11)?;
    let last_act_str: Option<String> = row.get(12)?;

    Ok(DriveRecord {
        id: parse_uuid(&id_str, DriveId)?,
        name: row.get(1)?,
        provider: ProviderKind::Telegram,
        account_id: parse_uuid(&account_str, AccountId)?,
        remote_container_id: row.get(4)?,
        mount_config: MountConfig {
            windows_drive_letter: win_letter.and_then(|s| s.chars().next()),
            linux_mount_point: linux_mp.map(PathBuf::from),
            macos_mount_name: row.get(7)?,
            android_display_name: row.get(8)?,
        },
        status: str_to_drive_status(&status_str),
        status_message: row.get(10)?,
        created_at: parse_dt(created_str)?,
        last_activity_at: last_act_str.map(parse_dt).transpose()?,
    })
}

fn row_to_node(row: &Row<'_>) -> rusqlite::Result<VfsNode> {
    let id_str: String = row.get(0)?;
    let drive_str: String = row.get(1)?;
    let parent_str: Option<String> = row.get(2)?;
    let kind_str: String = row.get(4)?;
    let size_i64: i64 = row.get(5)?;
    let synced_i32: i32 = row.get(12)?;
    let created_str: String = row.get(13)?;
    let modified_str: String = row.get(14)?;

    Ok(VfsNode {
        id: parse_uuid(&id_str, NodeId)?,
        drive_id: parse_uuid(&drive_str, DriveId)?,
        parent_id: parent_str.map(|s| parse_uuid(&s, NodeId)).transpose()?,
        name: row.get(3)?,
        kind: if kind_str == "folder" {
            NodeKind::Folder
        } else {
            NodeKind::File
        },
        size_bytes: u64::try_from(size_i64).unwrap_or(0),
        blake3_hash: row.get(6)?,
        mime_type: row.get(7)?,
        remote_message_id: row.get(8)?,
        remote_file_id: row.get(9)?,
        remote_unique_id: row.get(10)?,
        remote_container_id: row.get(11)?,
        is_synced: synced_i32 != 0,
        created_at: parse_dt(created_str)?,
        modified_at: parse_dt(modified_str)?,
    })
}

fn row_to_transfer(row: &Row<'_>) -> rusqlite::Result<TransferRecord> {
    let id_str: String = row.get(0)?;
    let drive_str: String = row.get(1)?;
    let node_str: Option<String> = row.get(2)?;
    let dir_str: String = row.get(4)?;
    let status_str: String = row.get(8)?;
    let created_str: String = row.get(12)?;
    let updated_str: String = row.get(13)?;

    Ok(TransferRecord {
        id: parse_uuid(&id_str, TransferId)?,
        drive_id: parse_uuid(&drive_str, DriveId)?,
        node_id: node_str.map(|s| parse_uuid(&s, NodeId)).transpose()?,
        file_name: row.get(3)?,
        direction: if dir_str == "upload" {
            TransferDirection::Upload
        } else {
            TransferDirection::Download
        },
        total_bytes: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
        transferred_bytes: u64::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
        speed_bytes_per_sec: u64::try_from(row.get::<_, i64>(7)?).unwrap_or(0),
        status: str_to_transfer_status(&status_str),
        error_message: row.get(9)?,
        local_path: PathBuf::from(row.get::<_, String>(10)?),
        blake3_hash: row.get(11)?,
        created_at: parse_dt(created_str)?,
        updated_at: parse_dt(updated_str)?,
    })
}

fn row_to_activity(row: &Row<'_>) -> rusqlite::Result<ActivityEntry> {
    let id_str: String = row.get(0)?;
    let drive_str: Option<String> = row.get(1)?;
    let acc_str: Option<String> = row.get(2)?;
    let level_str: String = row.get(5)?;
    let created_str: String = row.get(6)?;

    Ok(ActivityEntry {
        id: parse_uuid(&id_str, |u| u)?,
        drive_id: drive_str.map(|s| parse_uuid(&s, DriveId)).transpose()?,
        account_id: acc_str.map(|s| parse_uuid(&s, AccountId)).transpose()?,
        category: row.get(3)?,
        message: row.get(4)?,
        level: match level_str.as_str() {
            "warning" => ActivityLevel::Warning,
            "error" => ActivityLevel::Error,
            _ => ActivityLevel::Info,
        },
        created_at: parse_dt(created_str)?,
    })
}

fn drive_status_to_str(status: DriveStatus) -> &'static str {
    match status {
        DriveStatus::Disconnected => "disconnected",
        DriveStatus::Connecting => "connecting",
        DriveStatus::Mounted => "mounted",
        DriveStatus::Error => "error",
    }
}

fn str_to_drive_status(s: &str) -> DriveStatus {
    match s {
        "connecting" => DriveStatus::Connecting,
        "mounted" => DriveStatus::Mounted,
        "error" => DriveStatus::Error,
        _ => DriveStatus::Disconnected,
    }
}

fn node_kind_to_str(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Folder => "folder",
        NodeKind::File => "file",
    }
}

fn transfer_direction_to_str(dir: TransferDirection) -> &'static str {
    match dir {
        TransferDirection::Upload => "upload",
        TransferDirection::Download => "download",
    }
}

fn transfer_status_to_str(s: TransferStatus) -> &'static str {
    match s {
        TransferStatus::Queued => "queued",
        TransferStatus::InProgress => "in_progress",
        TransferStatus::Paused => "paused",
        TransferStatus::Verifying => "verifying",
        TransferStatus::Completed => "completed",
        TransferStatus::Failed => "failed",
        TransferStatus::Cancelled => "cancelled",
    }
}

fn str_to_transfer_status(s: &str) -> TransferStatus {
    match s {
        "in_progress" => TransferStatus::InProgress,
        "paused" => TransferStatus::Paused,
        "verifying" => TransferStatus::Verifying,
        "completed" => TransferStatus::Completed,
        "failed" => TransferStatus::Failed,
        "cancelled" => TransferStatus::Cancelled,
        _ => TransferStatus::Queued,
    }
}

fn activity_level_to_str(l: ActivityLevel) -> &'static str {
    match l {
        ActivityLevel::Info => "info",
        ActivityLevel::Warning => "warning",
        ActivityLevel::Error => "error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_drives_and_nodes_roundtrip() {
        let db = Database::open_in_memory().expect("open memory db");
        let acc = AccountRecord {
            id: AccountId::new(),
            provider: ProviderKind::Telegram,
            display_name: "Demo".into(),
            username: Some("demo".into()),
            phone_masked: Some("+91••••1234".into()),
            telegram_user_id: Some(123456),
            session_dir: PathBuf::from("C:/tmp/session"),
            status: AccountStatus::Connected,
            created_at: Utc::now(),
            last_connected_at: Some(Utc::now()),
        };
        db.upsert_account(&acc).unwrap();
        assert_eq!(db.list_accounts().unwrap().len(), 1);
        assert_eq!(
            db.find_account_by_telegram_user_id(123456)
                .unwrap()
                .map(|a| a.id),
            Some(acc.id)
        );
        assert!(db.find_account_by_telegram_user_id(999999).unwrap().is_none());

        let drive = DriveRecord {
            id: DriveId::new(),
            name: "name".into(),
            provider: ProviderKind::Telegram,
            account_id: acc.id,
            remote_container_id: "-1001234567890".into(),
            mount_config: MountConfig {
                windows_drive_letter: Some('T'),
                ..Default::default()
            },
            status: DriveStatus::Disconnected,
            status_message: None,
            created_at: Utc::now(),
            last_activity_at: None,
        };
        db.upsert_drive(&drive).unwrap();
        assert_eq!(db.list_drives().unwrap()[0].name, "name");

        let folder = VfsNode {
            id: NodeId::new(),
            drive_id: drive.id,
            parent_id: None,
            name: "Projects".into(),
            kind: NodeKind::Folder,
            size_bytes: 0,
            blake3_hash: None,
            mime_type: None,
            remote_message_id: None,
            remote_file_id: None,
            remote_unique_id: None,
            remote_container_id: None,
            is_synced: true,
            created_at: Utc::now(),
            modified_at: Utc::now(),
        };
        db.upsert_node(&folder).unwrap();
        let found = db
            .find_child_node(drive.id, None, "projects")
            .unwrap()
            .expect("case-insensitive lookup");
        assert_eq!(found.name, "Projects");
    }

    #[test]
    fn settings_roundtrip_and_legacy_auto_download_default() {
        let db = Database::open_in_memory().expect("open memory db");
        let legacy_json = r#"{"theme":"dark","launch_on_startup":true,"default_mount_drive_letter":"T","max_cache_size_mb":1024,"cache_ttl_seconds":120,"max_concurrent_transfers":4,"enable_notifications":false,"log_level":"warn"}"#;
        {
            let conn = db.lock().unwrap();
            conn.execute(
                "INSERT INTO app_settings (key, value_json, updated_at) VALUES ('app_settings', ?1, ?2)",
                params![legacy_json, Utc::now().to_rfc3339()],
            )
            .unwrap();
        }
        let loaded = db.load_settings().unwrap();
        assert!(!loaded.auto_download);
        assert!(loaded.launch_on_startup);

        let mut updated = loaded;
        updated.auto_download = true;
        db.save_settings(&updated).unwrap();
        assert!(db.load_settings().unwrap().auto_download);
    }
}
