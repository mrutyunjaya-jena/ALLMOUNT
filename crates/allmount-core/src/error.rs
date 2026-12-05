use thiserror::Error;

pub type Result<T> = std::result::Result<T, AllmountError>;

#[derive(Debug, Error)]
pub enum AllmountError {
    #[error("invalid argument: {0}")]
    InvalidInput(String),

    #[error("path validation failed: {0}")]
    InvalidPath(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("already exists: {0}")]
    AlreadyExists(String),

    #[error("authentication error: {0}")]
    Auth(String),

    #[error("telegram api credentials not configured")]
    MissingTelegramApiCredentials,

    #[error("storage provider error: {0}")]
    Provider(String),

    #[error("transfer error: {0}")]
    Transfer(String),

    #[error("integrity verification failed: expected {expected}, got {actual}")]
    IntegrityMismatch { expected: String, actual: String },

    #[error("filesystem error: {0}")]
    Filesystem(String),

    #[error("database error: {0}")]
    Database(String),

    #[error("security error: {0}")]
    Security(String),

    #[error("platform error: {0}")]
    Platform(String),

    #[error("operation cancelled")]
    Cancelled,

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
