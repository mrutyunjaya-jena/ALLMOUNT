use crate::credentials::load_telegram_api_credentials;
use crate::dispatcher::TdlibDispatcher;
use allmount_core::{
    AccountAuthMethod, AccountId, AccountRecord, AccountStatus, AllmountError, AllmountEvent,
    AppPaths, ProviderKind, RemoteEntry, RemoteFileRef, Result, StorageProvider, TransferProgress,
};
use allmount_security::SecretString;
use async_trait::async_trait;
use chrono::Utc;
use qrcode::render::svg;
use qrcode::QrCode;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tdlib_rs::enums::{
    AuthenticationCodeType, AuthorizationState, Chat, ChatType, File as TdFileEnum, InputFile,
    InputMessageContent, Message as TdMessageEnum, MessageContent, Messages, Update,
    User as TdUserEnum,
};
use tdlib_rs::functions;
use tdlib_rs::types::{
    File as TdFile, FormattedText, InputFileLocal, InputMessageDocument, Message as TdMessage,
};
use tokio::sync::{broadcast, mpsc, oneshot, RwLock};
use tracing::{debug, info, warn};

const TELEGRAM_MAX_DOCUMENT_BYTES: u64 = 2_000_000_000;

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
    file_waiters: Arc<RwLock<HashMap<i32, mpsc::UnboundedSender<TdFile>>>>,
    send_waiters: Arc<RwLock<HashMap<i64, oneshot::Sender<std::result::Result<TdMessage, String>>>>>,
}

pub struct TelegramProvider {
    paths: AppPaths,
    event_tx: broadcast::Sender<AllmountEvent>,
    clients: Arc<RwLock<HashMap<AccountId, Arc<ClientRuntime>>>>,
    account_snapshots: Arc<RwLock<HashMap<AccountId, AccountRecord>>>,
}

