use crate::credentials::load_telegram_api_credentials;
use crate::dispatcher::TdlibDispatcher;
use allmount_core::{
    is_internal_metadata_name, AccountAuthMethod, AccountId, AccountRecord, AccountStatus,
    AllmountError, AllmountEvent, AppPaths, DiscoveredContainer, DiscoveredFolder, ProviderKind,
    RemoteEntry, RemoteFileRef, Result, StorageProvider, TransferProgress,
};
use allmount_security::SecretString;
use async_trait::async_trait;
use chrono::Utc;
use qrcode::render::svg;
use qrcode::QrCode;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tdlib_rs::enums::{
    AuthenticationCodeType, AuthorizationState, AutoDownloadSettingsPresets, Chat, ChatList,
    ChatType, Chats, File as TdFileEnum, FileType, InputFile, InputMessageContent,
    Message as TdMessageEnum, MessageContent, Messages, NetworkType, SupergroupFullInfo, Update,
    User as TdUserEnum,
};
use tdlib_rs::functions;
use tdlib_rs::types::{
    AutoDownloadSettings, File as TdFile, FormattedText, InputFileId, InputFileLocal,
    InputMessageDocument, InputMessageText, Message as TdMessage,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch, Notify, RwLock};
use tracing::{debug, info, warn};

const TELEGRAM_MAX_DOCUMENT_BYTES: u64 = 2_000_000_000;

pub type DuplicateAccountLookup = Arc<dyn Fn(i64, AccountId) -> Option<String> + Send + Sync>;

#[derive(Debug, Clone)]
enum PendingAuthIntent {
    ExistingSession,
    QrCode,
    PhoneNumber { phone: String },
}

struct ClientRuntime {
    client_id: i32,
    status: Arc<RwLock<AccountStatus>>,
    intent: Arc<RwLock<PendingAuthIntent>>,
    closed_notify: Arc<Notify>,
    file_waiters: Arc<RwLock<HashMap<i32, mpsc::UnboundedSender<TdFile>>>>,
    file_path_waiters: Arc<RwLock<HashMap<String, mpsc::UnboundedSender<TdFile>>>>,
    send_waiters: Arc<RwLock<HashMap<i64, oneshot::Sender<std::result::Result<TdMessage, String>>>>>,
    send_results: Arc<RwLock<HashMap<i64, std::result::Result<TdMessage, String>>>>,
}

