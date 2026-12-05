//! Core domain models, error types, provider traits, and shared configuration for ALLMOUNT.

pub mod diag;
pub mod error;
pub mod events;
pub mod models;
pub mod paths;
pub mod provider;

pub use diag::{
    calculate_transfer_percentage, record_upload_diag, transfer_status_label, UploadDiagEntry,
};
pub use error::{AllmountError, Result};
pub use events::AllmountEvent;
pub use models::*;
pub use paths::AppPaths;
pub use provider::{
    is_internal_metadata_name, is_transient_temp_name, DiscoveredContainer, DiscoveredFolder,
    RemoteEntry, RemoteFileRef, StorageProvider, TransferProgress,
};
