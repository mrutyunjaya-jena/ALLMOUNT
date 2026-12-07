use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use uuid::Uuid;

macro_rules! define_id {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }

            pub fn parse(s: &str) -> Result<Self, uuid::Error> {
                Ok(Self(Uuid::parse_str(s)?))
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

define_id!(AccountId);
define_id!(DriveId);
define_id!(NodeId);
define_id!(TransferId);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Telegram,
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProviderKind::Telegram => write!(f, "telegram"),
        }
    }
}

impl ProviderKind {
    pub fn display_name(&self) -> &'static str {
        match self {
            ProviderKind::Telegram => "Telegram",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountAuthMethod {
    QrCode,
    PhoneNumber,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AccountStatus {
    Disconnected,
    Connecting,
    WaitingQrScan {
        qr_link: String,
        qr_svg: String,
    },
    WaitingPhoneApproval,
    WaitingCode {
        phone_hint: String,
        code_type: String,
    },
    WaitingPassword {
        hint: String,
    },
    Connected,
    Failed {
        reason: String,
    },
}

impl AccountStatus {
    pub fn is_connected(&self) -> bool {
        matches!(self, AccountStatus::Connected)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: AccountId,
    pub provider: ProviderKind,
    pub display_name: String,
    pub username: Option<String>,
    pub phone_masked: Option<String>,
    pub telegram_user_id: Option<i64>,
    pub session_dir: PathBuf,
    pub status: AccountStatus,
    pub created_at: DateTime<Utc>,
    pub last_connected_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramApiCredentialStatus {
    pub configured: bool,
    pub source: String,
    pub api_id_masked: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveStatus {
    Disconnected,
    Connecting,
    Mounted,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MountConfig {
    pub windows_drive_letter: Option<char>,
    pub linux_mount_point: Option<PathBuf>,
    pub macos_mount_name: Option<String>,
    pub android_display_name: Option<String>,
}

impl Default for MountConfig {
    fn default() -> Self {
        Self {
            windows_drive_letter: None,
            linux_mount_point: None,
            macos_mount_name: None,
            android_display_name: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveRecord {
    pub id: DriveId,
    pub name: String,
    pub provider: ProviderKind,
    pub account_id: AccountId,
    pub remote_container_id: String,
    pub mount_config: MountConfig,
    pub status: DriveStatus,
    pub status_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_activity_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Folder,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VfsNode {
    pub id: NodeId,
    pub drive_id: DriveId,
    pub parent_id: Option<NodeId>,
    pub name: String,
    pub kind: NodeKind,
    pub size_bytes: u64,
    pub blake3_hash: Option<String>,
    pub mime_type: Option<String>,
    pub remote_message_id: Option<i64>,
    pub remote_file_id: Option<String>,
    pub remote_unique_id: Option<String>,
    #[serde(default)]
    pub remote_container_id: Option<String>,
    pub is_synced: bool,
    pub created_at: DateTime<Utc>,
    pub modified_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Upload,
    Download,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Queued,
    InProgress,
    Paused,
    Verifying,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferRecord {
    pub id: TransferId,
    pub drive_id: DriveId,
    pub node_id: Option<NodeId>,
    pub file_name: String,
    pub direction: TransferDirection,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub speed_bytes_per_sec: u64,
    pub status: TransferStatus,
    pub error_message: Option<String>,
    pub local_path: PathBuf,
    pub blake3_hash: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub id: Uuid,
    pub drive_id: Option<DriveId>,
    pub account_id: Option<AccountId>,
    pub category: String,
    pub message: String,
    pub level: ActivityLevel,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub theme: ThemePreference,
    pub launch_on_startup: bool,
    pub default_mount_drive_letter: Option<char>,
    pub max_cache_size_mb: u64,
    pub cache_ttl_seconds: u64,
    pub max_concurrent_transfers: usize,
    pub enable_notifications: bool,
    #[serde(default)]
    pub auto_download: bool,
    pub log_level: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            launch_on_startup: false,
            default_mount_drive_letter: Some('T'),
            max_cache_size_mb: 2048,
            cache_ttl_seconds: 300,
            max_concurrent_transfers: 8,
            enable_notifications: true,
            auto_download: false,
            log_level: "info".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverviewStats {
    pub total_drives: usize,
    pub mounted_drives: usize,
    pub connected_accounts: usize,
    pub total_accounts: usize,
    pub active_uploads: usize,
    pub active_downloads: usize,
    pub cache_bytes_used: u64,
}
