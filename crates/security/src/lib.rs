//! Security primitives for ALLMOUNT:
//! - Secret string wrapper with zeroization and redacted Debug/Display
//! - Windows DPAPI sealing/unsealing for sensitive local configuration
//! - Strict VFS path validation and disk path traversal prevention

pub mod dpapi;
pub mod path;
pub mod secret;

pub use dpapi::{load_sealed_secret, save_sealed_secret, delete_sealed_secret};
pub use path::{safe_join_under, validate_entry_name, validate_relative_vfs_path};
pub use secret::SecretString;
