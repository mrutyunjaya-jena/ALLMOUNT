use allmount_core::{AllmountError, Result, TelegramApiCredentialStatus};
use allmount_security::{delete_sealed_secret, load_sealed_secret, save_sealed_secret, SecretString};
use serde::{Deserialize, Serialize};
use std::path::Path;

const SECRET_KEY: &str = "telegram_api_credentials";

#[derive(Clone, Serialize, Deserialize)]
pub struct TelegramApiCredentials {
    pub api_id: i32,
    pub api_hash: SecretString,
}

impl std::fmt::Debug for TelegramApiCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramApiCredentials")
            .field("api_id", &self.api_id)
            .field("api_hash", &"[REDACTED]")
            .finish()
    }
}

pub fn load_telegram_api_credentials(secrets_dir: &Path) -> Result<(TelegramApiCredentials, &'static str)> {
    if let (Ok(id_str), Ok(hash_str)) = (
        std::env::var("ALLMOUNT_TELEGRAM_API_ID"),
        std::env::var("ALLMOUNT_TELEGRAM_API_HASH"),
    ) {
        let api_id: i32 = id_str.trim().parse().map_err(|_| {
            AllmountError::InvalidInput("ALLMOUNT_TELEGRAM_API_ID must be an integer".into())
        })?;
        let hash = hash_str.trim().to_string();
        if api_id > 0 && !hash.is_empty() {
            return Ok((
                TelegramApiCredentials {
                    api_id,
                    api_hash: SecretString::new(hash),
                },
                "environment",
            ));
        }
    }

    if let Some(bytes) = load_sealed_secret(secrets_dir, SECRET_KEY)? {
        let creds: TelegramApiCredentials = serde_json::from_slice(&bytes)
            .map_err(|e| AllmountError::Security(format!("corrupt telegram credentials: {e}")))?;
        return Ok((creds, "dpapi"));
    }

    if let (Some(id_str), Some(hash_str)) = (
        option_env!("ALLMOUNT_TELEGRAM_API_ID"),
        option_env!("ALLMOUNT_TELEGRAM_API_HASH"),
    ) {
        if let Ok(api_id) = id_str.trim().parse::<i32>() {
            let hash = hash_str.trim().to_string();
            if api_id > 0 && !hash.is_empty() {
                return Ok((
                    TelegramApiCredentials {
                        api_id,
                        api_hash: SecretString::new(hash),
                    },
                    "build_env",
                ));
            }
        }
    }

    Err(AllmountError::MissingTelegramApiCredentials)
}

pub fn save_telegram_api_credentials(
    secrets_dir: &Path,
    api_id: i32,
    api_hash: SecretString,
) -> Result<()> {
    if api_id <= 0 || api_hash.is_empty() {
        return Err(AllmountError::InvalidInput(
            "Telegram api_id must be positive and api_hash must not be empty".into(),
        ));
    }
    let creds = TelegramApiCredentials { api_id, api_hash };
    let json = serde_json::to_vec(&creds)
        .map_err(|e| AllmountError::Security(format!("failed to serialize credentials: {e}")))?;
    save_sealed_secret(secrets_dir, SECRET_KEY, &json)
}

pub fn clear_telegram_api_credentials(secrets_dir: &Path) -> Result<()> {
    delete_sealed_secret(secrets_dir, SECRET_KEY)
}

pub fn get_telegram_api_credential_status(secrets_dir: &Path) -> TelegramApiCredentialStatus {
    match load_telegram_api_credentials(secrets_dir) {
        Ok((creds, source)) => {
            let id_str = creds.api_id.to_string();
            let masked = if id_str.len() > 4 {
                format!("{}••••", &id_str[..2])
            } else {
                "••••".to_string()
            };
            TelegramApiCredentialStatus {
                configured: true,
                source: source.to_string(),
                api_id_masked: Some(masked),
            }
        }
        Err(_) => TelegramApiCredentialStatus {
            configured: false,
            source: "none".to_string(),
            api_id_masked: None,
        },
    }
}
