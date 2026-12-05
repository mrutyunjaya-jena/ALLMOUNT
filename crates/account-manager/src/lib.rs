//! Multi-account lifecycle management for ALLMOUNT.

use allmount_core::{
    AccountAuthMethod, AccountId, AccountRecord, AccountStatus, ActivityEntry, ActivityLevel,
    AllmountError, AllmountEvent, AppPaths, ProviderKind, Result, TelegramApiCredentialStatus,
};
use allmount_database::Database;
use allmount_security::SecretString;
use allmount_telegram_provider::{
    clear_telegram_api_credentials, get_telegram_api_credential_status,
    save_telegram_api_credentials, TelegramProvider,
};
use chrono::Utc;
use std::sync::Arc;
use tokio::sync::broadcast;
use uuid::Uuid;

pub struct AccountManager {
    paths: AppPaths,
    db: Database,
    telegram: Arc<TelegramProvider>,
    event_tx: broadcast::Sender<AllmountEvent>,
}

impl AccountManager {
    pub fn new(
        paths: AppPaths,
        db: Database,
        telegram: Arc<TelegramProvider>,
        event_tx: broadcast::Sender<AllmountEvent>,
    ) -> Self {
        Self {
            paths,
            db,
            telegram,
            event_tx,
        }
    }

    pub fn api_credential_status(&self) -> TelegramApiCredentialStatus {
        get_telegram_api_credential_status(&self.paths.secrets_dir)
    }

    pub fn configure_telegram_api(&self, api_id: i32, api_hash: SecretString) -> Result<()> {
        save_telegram_api_credentials(&self.paths.secrets_dir, api_id, api_hash)?;
        self.log_activity(
            None,
            "security",
            "Saved Telegram API credentials securely using Windows DPAPI",
            ActivityLevel::Info,
        );
        Ok(())
    }

    pub fn clear_telegram_api(&self) -> Result<()> {
        clear_telegram_api_credentials(&self.paths.secrets_dir)?;
        self.log_activity(
            None,
            "security",
            "Cleared stored Telegram API credentials",
            ActivityLevel::Info,
        );
        Ok(())
    }

    /// Lists all persisted accounts plus active in-memory login attempts, enriched with live status.
    pub async fn list_accounts(&self) -> Result<Vec<AccountRecord>> {
        let mut records = self.db.list_accounts()?;
        for rec in &mut records {
            if let Some(live) = self.telegram.get_account_snapshot(rec.id).await {
                *rec = live;
            } else if !matches!(rec.status, AccountStatus::Disconnected) {
                rec.status = AccountStatus::Disconnected;
            }
        }
        for live in self.telegram.list_snapshots().await {
            if !records.iter().any(|r| r.id == live.id) {
                records.push(live);
            }
        }
        Ok(records)
    }

    pub fn cleanup_unauthenticated_accounts(&self) -> Result<usize> {
        self.db.delete_unauthenticated_accounts()
    }