impl TelegramProvider {
    pub fn new(paths: AppPaths, event_tx: broadcast::Sender<AllmountEvent>) -> Self {
        Self {
            paths,
            event_tx,
            clients: Arc::new(RwLock::new(HashMap::new())),
            account_snapshots: Arc::new(RwLock::new(HashMap::new())),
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
            file_waiters: Arc::new(RwLock::new(HashMap::new())),
            send_waiters: Arc::new(RwLock::new(HashMap::new())),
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
        let event_tx = self.event_tx.clone();
        let rt_clone = Arc::clone(&runtime);
        let db_dir_str = db_dir.to_string_lossy().to_string();
        let files_dir_str = files_dir.to_string_lossy().to_string();

        tokio::spawn(async move {
            let _ = functions::set_log_verbosity_level(1, client_id).await;

            while let Some(update) = rx.recv().await {
                match update {
                    Update::AuthorizationState(auth_update) => {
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
                            &event_tx,
                        )
                        .await;
                    }
                    Update::File(file_update) => {
                        let file = file_update.file;
                        let tx_opt = rt_clone.file_waiters.read().await.get(&file.id).cloned();
                        if let Some(tx) = tx_opt {
                            let _ = tx.send(file);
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
                        }
                    }
                    Update::MessageSendFailed(failed) => {
                        let waiter = rt_clone
                            .send_waiters
                            .write()
                            .await
                            .remove(&failed.old_message_id);
                        if let Some(tx) = waiter {
                            let _ = tx.send(Err(format!(
                                "Telegram message send failed ({}): {}",
                                failed.error.code, failed.error.message
                            )));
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
                if let Some(mut acc) = updated {
                    acc.status = AccountStatus::Connected;
                    *runtime.status.write().await = AccountStatus::Connected;
                    snapshots.write().await.insert(account_id, acc.clone());
                    let _ = event_tx.send(AllmountEvent::AccountUpdated(acc));
                }
                info!(%account_id, "Telegram account authenticated and ready");
            }
            AuthorizationState::Closed | AuthorizationState::LoggingOut => {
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
            let _ = functions::close(rt.client_id).await;
            TdlibDispatcher::global().unregister_client(rt.client_id);
        }
        if let Some(acc) = self.account_snapshots.write().await.get_mut(&account_id) {
            acc.status = AccountStatus::Disconnected;
            let _ = self
                .event_tx
                .send(AllmountEvent::AccountUpdated(acc.clone()));
        }
        Ok(())
    }

    pub async fn logout_account(&self, account_id: AccountId) -> Result<()> {
        if let Some(rt) = self.clients.write().await.remove(&account_id) {
            let _ = functions::log_out(rt.client_id).await;
            TdlibDispatcher::global().unregister_client(rt.client_id);
        }
        Ok(())
    }

    pub async fn get_account_snapshot(&self, account_id: AccountId) -> Option<AccountRecord> {
        self.account_snapshots.read().await.get(&account_id).cloned()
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

    async fn upload_file(
        &self,
        account_id: AccountId,
        container_id: &str,
        local_path: &Path,
        _remote_file_name: &str,
        caption_metadata: &str,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
    ) -> Result<RemoteFileRef> {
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

        let content = InputMessageContent::InputMessageDocument(InputMessageDocument {
            document: InputFile::Local(InputFileLocal {
                path: local_path.to_string_lossy().to_string(),
            }),
            thumbnail: None,
            disable_content_type_detection: true,
            caption: Some(FormattedText {
                text: caption_metadata.to_string(),
                entities: vec![],
            }),
        });

        let TdMessageEnum::Message(temp_msg) =
            functions::send_message(chat_id, None, None, None, content, rt.client_id)
                .await
                .map_err(|e| {
                    AllmountError::Provider(format!("Telegram upload initiation failed: {}", e.message))
                })?;

        let temp_file_id = extract_document_from_message(&temp_msg).map(|d| d.document.id);
        let (done_tx, done_rx) = oneshot::channel();
        rt.send_waiters.write().await.insert(temp_msg.id, done_tx);

        let (file_tx, mut file_rx) = mpsc::unbounded_channel();
        if let Some(fid) = temp_file_id {
            rt.file_waiters.write().await.insert(fid, file_tx);
        }

        let total_bytes = metadata.len();
        let file_waiters = Arc::clone(&rt.file_waiters);
        let send_waiters = Arc::clone(&rt.send_waiters);
        let temp_msg_id = temp_msg.id;

        let final_msg = tokio::select! {
            res = done_rx => {
                if let Some(fid) = temp_file_id {
                    file_waiters.write().await.remove(&fid);
                }
                match res {
                    Ok(Ok(msg)) => msg,
                    Ok(Err(err_msg)) => return Err(AllmountError::Provider(err_msg)),
                    Err(_) => return Err(AllmountError::Provider("upload confirmation channel closed".into())),
                }
            }
            _ = async {
                while let Some(file) = file_rx.recv().await {
                    let uploaded = u64::try_from(file.remote.uploaded_size).unwrap_or(0);
                    let total = u64::try_from(file.size.max(file.expected_size)).unwrap_or(total_bytes);
                    let _ = progress_tx.send(TransferProgress {
                        transferred_bytes: uploaded.min(total),
                        total_bytes: total.max(1),
                    });
                }
                std::future::pending::<()>().await
            } => unreachable!(),
        };
        send_waiters.write().await.remove(&temp_msg_id);

        let doc = extract_document_from_message(&final_msg).ok_or_else(|| {
            AllmountError::Provider("uploaded Telegram message did not contain a document".into())
        })?;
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

    async fn download_file(
        &self,
        account_id: AccountId,
        container_id: &str,
        remote_ref: &RemoteFileRef,
        destination_path: &Path,
        progress_tx: mpsc::UnboundedSender<TransferProgress>,
    ) -> Result<()> {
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
            while let Some(file) = file_rx.recv().await {
                let downloaded = u64::try_from(file.local.downloaded_size).unwrap_or(0);
                let total =
                    u64::try_from(file.size.max(file.expected_size)).unwrap_or(expected_total);
                let _ = progress_tx.send(TransferProgress {
                    transferred_bytes: downloaded.min(total),
                    total_bytes: total.max(1),
                });
                if file.local.is_downloading_completed && !file.local.path.is_empty() {
                    completed_path = Some(file.local.path);
                    break;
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
        let _ = progress_tx.send(TransferProgress {
            transferred_bytes: expected_total,
            total_bytes: expected_total,
        });
        Ok(())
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

    async fn list_remote_entries(
        &self,
        account_id: AccountId,
        container_id: &str,
    ) -> Result<Vec<RemoteEntry>> {
        let rt = self.get_runtime(account_id).await?;
        let chat_id: i64 = container_id
            .parse()
            .map_err(|_| AllmountError::InvalidInput("invalid Telegram channel id".into()))?;

        let mut entries = Vec::new();
        let mut from_message_id: i64 = 0;

        for _ in 0..20 {
            let Messages::Messages(batch) =
                functions::get_chat_history(chat_id, from_message_id, 0, 100, false, rt.client_id)
                    .await
                    .map_err(|e| {
                        AllmountError::Provider(format!(
                            "failed to fetch Telegram channel history: {}",
                            e.message
                        ))
                    })?;

            let mut last_id = None;
            for msg_opt in batch.messages {
                let Some(msg) = msg_opt else { continue };
                last_id = Some(msg.id);
                if let MessageContent::MessageDocument(doc_msg) = &msg.content {
                    let (logical_path, blake3_hash, is_folder_marker) =
                        parse_allmount_caption(&doc_msg.caption.text);
                    entries.push(RemoteEntry {
                        file_ref: RemoteFileRef {
                            message_id: msg.id,
                            file_id: doc_msg.document.document.remote.id.clone(),
                            unique_id: doc_msg.document.document.remote.unique_id.clone(),
                            size_bytes: u64::try_from(
                                doc_msg
                                    .document
                                    .document
                                    .size
                                    .max(doc_msg.document.document.expected_size),
                            )
                            .unwrap_or(0),
                            file_name: doc_msg.document.file_name.clone(),
                        },
                        logical_path,
                        blake3_hash,
                        is_folder_marker,
                        timestamp: i64::from(msg.date),
                    });
                }
            }
            match last_id {
                Some(id) if id != from_message_id => from_message_id = id,
                _ => break,
            }
        }

        Ok(entries)
    }
}

fn extract_document_from_message(msg: &TdMessage) -> Option<tdlib_rs::types::Document> {
    match &msg.content {
        MessageContent::MessageDocument(doc) => Some(doc.document.clone()),
        _ => None,
    }
}

fn render_qr_svg(link: &str) -> String {
    match QrCode::new(link.as_bytes()) {
        Ok(code) => code
            .render::<svg::Color>()
            .min_dimensions(220, 220)
            .dark_color(svg::Color("#000000"))
            .light_color(svg::Color("#ffffff"))
            .build(),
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

fn parse_allmount_caption(caption: &str) -> (Option<String>, Option<String>, bool) {
    if let Some(json_part) = caption.strip_prefix("allmount:v1:") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_part) {
            let path = v
                .get("path")
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());
            let hash = v
                .get("blake3")
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());
            let folder = v.get("folder").and_then(|b| b.as_bool()).unwrap_or(false);
            return (path, hash, folder);
        }
    }
    (None, None, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_monochrome_qr_svg() {
        let svg_out = render_qr_svg("tg://login?token=example123");
        assert!(svg_out.contains("<svg"));
        assert!(svg_out.contains("#000000"));
        assert!(svg_out.contains("#ffffff"));
    }

    #[test]
    fn masks_phone_safely() {
        assert_eq!(mask_phone("+919876543210"), "+91••••3210");
        assert_eq!(mask_phone("1234"), "••••");
    }
}
