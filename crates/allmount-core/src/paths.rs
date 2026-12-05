use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub base_dir: PathBuf,
    pub db_path: PathBuf,
    pub accounts_dir: PathBuf,
    pub secrets_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub staging_dir: PathBuf,
    pub logs_dir: PathBuf,
}

impl AppPaths {
    pub fn new(base_dir: impl AsRef<Path>) -> Self {
        let base = base_dir.as_ref().to_path_buf();
        Self {
            db_path: base.join("allmount.db"),
            accounts_dir: base.join("accounts"),
            secrets_dir: base.join("secrets"),
            cache_dir: base.join("cache"),
            staging_dir: base.join("staging"),
            logs_dir: base.join("logs"),
            base_dir: base,
        }
    }

    pub fn account_session_dir(&self, account_id: crate::AccountId) -> PathBuf {
        self.accounts_dir.join(account_id.to_string())
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in [
            &self.base_dir,
            &self.accounts_dir,
            &self.secrets_dir,
            &self.cache_dir,
            &self.staging_dir,
            &self.logs_dir,
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}
