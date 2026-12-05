//! Core domain models, error types, provider traits, and shared configuration for ALLMOUNT.

pub mod error;
pub mod events;
pub mod models;
pub mod paths;
pub mod provider;

pub use error::{AllmountError, Result};
pub use events::AllmountEvent;
pub use models::*;
pub use paths::AppPaths;
pub use provider::{RemoteEntry, RemoteFileRef, StorageProvider, TransferProgress};