    /// Starts adding and authenticating a new Telegram account using QR or phone number.
    pub async fn add_telegram_account(
        &self,
        display_name: Option<String>,
        method: AccountAuthMethod,
        phone_number: Option<String>,
    ) -> Result<AccountRecord> {
        let id = AccountId::new();
        let session_dir = self.paths.account_session_dir(id);
        std::fs::create_dir_all(&session_dir)?;

        let label = display_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Telegram Account".to_string());

        let record = AccountRecord {
            id,
            provider: ProviderKind::Telegram,
            display_name: label,
            username: None,
            phone_masked: None,
            telegram_user_id: None,
            session_dir,
            status: AccountStatus::Connecting,
            created_at: Utc::now(),
            last_connected_at: None,
        };

        // Keep pending authentication in memory until AuthorizationState::Ready succeeds
        // so cancelled or incomplete attempts never leave phantom accounts in SQLite.
        let started = match self
            .telegram
            .start_account_session(record, method, phone_number, false)
            .await
        {
            Ok(acc) => acc,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&self.paths.account_session_dir(id));
                return Err(err);
            }
        };
        self.log_activity(
            Some(id),
            "account",
            &format!("Started Telegram authentication ({method:?})"),
            ActivityLevel::Info,
        );
        Ok(started)
    }

    /// Reconnects an existing saved Telegram account using its isolated session directory.
    pub async fn reconnect_account(&self, account_id: AccountId) -> Result<AccountRecord> {
        let record = self
            .db
            .get_account(account_id)?
            .ok_or_else(|| AllmountError::NotFound(format!("account {account_id}")))?;
        let has_completed_login = record.telegram_user_id.is_some();
        let started = self
            .telegram
            .start_account_session(record, AccountAuthMethod::QrCode, None, has_completed_login)
            .await?;
        self.db.upsert_account(&started)?;
        self.log_activity(
            Some(account_id),
            "account",
            &format!("Reconnecting account '{}'", started.display_name),
            ActivityLevel::Info,
        );
        Ok(started)
    }

    pub async fn sync_account_snapshot(&self, snapshot: &AccountRecord) -> Result<()> {
        // Persist once authenticated (or if already persisted in SQLite).
        let already_saved = self.db.get_account(snapshot.id)?.is_some();
        if already_saved
            || snapshot.telegram_user_id.is_some()
            || matches!(snapshot.status, AccountStatus::Connected)
        {
            self.db.upsert_account(snapshot)?;
        }
        Ok(())
    }

    pub async fn submit_phone_number(&self, account_id: AccountId, phone: String) -> Result<()> {
        self.telegram.submit_phone_number(account_id, phone).await
    }

    pub async fn refresh_qr_code(&self, account_id: AccountId) -> Result<()> {
        self.telegram.refresh_qr_code(account_id).await
    }

    pub async fn submit_auth_code(&self, account_id: AccountId, code: SecretString) -> Result<()> {
        self.telegram.submit_auth_code(account_id, code).await
    }

    pub async fn submit_auth_password(
        &self,
        account_id: AccountId,
        password: SecretString,
    ) -> Result<()> {
        self.telegram.submit_auth_password(account_id, password).await
    }

    pub async fn disconnect_account(&self, account_id: AccountId) -> Result<()> {
        self.telegram.disconnect_account(account_id).await?;
        if let Some(mut acc) = self.db.get_account(account_id)? {
            acc.status = AccountStatus::Disconnected;
            self.db.upsert_account(&acc)?;
        }
        self.log_activity(
            Some(account_id),
            "account",
            "Disconnected Telegram account session",
            ActivityLevel::Info,
        );
        Ok(())
    }

    /// Removes an account from ALLMOUNT without deleting remote Telegram channels or their contents.
    pub async fn remove_account(&self, account_id: AccountId, delete_local_session: bool) -> Result<()> {
        let db_record = self.db.get_account(account_id)?;
        let mem_record = self.telegram.get_account_snapshot(account_id).await;
        let record = db_record
            .as_ref()
            .or(mem_record.as_ref())
            .cloned()
            .ok_or_else(|| AllmountError::NotFound(format!("account {account_id}")))?;

        self.telegram.purge_account_runtime(account_id).await;
        if db_record.is_some() {
            self.db.delete_account(account_id)?;
        }

        if delete_local_session && record.session_dir.exists() {
            for _ in 0..5 {
                if std::fs::remove_dir_all(&record.session_dir).is_ok() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            }
        }

        let _ = self
            .event_tx
            .send(AllmountEvent::AccountRemoved { account_id });
        self.log_activity(
            Some(account_id),
            "account",
            &format!(
                "Removed account '{}' from ALLMOUNT (remote Telegram channels preserved)",
                record.display_name
            ),
            ActivityLevel::Info,
        );
        Ok(())
    }

    fn log_activity(
        &self,
        account_id: Option<AccountId>,
        category: &str,
        message: &str,
        level: ActivityLevel,
    ) {
        let entry = ActivityEntry {
            id: Uuid::new_v4(),
            drive_id: None,
            account_id,
            category: category.to_string(),
            message: message.to_string(),
            level,
            created_at: Utc::now(),
        };
        let _ = self.db.insert_activity(&entry);
        let _ = self.event_tx.send(AllmountEvent::ActivityLogged(entry));
    }
}
