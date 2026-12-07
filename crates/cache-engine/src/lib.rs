//! Local metadata, directory listing, and content caching engine for ALLMOUNT.

use allmount_core::{DriveId, NodeId, Result, VfsNode};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

#[derive(Debug, Clone)]
struct DirCacheEntry {
    nodes: Vec<VfsNode>,
    cached_at: Instant,
}

#[derive(Debug, Clone)]
pub struct CacheEngine {
    cache_dir: PathBuf,
    staging_dir: PathBuf,
    max_bytes: Arc<RwLock<u64>>,
    ttl: Arc<RwLock<Duration>>,
    dir_cache: Arc<RwLock<HashMap<(DriveId, Option<NodeId>), DirCacheEntry>>>,
}

impl CacheEngine {
    pub fn new(
        cache_dir: impl AsRef<Path>,
        staging_dir: impl AsRef<Path>,
        max_cache_size_mb: u64,
        ttl_seconds: u64,
    ) -> Result<Self> {
        let cache_dir = cache_dir.as_ref().to_path_buf();
        let staging_dir = staging_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&cache_dir)?;
        std::fs::create_dir_all(&staging_dir)?;
        Ok(Self {
            cache_dir,
            staging_dir,
            max_bytes: Arc::new(RwLock::new(max_cache_size_mb.saturating_mul(1024 * 1024))),
            ttl: Arc::new(RwLock::new(Duration::from_secs(ttl_seconds.max(1)))),
            dir_cache: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    pub async fn update_limits(&self, max_cache_size_mb: u64, ttl_seconds: u64) {
        *self.max_bytes.write().await = max_cache_size_mb.saturating_mul(1024 * 1024);
        *self.ttl.write().await = Duration::from_secs(ttl_seconds.max(1));
        let _ = self.enforce_budget().await;
    }

    // ---- Directory Listing Cache ----

    pub async fn get_dir_listing(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
    ) -> Option<Vec<VfsNode>> {
        let ttl = *self.ttl.read().await;
        let map = self.dir_cache.read().await;
        if let Some(entry) = map.get(&(drive_id, parent_id)) {
            if entry.cached_at.elapsed() <= ttl {
                return Some(entry.nodes.clone());
            }
        }
        None
    }

    pub async fn put_dir_listing(
        &self,
        drive_id: DriveId,
        parent_id: Option<NodeId>,
        nodes: Vec<VfsNode>,
    ) {
        self.dir_cache.write().await.insert(
            (drive_id, parent_id),
            DirCacheEntry {
                nodes,
                cached_at: Instant::now(),
            },
        );
    }

    pub async fn invalidate_dir(&self, drive_id: DriveId, parent_id: Option<NodeId>) {
        self.dir_cache.write().await.remove(&(drive_id, parent_id));
    }

    pub async fn invalidate_drive(&self, drive_id: DriveId) {
        self.dir_cache
            .write()
            .await
            .retain(|(d, _), _| *d != drive_id);
    }

    pub async fn clear_drive(&self, drive_id: DriveId) -> Result<()> {
        self.invalidate_drive(drive_id).await;
        let drive_cache_dir = self.cache_dir.join(drive_id.to_string());
        if drive_cache_dir.exists() {
            let _ = tokio::fs::remove_dir_all(&drive_cache_dir).await;
        }
        Ok(())
    }

    // ---- File Content Cache ----

    pub fn cached_file_path(&self, drive_id: DriveId, node_id: NodeId) -> PathBuf {
        self.cache_dir
            .join(drive_id.to_string())
            .join(format!("{node_id}.bin"))
    }

    pub fn is_file_cached(&self, drive_id: DriveId, node_id: NodeId) -> bool {
        self.cached_file_path(drive_id, node_id).exists()
    }

    pub fn staging_file_path(&self, file_name: &str) -> PathBuf {
        self.staging_dir.join(file_name)
    }

    pub async fn get_cached_file(&self, drive_id: DriveId, node_id: NodeId) -> Option<PathBuf> {
        let path = self.cached_file_path(drive_id, node_id);
        if path.exists() {
            // Touch file modified time for LRU approximation.
            if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path) {
                let _ = file.set_modified(std::time::SystemTime::now());
            }
            return Some(path);
        }
        None
    }

    pub async fn store_cached_file_from(
        &self,
        drive_id: DriveId,
        node_id: NodeId,
        source_path: &Path,
    ) -> Result<PathBuf> {
        let dest = self.cached_file_path(drive_id, node_id);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp = dest.with_extension("tmp");
        tokio::fs::copy(source_path, &tmp).await?;
        if dest.exists() {
            let _ = tokio::fs::remove_file(&dest).await;
        }
        tokio::fs::rename(&tmp, &dest).await?;
        self.enforce_budget().await?;
        Ok(dest)
    }

    pub async fn remove_cached_file(&self, drive_id: DriveId, node_id: NodeId) -> Result<()> {
        let path = self.cached_file_path(drive_id, node_id);
        if path.exists() {
            tokio::fs::remove_file(path).await?;
        }
        Ok(())
    }

    pub async fn clear_all(&self) -> Result<()> {
        self.dir_cache.write().await.clear();
        if self.cache_dir.exists() {
            for entry in std::fs::read_dir(&self.cache_dir)? {
                let entry = entry?;
                let p = entry.path();
                if p.is_dir() {
                    let _ = std::fs::remove_dir_all(&p);
                } else {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        Ok(())
    }

    pub fn bytes_used(&self) -> u64 {
        collect_cache_files(&self.cache_dir)
            .into_iter()
            .map(|(_, len, _)| len)
            .sum()
    }

    pub async fn enforce_budget(&self) -> Result<()> {
        let max_bytes = *self.max_bytes.read().await;
        let mut files = collect_cache_files(&self.cache_dir);
        let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
        if total <= max_bytes {
            return Ok(());
        }
        // Oldest modified first (LRU eviction).
        files.sort_by_key(|(_, _, modified)| *modified);
        for (path, len, _) in files {
            if total <= max_bytes {
                break;
            }
            if tokio::fs::remove_file(&path).await.is_ok() {
                total = total.saturating_sub(len);
            }
        }
        Ok(())
    }
}

fn collect_cache_files(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(collect_cache_files(&path));
        } else if path.extension().and_then(|s| s.to_str()) == Some("bin") {
            if let Ok(meta) = entry.metadata() {
                let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                out.push((path, meta.len(), modified));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[tokio::test]
    async fn dir_cache_and_content_budget() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("allmount_cache_test_{nanos}"));
        let cache = CacheEngine::new(root.join("cache"), root.join("staging"), 1, 60).unwrap();

        let drive_id = DriveId::new();
        let node_id = NodeId::new();
        let src = root.join("sample.bin");
        std::fs::write(&src, vec![42u8; 1024]).unwrap();

        let cached = cache
            .store_cached_file_from(drive_id, node_id, &src)
            .await
            .unwrap();
        assert!(cached.exists());
        assert_eq!(cache.bytes_used(), 1024);

        cache.clear_all().await.unwrap();
        assert_eq!(cache.bytes_used(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