fn normalize_local_path_key(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let trimmed = normalized.strip_prefix("//?/").unwrap_or(&normalized);
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn collect_path_keys(path: &Path) -> Vec<String> {
    let mut keys = vec![normalize_local_path_key(path)];
    if let Ok(canon) = std::fs::canonicalize(path) {
        let canon_key = normalize_local_path_key(&canon);
        if !keys.contains(&canon_key) {
            keys.push(canon_key);
        }
    }
    keys
}

fn emit_upload_progress_if_advanced(
    file: &TdFile,
    total_bytes: u64,
    last_sent: &mut u64,
    progress_tx: &mpsc::UnboundedSender<TransferProgress>,
) {
    let total = u64::try_from(file.size.max(file.expected_size))
        .unwrap_or(total_bytes)
        .max(total_bytes);
    let uploaded = u64::try_from(file.remote.uploaded_size)
        .unwrap_or(0)
        .min(total);
    if uploaded > *last_sent || file.remote.is_uploading_completed {
        *last_sent = if file.remote.is_uploading_completed {
            total
        } else {
            uploaded
        };
        let pct = if total > 0 {
            ((*last_sent as f64 / total as f64) * 100.0 * 100.0).round() / 100.0
        } else {
            0.0
        };
        tracing::info!(
            target: "allmount::upload_diag",
            event_type = "tdlib_upload_progress",
            td_file_id = file.id,
            transferred_bytes = *last_sent,
            total_bytes = total,
            percentage = pct,
            is_uploading_active = file.remote.is_uploading_active,
            is_uploading_completed = file.remote.is_uploading_completed,
            "tdlib_upload_progress"
        );
        let _ = progress_tx.send(TransferProgress {
            transferred_bytes: *last_sent,
            total_bytes: total.max(1),
        });
    }
}

async fn cleanup_upload_registrations(
    rt: &ClientRuntime,
    file_ids: &[i32],
    path_keys: &[String],
    cancel_preliminary: bool,
) {
    {
        let mut fw = rt.file_waiters.write().await;
        for fid in file_ids {
            fw.remove(fid);
        }
    }
    if cancel_preliminary {
        for fid in file_ids {
            let _ = functions::cancel_preliminary_upload_file(*fid, rt.client_id).await;
        }
    }
    let mut pw = rt.file_path_waiters.write().await;
    for k in path_keys {
        pw.remove(k);
    }
}

pub struct TelegramProvider {
    paths: AppPaths,
    event_tx: broadcast::Sender<AllmountEvent>,
    clients: Arc<RwLock<HashMap<AccountId, Arc<ClientRuntime>>>>,
    account_snapshots: Arc<RwLock<HashMap<AccountId, AccountRecord>>>,
    duplicate_lookup: Arc<std::sync::RwLock<Option<DuplicateAccountLookup>>>,
    auto_download_enabled: Arc<AtomicBool>,
}

impl TelegramProvider {
    pub fn new(paths: AppPaths, event_tx: broadcast::Sender<AllmountEvent>) -> Self {
        Self {
            paths,
            event_tx,
            clients: Arc::new(RwLock::new(HashMap::new())),
            account_snapshots: Arc::new(RwLock::new(HashMap::new())),
            duplicate_lookup: Arc::new(std::sync::RwLock::new(None)),
            auto_download_enabled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn set_duplicate_account_lookup(&self, lookup: DuplicateAccountLookup) {
        if let Ok(mut guard) = self.duplicate_lookup.write() {
            *guard = Some(lookup);
        }
    }

    pub fn is_auto_download_enabled(&self) -> bool {
        self.auto_download_enabled.load(Ordering::Relaxed)
    }

    pub async fn set_auto_download_enabled(&self, enabled: bool) {
        self.auto_download_enabled.store(enabled, Ordering::Relaxed);
        let active_clients: Vec<i32> = self
            .clients
            .read()
            .await
            .values()
            .map(|rt| rt.client_id)
            .collect();
        for client_id in active_clients {
            Self::apply_auto_download_settings_for_client(client_id, enabled).await;
        }
    }

    async fn apply_auto_download_settings_for_client(client_id: i32, enabled: bool) {
        if !enabled {
            let disabled = AutoDownloadSettings {
                is_auto_download_enabled: false,
                max_photo_file_size: 0,
                max_video_file_size: 0,
                max_other_file_size: 0,
                video_upload_bitrate: 0,
                preload_large_videos: false,
                preload_next_audio: false,
                preload_stories: false,
                use_less_data_for_calls: false,
            };
            for net in [
                NetworkType::WiFi,
                NetworkType::Other,
                NetworkType::Mobile,
                NetworkType::MobileRoaming,
            ] {
                let _ =
                    functions::set_auto_download_settings(disabled.clone(), net, client_id).await;
            }
            return;
        }

        let (wifi, other, mobile, roaming) =
            match functions::get_auto_download_settings_presets(client_id).await {
                Ok(AutoDownloadSettingsPresets::AutoDownloadSettingsPresets(p)) => {
                    (p.high.clone(), p.high, p.medium, p.low)
                }
                Err(_) => {
                    let std_cfg = AutoDownloadSettings {
                        is_auto_download_enabled: true,
                        max_photo_file_size: 10 * 1024 * 1024,
                        max_video_file_size: 25 * 1024 * 1024,
                        max_other_file_size: 10 * 1024 * 1024,
                        video_upload_bitrate: 0,
                        preload_large_videos: false,
                        preload_next_audio: false,
                        preload_stories: false,
                        use_less_data_for_calls: false,
                    };
                    (std_cfg.clone(), std_cfg.clone(), std_cfg.clone(), std_cfg)
                }
            };
        for (cfg, net) in [
            (wifi, NetworkType::WiFi),
            (other, NetworkType::Other),
            (mobile, NetworkType::Mobile),
            (roaming, NetworkType::MobileRoaming),
        ] {
            let _ = functions::set_auto_download_settings(cfg, net, client_id).await;
        }
    }

    pub async fn start_account_session(
        &self,
        mut account: AccountRecord,
        method: AccountAuthMethod,
        phone_number: Option<String>,
        existing_session: bool,
    ) -> Result<AccountRecord> {
        let (creds, _source) = load_telegram_api_credentials(&self.paths.secrets_dir)?;

        // Ensure clean shutdown of an old handle if reconnecting the same AccountId.
        if self.clients.read().await.contains_key(&account.id) {
            let _ = self.disconnect_account(account.id).await;
        }

        std::fs::create_dir_all(&account.session_dir)?;
        let db_dir = account.session_dir.join("tdlib-db");
        let files_dir = account.session_dir.join("tdlib-files");
        std::fs::create_dir_all(&db_dir)?;
        std::fs::create_dir_all(&files_dir)?;

        let dispatcher = TdlibDispatcher::global();
        let client_id = tdlib_rs::create_client();
        let mut rx = dispatcher.register_client(client_id);

        let intent = if existing_session {
            PendingAuthIntent::ExistingSession
        } else {
            match method {
                AccountAuthMethod::QrCode => PendingAuthIntent::QrCode,
                AccountAuthMethod::PhoneNumber => {
                    let phone = phone_number
                        .map(|p| p.trim().to_string())
                        .filter(|p| !p.is_empty())
                        .ok_or_else(|| {
                            AllmountError::InvalidInput(
                                "phone number is required for phone authentication".into(),
                            )
                        })?;
                    PendingAuthIntent::PhoneNumber { phone }
                }
            }
        };

        account.status = AccountStatus::Connecting;
        let runtime = Arc::new(ClientRuntime {
            client_id,
            status: Arc::new(RwLock::new(AccountStatus::Connecting)),
            intent: Arc::new(RwLock::new(intent)),
            closed_notify: Arc::new(Notify::new()),
            file_waiters: Arc::new(RwLock::new(HashMap::new())),
            file_path_waiters: Arc::new(RwLock::new(HashMap::new())),
            send_waiters: Arc::new(RwLock::new(HashMap::new())),
            send_results: Arc::new(RwLock::new(HashMap::new())),
        });

        self.clients
            .write()
            .await
            .insert(account.id, Arc::clone(&runtime));
        self.account_snapshots
            .write()
            .await
            .insert(account.id, account.clone());
        let _ = self
            .event_tx
            .send(AllmountEvent::AccountUpdated(account.clone()));

        let account_id = account.id;
        let snapshots = Arc::clone(&self.account_snapshots);
        let clients = Arc::clone(&self.clients);
        let duplicate_lookup = Arc::clone(&self.duplicate_lookup);
        let auto_download_enabled = Arc::clone(&self.auto_download_enabled);
        let event_tx = self.event_tx.clone();
        let rt_clone = Arc::clone(&runtime);
        let db_dir_str = db_dir.to_string_lossy().to_string();
        let files_dir_str = files_dir.to_string_lossy().to_string();

        tokio::spawn(async move {
            let _ = functions::set_log_verbosity_level(1, client_id).await;

            while let Some(update) = rx.recv().await {
                match update {
                    Update::AuthorizationState(auth_update) => {
                        info!(%account_id, state = ?auth_update.authorization_state, "TDLib authorization state");
                        Self::handle_auth_state(
                            account_id,
                            client_id,
                            auth_update.authorization_state,
                            &creds.api_id,
                            creds.api_hash.expose(),
                            &db_dir_str,
                            &files_dir_str,
                            &rt_clone,
                            &snapshots,
                            &clients,
                            &duplicate_lookup,
                            &auto_download_enabled,
                            &event_tx,
                        )
                        .await;
                    }
                    Update::File(file_update) => {
                        let file = file_update.file;
                        let tx_opt = rt_clone.file_waiters.read().await.get(&file.id).cloned();
                        if let Some(tx) = tx_opt {
                            let _ = tx.send(file);
                        } else if !file.local.path.is_empty() {
                            let key = normalize_local_path_key(Path::new(&file.local.path));
                            let path_tx =
                                rt_clone.file_path_waiters.read().await.get(&key).cloned();
                            if let Some(tx) = path_tx {
                                let _ = tx.send(file);
                            }
                        }
                    }
                    Update::MessageSendSucceeded(succeeded) => {
                        let waiter = rt_clone
                            .send_waiters
                            .write()
                            .await
                            .remove(&succeeded.old_message_id);
                        if let Some(tx) = waiter {
                            let _ = tx.send(Ok(succeeded.message));
                        } else {
                            rt_clone
                                .send_results
                                .write()
                                .await
                                .insert(succeeded.old_message_id, Ok(succeeded.message));
                        }
                    }
                    Update::MessageSendFailed(failed) => {
                        let waiter = rt_clone
                            .send_waiters
                            .write()
                            .await
                            .remove(&failed.old_message_id);
                        let err = format!(
                            "Telegram message send failed ({}): {}",
                            failed.error.code, failed.error.message
                        );
                        if let Some(tx) = waiter {
                            let _ = tx.send(Err(err));
                        } else {
                            rt_clone
                                .send_results
                                .write()
                                .await
                                .insert(failed.old_message_id, Err(err));
                        }
                    }
                    _ => {}
                }
            }

            TdlibDispatcher::global().unregister_client(client_id);
        });

        // Kick off TDLib update stream with a harmless offline option call.
        tokio::spawn(async move {
            let _ = functions::get_option("version".to_string(), client_id).await;
        });

        Ok(account)
    }

    async fn find_duplicate_owner(
        telegram_user_id: i64,
        current_account_id: AccountId,
        snapshots: &Arc<RwLock<HashMap<AccountId, AccountRecord>>>,
        duplicate_lookup: &Arc<std::sync::RwLock<Option<DuplicateAccountLookup>>>,
    ) -> Option<String> {
        {
            let map = snapshots.read().await;
            if let Some(existing) = map
                .values()
                .find(|a| a.id != current_account_id && a.telegram_user_id == Some(telegram_user_id))
            {
                return Some(existing.display_name.clone());
            }
        }
        let lookup = duplicate_lookup
            .read()
            .ok()
            .and_then(|guard| guard.clone());
        lookup.and_then(|f| f(telegram_user_id, current_account_id))
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_auth_state(
        account_id: AccountId,
        client_id: i32,
        state: AuthorizationState,
        api_id: &i32,
        api_hash: &str,
        db_dir: &str,
        files_dir: &str,
        runtime: &Arc<ClientRuntime>,
        snapshots: &Arc<RwLock<HashMap<AccountId, AccountRecord>>>,
        clients: &Arc<RwLock<HashMap<AccountId, Arc<ClientRuntime>>>>,
        duplicate_lookup: &Arc<std::sync::RwLock<Option<DuplicateAccountLookup>>>,
        auto_download_enabled: &Arc<AtomicBool>,
        event_tx: &broadcast::Sender<AllmountEvent>,
    ) {
        match state {
            AuthorizationState::WaitTdlibParameters => {
                let res = functions::set_tdlib_parameters(
                    false,
                    db_dir.to_string(),
                    files_dir.to_string(),
                    String::new(),
                    true,
                    true,
                    true,
                    false,
                    *api_id,
                    api_hash.to_string(),
                    "en".to_string(),
                    "ALLMOUNT Desktop".to_string(),
                    std::env::consts::OS.to_string(),
                    env!("CARGO_PKG_VERSION").to_string(),
                    client_id,
                )
                .await;
                if let Err(err) = res {
                    Self::set_failed(
                        account_id,
                        format!("TDLib parameter initialization failed: {}", err.message),
                        runtime,
                        snapshots,
                        event_tx,
                    )
                    .await;
                }
            }
            AuthorizationState::WaitPhoneNumber => {
                let intent = runtime.intent.read().await.clone();
                match intent {
                    PendingAuthIntent::QrCode => {
                        if let Err(err) =
                            functions::request_qr_code_authentication(vec![], client_id).await
                        {
                            Self::set_failed(
                                account_id,
                                format!("QR authentication request failed: {}", err.message),
                                runtime,
                                snapshots,
                                event_tx,
                            )
                            .await;
                        }
                    }
                    PendingAuthIntent::PhoneNumber { phone } => {
                        Self::update_status(
                            account_id,
                            AccountStatus::WaitingPhoneApproval,
                            runtime,
                            snapshots,
                            event_tx,
                        )
                        .await;
                        if let Err(err) =
                            functions::set_authentication_phone_number(phone, None, client_id).await
                        {
                            Self::set_failed(
                                account_id,
                                format!("Phone authentication failed: {}", err.message),
                                runtime,
                                snapshots,
                                event_tx,
                            )
                            .await;
                        }
                    }
                    PendingAuthIntent::ExistingSession => {
                        // Existing session expired or logged out; await user reconnection action.
                        Self::update_status(
                            account_id,
                            AccountStatus::Disconnected,
                            runtime,
                            snapshots,
                            event_tx,
                        )
                        .await;
                    }
                }
            }
            AuthorizationState::WaitOtherDeviceConfirmation(info) => {
                let qr_svg = render_qr_svg(&info.link);
                Self::update_status(
                    account_id,
                    AccountStatus::WaitingQrScan {
                        qr_link: info.link,
                        qr_svg,
                    },
                    runtime,
                    snapshots,
                    event_tx,
                )
                .await;
            }
            AuthorizationState::WaitCode(info) => {
                let phone_hint = mask_phone(&info.code_info.phone_number);
                let code_type = match info.code_info.r#type {
                    AuthenticationCodeType::TelegramMessage(_) => "Telegram App Message",
                    AuthenticationCodeType::Sms(_)
                    | AuthenticationCodeType::SmsWord(_)
                    | AuthenticationCodeType::SmsPhrase(_) => "SMS",
                    AuthenticationCodeType::Call(_) | AuthenticationCodeType::FlashCall(_) => {
                        "Phone Call"
                    }
                    _ => "Verification Code",
                }
                .to_string();
                Self::update_status(
                    account_id,
                    AccountStatus::WaitingCode {
                        phone_hint,
                        code_type,
                    },
                    runtime,
                    snapshots,
                    event_tx,
                )
                .await;
            }
            AuthorizationState::WaitPassword(info) => {
                Self::update_status(
                    account_id,
                    AccountStatus::WaitingPassword {
                        hint: info.password_hint,
                    },
                    runtime,
                    snapshots,
                    event_tx,
                )
                .await;
            }
            AuthorizationState::Ready => {
                let mut updated = snapshots.read().await.get(&account_id).cloned();
                if let Ok(TdUserEnum::User(me)) = functions::get_me(client_id).await {
                    if let Some(existing_name) =
                        Self::find_duplicate_owner(me.id, account_id, snapshots, duplicate_lookup)
                            .await
                    {
                        warn!(
                            %account_id,
                            telegram_user_id = me.id,
                            %existing_name,
                            "Rejecting duplicate login for already-connected Telegram account"
                        );
                        clients.write().await.remove(&account_id);
                        Self::set_failed(
                            account_id,
                            format!(
                                "This Telegram account is already logged in as '{existing_name}'. Each Telegram account can only be connected once."
                            ),
                            runtime,
                            snapshots,
                            event_tx,
                        )
                        .await;
                        // Terminate only the temporary duplicate login session without touching the existing account.
                        tokio::spawn(async move {
                            let _ = tokio::time::timeout(
                                std::time::Duration::from_secs(4),
                                functions::log_out(client_id),
                            )
                            .await;
                            let _ = tokio::time::timeout(
                                std::time::Duration::from_secs(2),
                                functions::close(client_id),
                            )
                            .await;
                            TdlibDispatcher::global().unregister_client(client_id);
                        });
                        return;
                    }

                    if let Some(ref mut acc) = updated {
                        let full_name = format!("{} {}", me.first_name, me.last_name)
                            .trim()
                            .to_string();
                        if !full_name.is_empty() {
                            acc.display_name = full_name;
                        }
                        acc.telegram_user_id = Some(me.id);
                        acc.username = me
                            .usernames
                            .as_ref()
                            .map(|u| u.editable_username.clone())
                            .filter(|s| !s.is_empty());
                        if !me.phone_number.is_empty() {
                            acc.phone_masked = Some(mask_phone(&me.phone_number));
                        }
                        acc.last_connected_at = Some(Utc::now());
                    }
                }
                Self::apply_auto_download_settings_for_client(
                    client_id,
                    auto_download_enabled.load(Ordering::Relaxed),
                )
                .await;
                if let Some(mut acc) = updated {
                    acc.status = AccountStatus::Connected;
                    *runtime.status.write().await = AccountStatus::Connected;
                    snapshots.write().await.insert(account_id, acc.clone());
                    let _ = event_tx.send(AllmountEvent::AccountUpdated(acc));
                }
                info!(%account_id, "Telegram account authenticated and ready");
            }
            AuthorizationState::Closed => {
                clients.write().await.remove(&account_id);
                runtime.closed_notify.notify_waiters();
                Self::update_status(
                    account_id,
                    AccountStatus::Disconnected,
                    runtime,
                    snapshots,
                    event_tx,
                )
                .await;
            }
            AuthorizationState::LoggingOut => {
                clients.write().await.remove(&account_id);
                Self::update_status(
                    account_id,
                    AccountStatus::Disconnected,
                    runtime,
                    snapshots,
                    event_tx,
                )
                .await;
            }
            other => {
                debug!(%account_id, ?other, "Unhandled TDLib authorization state");
            }
        }
    }

    async fn update_status(
        account_id: AccountId,
        new_status: AccountStatus,
        runtime: &Arc<ClientRuntime>,
        snapshots: &Arc<RwLock<HashMap<AccountId, AccountRecord>>>,
        event_tx: &broadcast::Sender<AllmountEvent>,
    ) {
        *runtime.status.write().await = new_status.clone();
        if let Some(acc) = snapshots.write().await.get_mut(&account_id) {
            acc.status = new_status;
            let _ = event_tx.send(AllmountEvent::AccountUpdated(acc.clone()));
        }
    }

    async fn set_failed(
        account_id: AccountId,
        reason: String,
        runtime: &Arc<ClientRuntime>,
        snapshots: &Arc<RwLock<HashMap<AccountId, AccountRecord>>>,
        event_tx: &broadcast::Sender<AllmountEvent>,
    ) {
        warn!(%account_id, %reason, "Telegram authentication error");
        Self::update_status(
            account_id,
            AccountStatus::Failed { reason },
            runtime,
            snapshots,
            event_tx,
        )
        .await;
    }

    pub async fn submit_phone_number(
        &self,
        account_id: AccountId,
        phone_number: String,
    ) -> Result<()> {
        let rt = self.get_runtime(account_id).await?;
        let phone = phone_number.trim().to_string();
        if phone.is_empty() {
            return Err(AllmountError::InvalidInput("phone number is empty".into()));
        }
        *rt.intent.write().await = PendingAuthIntent::PhoneNumber {
            phone: phone.clone(),
        };
        functions::set_authentication_phone_number(phone, None, rt.client_id)
            .await
            .map_err(|e| AllmountError::Auth(e.message))
    }

    pub async fn refresh_qr_code(&self, account_id: AccountId) -> Result<()> {
        let rt = self.get_runtime(account_id).await?;
        *rt.intent.write().await = PendingAuthIntent::QrCode;
        functions::request_qr_code_authentication(vec![], rt.client_id)
            .await
            .map_err(|e| AllmountError::Auth(e.message))
    }

    pub async fn submit_auth_code(&self, account_id: AccountId, code: SecretString) -> Result<()> {
        let rt = self.get_runtime(account_id).await?;
        if code.is_empty() {
            return Err(AllmountError::InvalidInput(
                "verification code cannot be empty".into(),
            ));
        }
        functions::check_authentication_code(code.expose().trim().to_string(), rt.client_id)
            .await
            .map_err(|e| AllmountError::Auth(e.message))
    }

    pub async fn submit_auth_password(
        &self,
        account_id: AccountId,
        password: SecretString,
    ) -> Result<()> {
        let rt = self.get_runtime(account_id).await?;
        functions::check_authentication_password(password.expose().to_string(), rt.client_id)
            .await
            .map_err(|e| AllmountError::Auth(e.message))
    }

    pub async fn disconnect_account(&self, account_id: AccountId) -> Result<()> {
        if let Some(rt) = self.clients.write().await.remove(&account_id) {
            let client_id = rt.client_id;
            tokio::spawn(async move {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    functions::close(client_id),
                )
                .await;
                TdlibDispatcher::global().unregister_client(client_id);
            });
        }
        if let Some(acc) = self.account_snapshots.write().await.get_mut(&account_id) {
            acc.status = AccountStatus::Disconnected;
            let _ = self
                .event_tx
                .send(AllmountEvent::AccountUpdated(acc.clone()));
        }
        Ok(())
    }

    pub async fn purge_account_runtime(&self, account_id: AccountId) {
        self.account_snapshots.write().await.remove(&account_id);
        if let Some(rt) = self.clients.write().await.remove(&account_id) {
            let client_id = rt.client_id;
            tokio::spawn(async move {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    functions::close(client_id),
                )
                .await;
                TdlibDispatcher::global().unregister_client(client_id);
            });
        }
    }

    pub async fn logout_account(&self, account_id: AccountId) -> Result<()> {
        self.account_snapshots.write().await.remove(&account_id);
        if let Some(rt) = self.clients.write().await.remove(&account_id) {
            let closed_waiter = rt.closed_notify.notified();
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(4),
                functions::log_out(rt.client_id),
            )
            .await;
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), closed_waiter).await;
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(1),
                functions::close(rt.client_id),
            )
            .await;
            TdlibDispatcher::global().unregister_client(rt.client_id);
        }
        Ok(())
    }

    pub async fn get_account_snapshot(&self, account_id: AccountId) -> Option<AccountRecord> {
        self.account_snapshots.read().await.get(&account_id).cloned()
    }

    pub async fn list_snapshots(&self) -> Vec<AccountRecord> {
        self.account_snapshots
            .read()
            .await
            .values()
            .cloned()
            .collect()
    }

    async fn get_runtime(&self, account_id: AccountId) -> Result<Arc<ClientRuntime>> {
        self.clients
            .read()
            .await
            .get(&account_id)
            .cloned()
            .ok_or_else(|| {
                AllmountError::Auth(format!("account {account_id} has no active TDLib client"))
            })
    }

    async fn send_text_message(
        &self,
        account_id: AccountId,
        container_id: &str,
        body: &str,
    ) -> Result<TdMessage> {
        let rt = self.get_runtime(account_id).await?;
        let chat_id: i64 = container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid Telegram channel id".into()))?;
        let content = InputMessageContent::InputMessageText(InputMessageText {
            text: FormattedText {
                text: body.to_string(),
                entities: vec![],
            },
            link_preview_options: None,
            clear_draft: false,
        });
        let TdMessageEnum::Message(temp_msg) =
            functions::send_message(chat_id, None, None, None, content, rt.client_id)
                .await
                .map_err(|e| {
                    AllmountError::Provider(format!("Telegram text message failed: {}", e.message))
                })?;

        let (done_tx, done_rx) = oneshot::channel();
        // Drop the `send_results` write guard before the `else` block. In Rust 2021 a
        // temporary created in an `if let` scrutinee lives until the end of the whole
        // statement, so re-locking `send_results` inside `else` would self-deadlock.
        let early_result = rt.send_results.write().await.remove(&temp_msg.id);
        if let Some(early) = early_result {
            let _ = done_tx.send(early);
        } else {
            rt.send_waiters.write().await.insert(temp_msg.id, done_tx);
            let late_result = rt.send_results.write().await.remove(&temp_msg.id);
            if let Some(early) = late_result {
                if let Some(tx) = rt.send_waiters.write().await.remove(&temp_msg.id) {
                    let _ = tx.send(early);
                }
            }
        }
        let final_msg = match done_rx.await {
            Ok(Ok(msg)) => msg,
            Ok(Err(err_msg)) => return Err(AllmountError::Provider(err_msg)),
            Err(_) => {
                return Err(AllmountError::Provider(
                    "Telegram send confirmation channel closed".into(),
                ))
            }
        };
        rt.send_waiters.write().await.remove(&temp_msg.id);
        Ok(final_msg)
    }

    #[allow(clippy::too_many_arguments)]
    async fn upload_file_internal(
        &self,
        account_id: AccountId,
        container_id: &str,
        local_path: &Path,
        remote_file_name: &str,
        caption_metadata: &str,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
        mut cancel_rx: Option<watch::Receiver<bool>>,
    ) -> Result<RemoteFileRef> {
        if cancel_rx.as_ref().map(|r| *r.borrow()).unwrap_or(false) {
            return Err(AllmountError::Cancelled);
        }
        let rt = self.get_runtime(account_id).await?;
        let chat_id: i64 = container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid Telegram channel id".into()))?;
        let metadata = tokio::fs::metadata(local_path).await?;
        if metadata.len() > TELEGRAM_MAX_DOCUMENT_BYTES {
            return Err(AllmountError::Provider(format!(
                "file size ({} bytes) exceeds Telegram single-document limit (~2 GB)",
                metadata.len()
            )));
        }
        if metadata.len() == 0 {
            return Err(AllmountError::Provider(
                "Telegram does not accept 0-byte document uploads; empty files stay metadata-only"
                    .into(),
            ));
        }

        // Ensure TDLib receives the exact user-visible filename (never staging/*.tmp or cache UUID).
        let clean_name = Path::new(remote_file_name)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("file.bin");
        let mut temp_alias_dir: Option<std::path::PathBuf> = None;
        let upload_source_path = if local_path.file_name().and_then(|s| s.to_str()) == Some(clean_name)
        {
            local_path.to_path_buf()
        } else {
            let alias_dir = self
                .paths
                .staging_dir
                .join(format!("up_{}", uuid::Uuid::new_v4()));
            tokio::fs::create_dir_all(&alias_dir).await?;
            let alias_path = alias_dir.join(clean_name);
            if tokio::fs::hard_link(local_path, &alias_path).await.is_err() {
                tokio::fs::copy(local_path, &alias_path).await?;
            }
            temp_alias_dir = Some(alias_dir);
            alias_path
        };

        let _ = functions::get_chat(chat_id, rt.client_id).await;

        let total_bytes = metadata.len();
        let (file_tx, mut file_rx) = mpsc::unbounded_channel();
        let path_keys = collect_path_keys(&upload_source_path);
        {
            let mut pmap = rt.file_path_waiters.write().await;
            for k in &path_keys {
                pmap.insert(k.clone(), file_tx.clone());
            }
        }

        let upload_path_str = upload_source_path.to_string_lossy().to_string();
        let pre_file = match functions::preliminary_upload_file(
            InputFile::Local(InputFileLocal {
                path: upload_path_str.clone(),
            }),
            Some(FileType::Document),
            32,
            rt.client_id,
        )
        .await
        {
            Ok(TdFileEnum::File(f)) => {
                rt.file_waiters.write().await.insert(f.id, file_tx.clone());
                tracing::info!(
                    target: "allmount::upload_diag",
                    event_type = "tdlib_pre_upload_init",
                    td_file_id = f.id,
                    total_bytes = total_bytes,
                    uploaded_size = f.remote.uploaded_size,
                    is_uploading_active = f.remote.is_uploading_active,
                    is_uploading_completed = f.remote.is_uploading_completed,
                    "tdlib_pre_upload_init"
                );
                Some(f)
            }
            Err(err) => {
                tracing::info!(
                    target: "allmount::upload_diag",
                    event_type = "tdlib_pre_upload_fallback",
                    code = err.code,
                    detail = %err.message,
                    total_bytes = total_bytes,
                    "tdlib_pre_upload_fallback"
                );
                None
            }
        };
        let pre_file_id = pre_file.as_ref().map(|f| f.id);

        let pre_ids: Vec<i32> = pre_file_id.into_iter().collect();

        if cancel_rx.as_ref().map(|r| *r.borrow()).unwrap_or(false) {
            cleanup_upload_registrations(&rt, &pre_ids, &path_keys, true).await;
            if let Some(dir) = temp_alias_dir {
                let _ = tokio::fs::remove_dir_all(dir).await;
            }
            return Err(AllmountError::Cancelled);
        }

        let caption = if caption_metadata.trim().is_empty() {
            None
        } else {
            Some(FormattedText {
                text: caption_metadata.to_string(),
                entities: vec![],
            })
        };
        let mut temp_msg_opt = None;
        let mut last_send_err = None;
        let mut use_pre_file_id = pre_file_id.is_some();
        for attempt in 1..=4 {
            let input_doc = if use_pre_file_id {
                if let Some(fid) = pre_file_id {
                    InputFile::Id(InputFileId { id: fid })
                } else {
                    InputFile::Local(InputFileLocal {
                        path: upload_path_str.clone(),
                    })
                }
            } else {
                InputFile::Local(InputFileLocal {
                    path: upload_path_str.clone(),
                })
            };
            let send_content = InputMessageContent::InputMessageDocument(InputMessageDocument {
                document: input_doc,
                thumbnail: None,
                disable_content_type_detection: true,
                caption: caption.clone(),
            });
            match functions::send_message(chat_id, None, None, None, send_content, rt.client_id).await
            {
                Ok(TdMessageEnum::Message(msg)) => {
                    temp_msg_opt = Some(msg);
                    break;
                }
                Err(e) => {
                    let is_flood = e.code == 420 || e.code == 429 || e.message.contains("FLOOD_WAIT");
                    if use_pre_file_id && !is_flood {
                        tracing::info!(
                            target: "allmount::upload_diag",
                            event_type = "tdlib_send_id_fallback",
                            code = e.code,
                            detail = %e.message,
                            "tdlib_send_id_fallback"
                        );
                        use_pre_file_id = false;
                        if let Some(fid) = pre_file_id {
                            let _ = functions::cancel_preliminary_upload_file(fid, rt.client_id).await;
                        }
                        last_send_err = Some(e);
                        continue;
                    }
                    if is_flood && attempt < 4 {
                        let wait_secs = e
                            .message
                            .split(|c: char| !c.is_ascii_digit())
                            .filter_map(|s| s.parse::<u64>().ok())
                            .last()
                            .unwrap_or(2)
                            .clamp(1, 10);
                        tokio::time::sleep(std::time::Duration::from_secs(wait_secs)).await;
                        if cancel_rx.as_ref().map(|r| *r.borrow()).unwrap_or(false) {
                            cleanup_upload_registrations(&rt, &pre_ids, &path_keys, true).await;
                            if let Some(dir) = temp_alias_dir {
                                let _ = tokio::fs::remove_dir_all(dir).await;
                            }
                            return Err(AllmountError::Cancelled);
                        }
                        continue;
                    }
                    last_send_err = Some(e);
                    break;
                }
            }
        }
        let temp_msg = match temp_msg_opt {
            Some(m) => m,
            None => {
                cleanup_upload_registrations(&rt, &pre_ids, &path_keys, true).await;
                if let Some(dir) = temp_alias_dir {
                    let _ = tokio::fs::remove_dir_all(dir).await;
                }
                let msg = last_send_err
                    .map(|e| e.message)
                    .unwrap_or_else(|| "unknown TDLib error".into());
                return Err(AllmountError::Provider(format!(
                    "Telegram upload initiation failed: {msg}"
                )));
            }
        };

        let temp_doc = extract_document_from_message(&temp_msg);
        let temp_file_id = temp_doc.as_ref().map(|d| d.document.id);
        let mut tracked_file_ids: Vec<i32> = Vec::new();
        if let Some(fid) = pre_file_id {
            tracked_file_ids.push(fid);
        }
        if let Some(fid) = temp_file_id {
            if !tracked_file_ids.contains(&fid) {
                rt.file_waiters.write().await.insert(fid, file_tx.clone());
                tracked_file_ids.push(fid);
            }
        }
        let initial_uploaded = temp_doc
            .as_ref()
            .map(|d| {
                if d.document.remote.is_uploading_completed {
                    total_bytes
                } else {
                    u64::try_from(d.document.remote.uploaded_size)
                        .unwrap_or(0)
                        .min(total_bytes)
                }
            })
            .max(pre_file.as_ref().map(|f| {
                if f.remote.is_uploading_completed {
                    total_bytes
                } else {
                    u64::try_from(f.remote.uploaded_size)
                        .unwrap_or(0)
                        .min(total_bytes)
                }
            }))
            .unwrap_or(0);
        let _ = progress_tx.send(TransferProgress {
            transferred_bytes: initial_uploaded,
            total_bytes: total_bytes.max(1),
        });
        tracing::info!(
            target: "allmount::upload_diag",
            event_type = "tdlib_send_message_init",
            pre_file_id = ?pre_file_id,
            temp_file_id = ?temp_file_id,
            sending_pending = temp_msg.sending_state.is_some(),
            transferred_bytes = initial_uploaded,
            total_bytes = total_bytes,
            "tdlib_send_message_init"
        );

        let final_msg = if temp_msg.sending_state.is_none() {
            cleanup_upload_registrations(&rt, &tracked_file_ids, &path_keys, false).await;
            temp_msg
        } else {
            let (done_tx, done_rx) = oneshot::channel();
            // Drop the `send_results` write guard before the `else` block. In Rust 2021 a
            // temporary created in an `if let` scrutinee lives until the end of the whole
            // statement, so re-locking `send_results` inside `else` would self-deadlock and
            // the upload progress loop below would never start.
            let early_result = rt.send_results.write().await.remove(&temp_msg.id);
            if let Some(early) = early_result {
                let _ = done_tx.send(early);
            } else {
                rt.send_waiters.write().await.insert(temp_msg.id, done_tx);
                let late_result = rt.send_results.write().await.remove(&temp_msg.id);
                if let Some(early) = late_result {
                    if let Some(tx) = rt.send_waiters.write().await.remove(&temp_msg.id) {
                        let _ = tx.send(early);
                    }
                }
            }

            let send_waiters = Arc::clone(&rt.send_waiters);
            let temp_msg_id = temp_msg.id;
            let client_id = rt.client_id;
            let mut poll_ids = tracked_file_ids.clone();
            let cleanup_keys = path_keys.clone();
            let rt_for_wait = Arc::clone(&rt);

            let confirmed = tokio::select! {
                res = done_rx => {
                    cleanup_upload_registrations(&rt_for_wait, &poll_ids, &cleanup_keys, false).await;
                    match res {
                        Ok(Ok(msg)) => msg,
                        Ok(Err(err_msg)) => {
                            if let Some(dir) = temp_alias_dir {
                                let _ = tokio::fs::remove_dir_all(dir).await;
                            }
                            return Err(AllmountError::Provider(err_msg));
                        }
                        Err(_) => {
                            if let Some(dir) = temp_alias_dir {
                                let _ = tokio::fs::remove_dir_all(dir).await;
                            }
                            return Err(AllmountError::Provider("upload confirmation channel closed".into()));
                        }
                    }
                }
                _ = async {
                    match cancel_rx.as_mut() {
                        Some(rx) => {
                            let _ = rx.changed().await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    cleanup_upload_registrations(&rt_for_wait, &poll_ids, &cleanup_keys, true).await;
                    send_waiters.write().await.remove(&temp_msg_id);
                    let _ = functions::delete_messages(chat_id, vec![temp_msg_id], true, client_id).await;
                    if let Some(dir) = temp_alias_dir {
                        let _ = tokio::fs::remove_dir_all(dir).await;
                    }
                    return Err(AllmountError::Cancelled);
                }
                _ = async {
                    let mut ticker = tokio::time::interval(std::time::Duration::from_millis(80));
                    let mut last_sent: u64 = initial_uploaded;
                    loop {
                        tokio::select! {
                            maybe_file = file_rx.recv() => {
                                if let Some(file) = maybe_file {
                                    if !poll_ids.contains(&file.id) {
                                        poll_ids.push(file.id);
                                    }
                                    emit_upload_progress_if_advanced(
                                        &file,
                                        total_bytes,
                                        &mut last_sent,
                                        &progress_tx,
                                    );
                                } else {
                                    std::future::pending::<()>().await;
                                }
                            }
                            _ = ticker.tick() => {
                                for &fid in &poll_ids {
                                    if let Ok(TdFileEnum::File(file)) = functions::get_file(fid, client_id).await {
                                        emit_upload_progress_if_advanced(
                                            &file,
                                            total_bytes,
                                            &mut last_sent,
                                            &progress_tx,
                                        );
                                    }
                                }
                            }
                        }
                    }
                } => unreachable!(),
            };
            send_waiters.write().await.remove(&temp_msg_id);
            confirmed
        };
        if let Some(dir) = temp_alias_dir {
            let _ = tokio::fs::remove_dir_all(dir).await;
        }

        let doc = extract_document_from_message(&final_msg).ok_or_else(|| {
            AllmountError::Provider("uploaded Telegram message did not contain a document".into())
        })?;
        tracing::info!(
            target: "allmount::upload_diag",
            event_type = "tdlib_upload_confirmed",
            final_msg_id = final_msg.id,
            td_file_id = doc.document.id,
            transferred_bytes = total_bytes,
            total_bytes = total_bytes,
            remote_size = doc.document.size.max(doc.document.expected_size),
            "tdlib_upload_confirmed"
        );
        let _ = progress_tx.send(TransferProgress {
            transferred_bytes: total_bytes,
            total_bytes,
        });

        Ok(RemoteFileRef {
            message_id: final_msg.id,
            file_id: doc.document.remote.id.clone(),
            unique_id: doc.document.remote.unique_id.clone(),
            size_bytes: u64::try_from(doc.document.size.max(doc.document.expected_size))
                .unwrap_or(total_bytes),
            file_name: doc.file_name,
        })
    }

    async fn download_file_internal(
        &self,
        account_id: AccountId,
        container_id: &str,
        remote_ref: &RemoteFileRef,
        destination_path: &Path,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
        mut cancel_rx: Option<watch::Receiver<bool>>,
    ) -> Result<()> {
        if cancel_rx.as_ref().map(|r| *r.borrow()).unwrap_or(false) {
            return Err(AllmountError::Cancelled);
        }
        let rt = self.get_runtime(account_id).await?;
        let chat_id: i64 = container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid Telegram channel id".into()))?;

        // Fetch fresh message metadata so TDLib has an active local file handle.
        let TdMessageEnum::Message(msg) =
            functions::get_message(chat_id, remote_ref.message_id, rt.client_id)
                .await
                .map_err(|e| {
                    AllmountError::Provider(format!(
                        "failed to fetch Telegram message {}: {}",
                        remote_ref.message_id, e.message
                    ))
                })?;

        if let MessageContent::MessageText(text_msg) = &msg.content {
            if let Some(manifest_json) = text_msg
                .text
                .text
                .lines()
                .find_map(|l| l.trim().strip_prefix("allmount-manifest:v1:"))
            {
                if let Some(parent) = destination_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(destination_path, manifest_json.as_bytes()).await?;
                let _ = progress_tx.send(TransferProgress {
                    transferred_bytes: remote_ref.size_bytes.max(manifest_json.len() as u64),
                    total_bytes: remote_ref.size_bytes.max(manifest_json.len() as u64),
                });
                return Ok(());
            }
        }

        let doc = extract_document_from_message(&msg).ok_or_else(|| {
            AllmountError::Provider("Telegram message does not contain a document".into())
        })?;
        let td_file_id = doc.document.id;
        let expected_total = u64::try_from(doc.document.size.max(doc.document.expected_size))
            .unwrap_or(remote_ref.size_bytes);

        if doc.document.local.is_downloading_completed
            && !doc.document.local.path.is_empty()
            && Path::new(&doc.document.local.path).exists()
        {
            if let Some(parent) = destination_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::copy(&doc.document.local.path, destination_path).await?;
            if !self.auto_download_enabled.load(Ordering::Relaxed) {
                let _ = functions::delete_file(td_file_id, rt.client_id).await;
            }
            let _ = progress_tx.send(TransferProgress {
                transferred_bytes: expected_total,
                total_bytes: expected_total,
            });
            return Ok(());
        }

        let (file_tx, mut file_rx) = mpsc::unbounded_channel();
        rt.file_waiters.write().await.insert(td_file_id, file_tx);

        let TdFileEnum::File(initial_file) =
            functions::download_file(td_file_id, 32, 0, 0, false, rt.client_id)
                .await
                .map_err(|e| {
                    AllmountError::Provider(format!("Telegram download failed: {}", e.message))
                })?;

        let mut completed_path: Option<String> = if initial_file.local.is_downloading_completed
            && !initial_file.local.path.is_empty()
        {
            Some(initial_file.local.path)
        } else {
            None
        };

        if completed_path.is_none() {
            let initial_downloaded = u64::try_from(initial_file.local.downloaded_size)
                .unwrap_or(0)
                .min(expected_total);
            if initial_downloaded > 0 {
                let _ = progress_tx.send(TransferProgress {
                    transferred_bytes: initial_downloaded,
                    total_bytes: expected_total.max(1),
                });
            }
            let mut ticker = tokio::time::interval(std::time::Duration::from_millis(80));
            let mut last_sent: u64 = initial_downloaded;
            loop {
                tokio::select! {
                    maybe_file = file_rx.recv() => {
                        let Some(file) = maybe_file else { break; };
                        let total = u64::try_from(file.size.max(file.expected_size))
                            .unwrap_or(expected_total)
                            .max(expected_total);
                        let downloaded = u64::try_from(file.local.downloaded_size).unwrap_or(0).min(total);
                        if downloaded > last_sent || file.local.is_downloading_completed {
                            last_sent = if file.local.is_downloading_completed { total } else { downloaded };
                            let _ = progress_tx.send(TransferProgress {
                                transferred_bytes: last_sent,
                                total_bytes: total.max(1),
                            });
                        }
                        if file.local.is_downloading_completed && !file.local.path.is_empty() {
                            completed_path = Some(file.local.path);
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        if let Ok(TdFileEnum::File(file)) = functions::get_file(td_file_id, rt.client_id).await {
                            let total = u64::try_from(file.size.max(file.expected_size))
                                .unwrap_or(expected_total)
                                .max(expected_total);
                            let downloaded = u64::try_from(file.local.downloaded_size).unwrap_or(0).min(total);
                            if downloaded > last_sent || file.local.is_downloading_completed {
                                last_sent = if file.local.is_downloading_completed { total } else { downloaded };
                                let _ = progress_tx.send(TransferProgress {
                                    transferred_bytes: last_sent,
                                    total_bytes: total.max(1),
                                });
                            }
                            if file.local.is_downloading_completed && !file.local.path.is_empty() {
                                completed_path = Some(file.local.path);
                                break;
                            }
                        }
                    }
                    _ = async {
                        match cancel_rx.as_mut() {
                            Some(rx) => {
                                let _ = rx.changed().await;
                            }
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        rt.file_waiters.write().await.remove(&td_file_id);
                        let _ = functions::cancel_download_file(td_file_id, false, rt.client_id).await;
                        return Err(AllmountError::Cancelled);
                    }
                }
            }
        }

        rt.file_waiters.write().await.remove(&td_file_id);

        let local_src = completed_path.ok_or_else(|| {
            AllmountError::Provider("Telegram download ended without completed local file".into())
        })?;
        if let Some(parent) = destination_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::copy(&local_src, destination_path).await?;
        if !self.auto_download_enabled.load(Ordering::Relaxed) {
            // Avoid keeping duplicate copies in TDLib's internal tdlib-files directory once copied.
            let _ = functions::delete_file(td_file_id, rt.client_id).await;
        }
        let _ = progress_tx.send(TransferProgress {
            transferred_bytes: expected_total,
            total_bytes: expected_total,
        });
        Ok(())
    }
}

#[async_trait]
impl StorageProvider for TelegramProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Telegram
    }

    async fn is_account_connected(&self, account_id: AccountId) -> bool {
        if let Some(rt) = self.clients.read().await.get(&account_id) {
            return rt.status.read().await.is_connected();
        }
        false
    }

    async fn ensure_drive_container(
        &self,
        account_id: AccountId,
        drive_name: &str,
        existing_container_id: Option<&str>,
    ) -> Result<String> {
        let rt = self.get_runtime(account_id).await?;
        if let Some(existing) = existing_container_id.filter(|s| !s.trim().is_empty()) {
            let chat_id: i64 = existing.trim().parse().map_err(|_| {
                AllmountError::InvalidInput(format!("invalid Telegram channel id '{existing}'"))
            })?;
            match functions::get_chat(chat_id, rt.client_id).await {
                Ok(Chat::Chat(chat)) => {
                    if matches!(chat.r#type, ChatType::Supergroup(ref sg) if sg.is_channel) {
                        return Ok(chat.id.to_string());
                    }
                    return Ok(chat.id.to_string());
                }
                Err(err) => {
                    return Err(AllmountError::Provider(format!(
                        "unable to access Telegram storage channel {chat_id}: {}",
                        err.message
                    )));
                }
            }
        }

        let title = format!("ALLMOUNT · {drive_name}");
        let description = format!(
            "ALLMOUNT private virtual drive storage channel for '{drive_name}'. Do not delete messages managed by ALLMOUNT."
        );
        let Chat::Chat(chat) = functions::create_new_supergroup_chat(
            title,
            false,
            true,
            description,
            None,
            0,
            false,
            rt.client_id,
        )
        .await
        .map_err(|e| {
            AllmountError::Provider(format!(
                "failed to create Telegram private storage channel: {}",
                e.message
            ))
        })?;

        Ok(chat.id.to_string())
    }

    async fn ensure_folder_container(
        &self,
        account_id: AccountId,
        drive_container_id: &str,
        drive_name: &str,
        logical_path: &str,
        folder_name: &str,
    ) -> Result<Option<String>> {
        if let Ok(existing_folders) = self
            .discover_folder_containers(account_id, drive_container_id)
            .await
        {
            if let Some(found) = existing_folders
                .into_iter()
                .find(|f| f.logical_path.eq_ignore_ascii_case(logical_path))
            {
                return Ok(Some(found.container_id));
            }
        }
        let rt = self.get_runtime(account_id).await?;
        let title = format!("{drive_name} · {folder_name}");
        let meta = serde_json::json!({
            "drive": drive_container_id,
            "path": logical_path,
            "folder": folder_name,
        });
        let description = format!("allmount:folder_v1:{meta}");
        match functions::create_new_supergroup_chat(
            title,
            false,
            true,
            description,
            None,
            0,
            false,
            rt.client_id,
        )
        .await
        {
            Ok(Chat::Chat(chat)) => Ok(Some(chat.id.to_string())),
            Err(err) => {
                warn!(
                    %account_id,
                    %logical_path,
                    code = err.code,
                    message = %err.message,
                    "Could not create dedicated private channel for folder; falling back to drive channel"
                );
                Ok(None)
            }
        }
    }

    async fn create_folder_marker(
        &self,
        account_id: AccountId,
        drive_container_id: &str,
        logical_path: &str,
        folder_container_id: Option<&str>,
    ) -> Result<Option<i64>> {
        // When a dedicated Telegram channel exists for this folder, its channel description
        // already stores the drive/path metadata invisibly — avoid posting text logs in feed.
        if folder_container_id.is_some() {
            return Ok(None);
        }
        let payload = serde_json::json!({
            "path": logical_path,
            "folder": true,
            "channel": folder_container_id,
        });
        let body = format!("Folder: {logical_path}\nallmount:v1:{payload}");
        match self
            .send_text_message(account_id, drive_container_id, &body)
            .await
        {
            Ok(msg) => Ok(Some(msg.id)),
            Err(err) => {
                warn!(%account_id, %logical_path, %err, "Failed to save fallback folder marker to Telegram");
                Ok(None)
            }
        }
    }

    async fn upload_text_entry(
        &self,
        account_id: AccountId,
        container_id: &str,
        remote_file_name: &str,
        size_bytes: u64,
        body: &str,
    ) -> Result<Option<RemoteFileRef>> {
        let msg = self.send_text_message(account_id, container_id, body).await?;
        Ok(Some(RemoteFileRef {
            message_id: msg.id,
            file_id: format!("text:{}", msg.id),
            unique_id: format!("text_msg_{}", msg.id),
            size_bytes,
            file_name: remote_file_name.to_string(),
        }))
    }

    async fn discover_drive_containers(
        &self,
        account_id: AccountId,
    ) -> Result<Vec<DiscoveredContainer>> {
        let rt = self.get_runtime(account_id).await?;
        let chat_ids = load_all_channel_ids(rt.client_id).await?;

        let mut discovered = Vec::new();
        for chat_id in chat_ids {
            if let Ok(Chat::Chat(chat)) = functions::get_chat(chat_id, rt.client_id).await {
                if matches!(chat.r#type, ChatType::Supergroup(ref sg) if sg.is_channel) {
                    if let Some(drive_name) = chat.title.strip_prefix("ALLMOUNT · ") {
                        let clean = drive_name.trim();
                        if !clean.is_empty() {
                            discovered.push(DiscoveredContainer {
                                container_id: chat.id.to_string(),
                                name: clean.to_string(),
                            });
                        }
                    }
                }
            }
        }
        Ok(discovered)
    }

    async fn discover_folder_containers(
        &self,
        account_id: AccountId,
        drive_container_id: &str,
    ) -> Result<Vec<DiscoveredFolder>> {
        let rt = self.get_runtime(account_id).await?;
        let chat_ids = load_all_channel_ids(rt.client_id).await?;

        let mut folders = Vec::new();
        for chat_id in chat_ids {
            if let Ok(Chat::Chat(chat)) = functions::get_chat(chat_id, rt.client_id).await {
                if let ChatType::Supergroup(ref sg) = chat.r#type {
                    if !sg.is_channel {
                        continue;
                    }
                    if let Ok(SupergroupFullInfo::SupergroupFullInfo(info)) =
                        functions::get_supergroup_full_info(sg.supergroup_id, rt.client_id).await
                    {
                        if let Some(json_str) = info.description.trim().strip_prefix("allmount:folder_v1:") {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) {
                                let matches_drive = v
                                    .get("drive")
                                    .and_then(|s| s.as_str())
                                    .map(|d| d == drive_container_id)
                                    .unwrap_or(false);
                                if !matches_drive {
                                    continue;
                                }
                                if let Some(logical_path) = v.get("path").and_then(|s| s.as_str()) {
                                    let name = v
                                        .get("folder")
                                        .and_then(|s| s.as_str())
                                        .filter(|s| !s.is_empty())
                                        .or_else(|| logical_path.rsplit('/').next())
                                        .unwrap_or("Folder")
                                        .to_string();
                                    folders.push(DiscoveredFolder {
                                        container_id: chat.id.to_string(),
                                        logical_path: logical_path.to_string(),
                                        name,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(folders)
    }

    async fn update_remote_metadata(
        &self,
        account_id: AccountId,
        container_id: &str,
        message_id: i64,
        caption_metadata: &str,
    ) -> Result<()> {
        let rt = self.get_runtime(account_id).await?;
        let chat_id: i64 = container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid Telegram channel id".into()))?;
        if let Ok(TdMessageEnum::Message(msg)) =
            functions::get_message(chat_id, message_id, rt.client_id).await
        {
            if let MessageContent::MessageText(existing_text) = &msg.content {
                let mut updated = caption_metadata.to_string();
                if let Some(manifest_line) = existing_text
                    .text
                    .text
                    .lines()
                    .find(|l| l.trim().starts_with("allmount-manifest:v1:"))
                {
                    updated.push('\n');
                    updated.push_str(manifest_line.trim());
                }
                let content = InputMessageContent::InputMessageText(InputMessageText {
                    text: FormattedText {
                        text: updated,
                        entities: vec![],
                    },
                    link_preview_options: None,
                    clear_draft: false,
                });
                functions::edit_message_text(chat_id, message_id, content, rt.client_id)
                    .await
                    .map_err(|e| {
                        AllmountError::Provider(format!(
                            "failed to update remote text metadata for message {message_id}: {}",
                            e.message
                        ))
                    })?;
                return Ok(());
            }
        }
        functions::edit_message_caption(
            chat_id,
            message_id,
            Some(FormattedText {
                text: caption_metadata.to_string(),
                entities: vec![],
            }),
            false,
            rt.client_id,
        )
        .await
        .map_err(|e| {
            AllmountError::Provider(format!(
                "failed to update remote metadata for message {message_id}: {}",
                e.message
            ))
        })?;
        Ok(())
    }

    async fn rename_folder_container(
        &self,
        account_id: AccountId,
        folder_container_id: &str,
        new_title: &str,
    ) -> Result<()> {
        let rt = self.get_runtime(account_id).await?;
        let chat_id: i64 = folder_container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid Telegram channel id".into()))?;
        if let Err(err) = functions::set_chat_title(chat_id, new_title.to_string(), rt.client_id).await {
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            functions::set_chat_title(chat_id, new_title.to_string(), rt.client_id)
                .await
                .map_err(|_| {
                    AllmountError::Provider(format!(
                        "failed to rename Telegram channel {chat_id}: {}",
                        err.message
                    ))
                })?;
        }
        Ok(())
    }

    async fn update_folder_container_meta(
        &self,
        account_id: AccountId,
        folder_container_id: &str,
        drive_container_id: &str,
        logical_path: &str,
        folder_name: &str,
        new_title: &str,
    ) -> Result<()> {
        self.rename_folder_container(account_id, folder_container_id, new_title)
            .await?;
        let rt = self.get_runtime(account_id).await?;
        if let Ok(chat_id) = folder_container_id.parse::<i64>() {
            let meta = serde_json::json!({
                "drive": drive_container_id,
                "path": logical_path,
                "folder": folder_name,
            });
            let desc = format!("allmount:folder_v1:{meta}");
            let _ = functions::set_chat_description(chat_id, desc, rt.client_id).await;
        }
        Ok(())
    }

    async fn upload_file(
        &self,
        account_id: AccountId,
        container_id: &str,
        local_path: &Path,
        remote_file_name: &str,
        caption_metadata: &str,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
    ) -> Result<RemoteFileRef> {
        self.upload_file_internal(
            account_id,
            container_id,
            local_path,
            remote_file_name,
            caption_metadata,
            progress_tx,
            None,
        )
        .await
    }

    async fn upload_file_cancellable(
        &self,
        account_id: AccountId,
        container_id: &str,
        local_path: &Path,
        remote_file_name: &str,
        caption_metadata: &str,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<RemoteFileRef> {
        self.upload_file_internal(
            account_id,
            container_id,
            local_path,
            remote_file_name,
            caption_metadata,
            progress_tx,
            Some(cancel_rx),
        )
        .await
    }

    async fn download_file(
        &self,
        account_id: AccountId,
        container_id: &str,
        remote_ref: &RemoteFileRef,
        destination_path: &Path,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
    ) -> Result<()> {
        self.download_file_internal(
            account_id,
            container_id,
            remote_ref,
            destination_path,
            progress_tx,
            None,
        )
        .await
    }

    async fn download_file_cancellable(
        &self,
        account_id: AccountId,
        container_id: &str,
        remote_ref: &RemoteFileRef,
        destination_path: &Path,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<()> {
        self.download_file_internal(
            account_id,
            container_id,
            remote_ref,
            destination_path,
            progress_tx,
            Some(cancel_rx),
        )
        .await
    }

    async fn delete_remote_file(
        &self,
        account_id: AccountId,
        container_id: &str,
        message_id: i64,
    ) -> Result<()> {
        let rt = self.get_runtime(account_id).await?;
        let chat_id: i64 = container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid Telegram channel id".into()))?;
        functions::delete_messages(chat_id, vec![message_id], true, rt.client_id)
            .await
            .map_err(|e| {
                AllmountError::Provider(format!(
                    "failed to delete Telegram message {message_id}: {}",
                    e.message
                ))
            })?;
        Ok(())
    }

    async fn delete_folder_container(
        &self,
        account_id: AccountId,
        folder_container_id: &str,
    ) -> Result<()> {
        let rt = self.get_runtime(account_id).await?;
        let chat_id: i64 = folder_container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid Telegram channel id".into()))?;
        let _ = functions::get_chat(chat_id, rt.client_id).await;
        if let Err(err) = functions::delete_chat(chat_id, rt.client_id).await {
            let _ = functions::set_chat_description(chat_id, String::new(), rt.client_id).await;
            let _ = functions::delete_chat_history(chat_id, true, true, rt.client_id).await;
            functions::leave_chat(chat_id, rt.client_id)
                .await
                .map_err(|e2| {
                    AllmountError::Provider(format!(
                        "failed to remove Telegram folder channel {chat_id}: {} / {}",
                        err.message, e2.message
                    ))
                })?;
        }
        Ok(())
    }

    async fn move_remote_file(
        &self,
        account_id: AccountId,
        from_container_id: &str,
        to_container_id: &str,
        message_id: i64,
    ) -> Result<Option<RemoteFileRef>> {
        if from_container_id == to_container_id {
            return Ok(None);
        }
        let rt = self.get_runtime(account_id).await?;
        let from_chat_id: i64 = from_container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid source Telegram channel id".into()))?;
        let to_chat_id: i64 = to_container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid target Telegram channel id".into()))?;

        let _ = functions::get_chat(from_chat_id, rt.client_id).await;
        let _ = functions::get_chat(to_chat_id, rt.client_id).await;

        let Messages::Messages(forwarded) = functions::forward_messages(
            to_chat_id,
            None,
            from_chat_id,
            vec![message_id],
            None,
            true,
            false,
            rt.client_id,
        )
        .await
        .map_err(|e| AllmountError::Provider(format!("Telegram move failed: {}", e.message)))?;

        let Some(temp_msg) = forwarded.messages.into_iter().flatten().next() else {
            return Ok(None);
        };
        let final_msg = if temp_msg.sending_state.is_none() {
            temp_msg
        } else {
            let (done_tx, done_rx) = oneshot::channel();
            // Drop the `send_results` write guard before the `else` block. In Rust 2021 a
            // temporary created in an `if let` scrutinee lives until the end of the whole
            // statement, so re-locking `send_results` inside `else` would self-deadlock.
            let early_result = rt.send_results.write().await.remove(&temp_msg.id);
            if let Some(early) = early_result {
                let _ = done_tx.send(early);
            } else {
                rt.send_waiters.write().await.insert(temp_msg.id, done_tx);
                let late_result = rt.send_results.write().await.remove(&temp_msg.id);
                if let Some(early) = late_result {
                    if let Some(tx) = rt.send_waiters.write().await.remove(&temp_msg.id) {
                        let _ = tx.send(early);
                    }
                }
            }
            let msg = match tokio::time::timeout(std::time::Duration::from_secs(20), done_rx).await {
                Ok(Ok(Ok(m))) => m,
                _ => {
                    rt.send_waiters.write().await.remove(&temp_msg.id);
                    return Ok(None);
                }
            };
            rt.send_waiters.write().await.remove(&temp_msg.id);
            msg
        };

        let _ = functions::delete_messages(from_chat_id, vec![message_id], true, rt.client_id).await;
        if let Some(doc) = extract_document_from_message(&final_msg) {
            return Ok(Some(RemoteFileRef {
                message_id: final_msg.id,
                file_id: doc.document.remote.id.clone(),
                unique_id: doc.document.remote.unique_id.clone(),
                size_bytes: u64::try_from(doc.document.size.max(doc.document.expected_size))
                    .unwrap_or(0),
                file_name: doc.file_name,
            }));
        }
        Ok(Some(RemoteFileRef {
            message_id: final_msg.id,
            file_id: format!("text:{}", final_msg.id),
            unique_id: format!("text_msg_{}", final_msg.id),
            size_bytes: 0,
            file_name: String::new(),
        }))
    }

    async fn list_remote_entries(
        &self,
        account_id: AccountId,
        container_id: &str,
    ) -> Result<Vec<RemoteEntry>> {
        let rt = self.get_runtime(account_id).await?;
        let chat_id: i64 = container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid Telegram channel id".into()))?;

        let _ = functions::open_chat(chat_id, rt.client_id).await;

        let mut entries = Vec::new();
        let mut from_message_id: i64 = 0;
        let mut empty_retries = 0u8;

        for _ in 0..30 {
            let Messages::Messages(batch) =
                functions::get_chat_history(chat_id, from_message_id, 0, 100, false, rt.client_id)
                    .await
                    .map_err(|e| {
                        AllmountError::Provider(format!(
                            "failed to fetch Telegram channel history: {}",
                            e.message
                        ))
                    })?;

            if batch.messages.is_empty() && entries.is_empty() && empty_retries < 5 {
                empty_retries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                continue;
            }

            let mut last_id = None;
            for msg_opt in batch.messages {
                let Some(msg) = msg_opt else { continue };
                last_id = Some(msg.id);
                match &msg.content {
                    MessageContent::MessageDocument(doc_msg) => {
                        let meta = parse_allmount_caption(&doc_msg.caption.text);
                        if meta.is_chunk_part {
                            continue;
                        }
                        if !meta.is_folder_marker
                            && is_internal_metadata_name(&doc_msg.document.file_name)
                        {
                            continue;
                        }
                        let raw_size = u64::try_from(
                            doc_msg
                                .document
                                .document
                                .size
                                .max(doc_msg.document.document.expected_size),
                        )
                        .unwrap_or(0);
                        let resolved_size = if meta.is_empty_file {
                            0
                        } else if meta.is_chunked {
                            meta.declared_size.unwrap_or(raw_size)
                        } else {
                            raw_size
                        };
                        let resolved_name = meta
                            .path
                            .as_deref()
                            .and_then(|p| p.rsplit('/').next())
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| doc_msg.document.file_name.clone());
                        if !meta.is_folder_marker && is_internal_metadata_name(&resolved_name) {
                            continue;
                        }
                        entries.push(RemoteEntry {
                            file_ref: RemoteFileRef {
                                message_id: msg.id,
                                file_id: doc_msg.document.document.remote.id.clone(),
                                unique_id: doc_msg.document.document.remote.unique_id.clone(),
                                size_bytes: resolved_size,
                                file_name: resolved_name,
                            },
                            logical_path: meta.path,
                            blake3_hash: meta.blake3_hash,
                            is_folder_marker: meta.is_folder_marker,
                            folder_container_id: meta.folder_container_id,
                            is_empty_file: meta.is_empty_file,
                            is_chunked: meta.is_chunked,
                            timestamp: i64::from(msg.date),
                        });
                    }
                    MessageContent::MessageText(text_msg) => {
                        let meta = parse_allmount_caption(&text_msg.text.text);
                        if meta.is_chunk_part || (!meta.is_folder_marker && meta.path.is_none()) {
                            continue;
                        }
                        let resolved_name = meta
                            .path
                            .as_deref()
                            .and_then(|p| p.rsplit('/').next())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("entry")
                            .to_string();
                        if !meta.is_folder_marker && is_internal_metadata_name(&resolved_name) {
                            continue;
                        }
                        entries.push(RemoteEntry {
                            file_ref: RemoteFileRef {
                                message_id: msg.id,
                                file_id: format!("text:{}", msg.id),
                                unique_id: format!("text_msg_{}", msg.id),
                                size_bytes: meta.declared_size.unwrap_or(0),
                                file_name: resolved_name,
                            },
                            logical_path: meta.path,
                            blake3_hash: meta.blake3_hash,
                            is_folder_marker: meta.is_folder_marker,
                            folder_container_id: meta.folder_container_id,
                            is_empty_file: meta.is_empty_file,
                            is_chunked: meta.is_chunked,
                            timestamp: i64::from(msg.date),
                        });
                    }
                    _ => {}
                }
            }
            match last_id {
                Some(id) if id != from_message_id => from_message_id = id,
                _ => break,
            }
        }

        let _ = functions::close_chat(chat_id, rt.client_id).await;
        Ok(entries)
    }
}

async fn load_all_channel_ids(client_id: i32) -> Result<Vec<i64>> {
    let mut all_ids = Vec::new();
    for chat_list_kind in [ChatList::Main, ChatList::Archive] {
        for _ in 0..15 {
            match functions::load_chats(Some(chat_list_kind.clone()), 200, client_id).await {
                Ok(_) => {}
                Err(_) => break,
            }
        }
        if let Ok(Chats::Chats(chats)) =
            functions::get_chats(Some(chat_list_kind), 200, client_id).await
        {
            for cid in chats.chat_ids {
                if !all_ids.contains(&cid) {
                    all_ids.push(cid);
                }
            }
        }
    }
    if all_ids.is_empty() {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let _ = functions::load_chats(Some(ChatList::Main), 200, client_id).await;
        if let Ok(Chats::Chats(chats)) =
            functions::get_chats(Some(ChatList::Main), 200, client_id).await
        {
            all_ids = chats.chat_ids;
        }
    }
    Ok(all_ids)
}

fn extract_document_from_message(msg: &TdMessage) -> Option<tdlib_rs::types::Document> {
    match &msg.content {
        MessageContent::MessageDocument(doc) => Some(doc.document.clone()),
        _ => None,
    }
}

fn render_qr_svg(link: &str) -> String {
    match QrCode::new(link.as_bytes()) {
        Ok(code) => {
            let raw = code
                .render::<svg::Color>()
                .min_dimensions(220, 220)
                .dark_color(svg::Color("#000000"))
                .light_color(svg::Color("#ffffff"))
                .build();
            if let Some(idx) = raw.find("<svg") {
                raw[idx..].to_string()
            } else {
                raw
            }
        }
        Err(_) => String::new(),
    }
}

fn mask_phone(phone: &str) -> String {
    let digits: Vec<char> = phone.chars().collect();
    if digits.len() <= 4 {
        return "••••".to_string();
    }
    let prefix_len = digits.len().min(3);
    let suffix_len = 4;
    let prefix: String = digits[..prefix_len].iter().collect();
    let suffix: String = digits[digits.len().saturating_sub(suffix_len)..]
        .iter()
        .collect();
    format!("{prefix}••••{suffix}")
}

struct ParsedCaption {
    path: Option<String>,
    blake3_hash: Option<String>,
    is_folder_marker: bool,
    folder_container_id: Option<String>,
    is_empty_file: bool,
    is_chunk_part: bool,
    is_chunked: bool,
    declared_size: Option<u64>,
}

fn parse_allmount_caption(caption: &str) -> ParsedCaption {
    let json_line = caption
        .lines()
        .find_map(|line| line.trim().strip_prefix("allmount:v1:"))
        .or_else(|| caption.strip_prefix("allmount:v1:"));
    if let Some(json_part) = json_line {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_part) {
            return ParsedCaption {
                path: v
                    .get("path")
                    .and_then(|s| s.as_str())
                    .map(|s| s.to_string()),
                blake3_hash: v
                    .get("blake3")
                    .and_then(|s| s.as_str())
                    .map(|s| s.to_string()),
                is_folder_marker: v.get("folder").and_then(|b| b.as_bool()).unwrap_or(false),
                folder_container_id: v
                    .get("channel")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
                is_empty_file: v.get("empty").and_then(|b| b.as_bool()).unwrap_or(false),
                is_chunk_part: v.get("chunk").and_then(|b| b.as_bool()).unwrap_or(false),
                is_chunked: v.get("chunked").and_then(|b| b.as_bool()).unwrap_or(false),
                declared_size: v.get("size").and_then(|n| n.as_u64()),
            };
        }
    }
    let clean_path = caption
        .lines()
        .find_map(|l| l.trim().strip_prefix("Path:"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let clean_name = caption
        .lines()
        .find_map(|l| l.trim().strip_prefix("Name:"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    ParsedCaption {
        path: clean_path.or(clean_name),
        blake3_hash: None,
        is_folder_marker: false,
        folder_container_id: None,
        is_empty_file: false,
        is_chunk_part: false,
        is_chunked: false,
        declared_size: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save_telegram_api_credentials;
    use allmount_core::AppPaths;

    #[test]
    fn renders_monochrome_qr_svg() {
        let svg_out = render_qr_svg("tg://login?token=example123");
        assert!(svg_out.starts_with("<svg"));
        assert!(svg_out.contains("#000000"));
        assert!(svg_out.contains("#ffffff"));
    }

    #[test]
    fn masks_phone_safely() {
        assert_eq!(mask_phone("+919876543210"), "+91••••3210");
        assert_eq!(mask_phone("1234"), "••••");
    }

    #[test]
    fn normalizes_local_upload_path_keys() {
        assert_eq!(
            normalize_local_path_key(Path::new(r"\\?\C:\Users\Demo\Video.mp4")),
            if cfg!(windows) {
                "c:/users/demo/video.mp4"
            } else {
                "C:/Users/Demo/Video.mp4"
            }
        );
    }

    #[tokio::test]
    async fn tdlib_session_transitions_from_connecting() {
        let base = std::env::temp_dir().join(format!("allmount-td-test-{}", uuid::Uuid::new_v4()));
        let paths = AppPaths::new(base.clone());
        paths.ensure_dirs().unwrap();
        save_telegram_api_credentials(
            &paths.secrets_dir,
            123456,
            SecretString::new("0123456789abcdef0123456789abcdef".to_string()),
        )
        .unwrap();

        let (tx, mut rx) = broadcast::channel(32);
        let provider = TelegramProvider::new(paths.clone(), tx);
        let acc_id = AccountId::new();
        let rec = AccountRecord {
            id: acc_id,
            provider: ProviderKind::Telegram,
            display_name: "Test".into(),
            username: None,
            phone_masked: None,
            telegram_user_id: None,
            session_dir: paths.account_session_dir(acc_id),
            status: AccountStatus::Connecting,
            created_at: Utc::now(),
            last_connected_at: None,
        };

        let started = provider
            .start_account_session(
                rec,
                AccountAuthMethod::PhoneNumber,
                Some("+15551234567".into()),
                false,
            )
            .await
            .unwrap();
        assert!(matches!(started.status, AccountStatus::Connecting));

        let mut saw_transition = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await {
                Ok(Ok(AllmountEvent::AccountUpdated(a))) => {
                    if !matches!(a.status, AccountStatus::Connecting) {
                        saw_transition = true;
                        break;
                    }
                }
                Ok(Ok(_)) => {}
                Ok(Err(_)) | Err(_) => {}
            }
        }
        let _ = provider.disconnect_account(acc_id).await;
        let _ = std::fs::remove_dir_all(&base);
        assert!(saw_transition, "TDLib stayed stuck in Connecting!");
    }

    #[tokio::test]
    async fn detects_duplicate_telegram_user_across_accounts() {
        let base = std::env::temp_dir().join(format!("allmount-dup-test-{}", uuid::Uuid::new_v4()));
        let paths = AppPaths::new(base.clone());
        let (tx, _rx) = broadcast::channel(8);
        let provider = TelegramProvider::new(paths.clone(), tx);

        let existing_id = AccountId::new();
        let candidate_id = AccountId::new();
        provider.account_snapshots.write().await.insert(
            existing_id,
            AccountRecord {
                id: existing_id,
                provider: ProviderKind::Telegram,
                display_name: "Primary Account".into(),
                username: None,
                phone_masked: None,
                telegram_user_id: Some(777_888),
                session_dir: paths.account_session_dir(existing_id),
                status: AccountStatus::Connected,
                created_at: Utc::now(),
                last_connected_at: None,
            },
        );

        let dup = TelegramProvider::find_duplicate_owner(
            777_888,
            candidate_id,
            &provider.account_snapshots,
            &provider.duplicate_lookup,
        )
        .await;
        assert_eq!(dup.as_deref(), Some("Primary Account"));

        // Reconnecting the same AccountId must not trigger a duplicate error.
        let self_check = TelegramProvider::find_duplicate_owner(
            777_888,
            existing_id,
            &provider.account_snapshots,
            &provider.duplicate_lookup,
        )
        .await;
        assert!(self_check.is_none());

        provider.set_auto_download_enabled(true).await;
        assert!(provider.is_auto_download_enabled());
        provider.set_auto_download_enabled(false).await;
        assert!(!provider.is_auto_download_enabled());
    }
}
