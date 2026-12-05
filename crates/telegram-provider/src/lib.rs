//! Telegram storage & authentication provider backed by TDLib (`tdlib-rs`).

pub mod credentials;
pub mod dispatcher;
pub mod provider;

pub use credentials::{
    clear_telegram_api_credentials, get_telegram_api_credential_status,
    load_telegram_api_credentials, save_telegram_api_credentials, TelegramApiCredentials,
};
pub use provider::TelegramProvider;
