use crate::db::{CacheEntry, Database};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const DEFAULT_CACHE_QUOTA_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheScope {
    pub provider: String,
    pub account_id: String,
    pub root_id: String,
}

impl CacheScope {
    pub fn new(
        provider: impl Into<String>,
        account_id: impl Into<String>,
        root_id: impl Into<String>,
    ) -> Result<Self, CacheError> {
        let scope = Self {
            provider: provider.into(),
            account_id: account_id.into(),
            root_id: root_id.into(),
        };
        for part in [&scope.provider, &scope.account_id, &scope.root_id] {
            if part.trim().is_empty() || part.len() > 128 || part.chars().any(char::is_control) {
                return Err(CacheError::InvalidScope);
            }
        }
        Ok(scope)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheKind {
    Metadata,
    Content,
}

impl CacheKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Content => "content",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "metadata" => Some(Self::Metadata),
            "content" => Some(Self::Content),
            _ => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("cache I/O failed")]
    Io(#[from] io::Error),
    #[error("cache database operation failed")]
    Database(#[from] rusqlite::Error),
    #[error("cache scope is invalid")]
    InvalidScope,
    #[error("cache key is invalid")]
    InvalidKey,
}

pub struct CacheManager {
    root: PathBuf,
    quota_bytes: u64,
}

impl CacheManager {
    pub fn new(root: impl Into<PathBuf>, quota_bytes: u64) -> Result<Self, CacheError> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        set_private_dir(&root)?;
        let root = fs::canonicalize(&root)?;
        Ok(Self { root, quota_bytes })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn quota_bytes(&self) -> u64 {
        self.quota_bytes
    }

    pub fn store_content(
        &self,
        database: &Database,
        scope: &CacheScope,
        key: &str,
        bytes: &[u8],
    ) -> Result<bool, CacheError> {
        self.store(database, CacheKind::Content, scope, key, bytes)
    }

    pub fn get_content(
        &self,
        database: &Database,
        scope: &CacheScope,
        key: &str,
    ) -> Result<Option<Vec<u8>>, CacheError> {
        self.get(database, CacheKind::Content, scope, key)
    }

    pub fn store(
        &self,
        database: &Database,
        kind: CacheKind,
        scope: &CacheScope,
        key: &str,
        bytes: &[u8],
    ) -> Result<bool, CacheError> {
        validate_key(key)?;
        let size = bytes.len() as u64;
        if size > self.quota_bytes {
            return Ok(false);
        }
        let (id, path) = self.entry_path(kind, scope, key)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
            set_private_dir(parent)?;
        }
        let temp_path =
            path.with_extension(format!("part-{}-{}", std::process::id(), now_micros()));
        let write_result = (|| -> io::Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)?;
            set_private_file(&temp_path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(error.into());
        }
        if let Err(error) = fs::rename(&temp_path, &path) {
            let _ = fs::remove_file(&temp_path);
            return Err(error.into());
        }
        set_private_file(&path)?;
        database.upsert_cache_entry(&CacheEntry {
            id,
            provider: scope.provider.clone(),
            account_id: scope.account_id.clone(),
            root_id: scope.root_id.clone(),
            kind: kind.as_str().to_owned(),
            cache_key: key.to_owned(),
            size_bytes: size,
            last_accessed: now_micros(),
        })?;
        self.evict_lru(database)?;
        Ok(true)
    }

    pub fn get(
        &self,
        database: &Database,
        kind: CacheKind,
        scope: &CacheScope,
        key: &str,
    ) -> Result<Option<Vec<u8>>, CacheError> {
        validate_key(key)?;
        let (_, path) = self.entry_path(kind, scope, key)?;
        let Some(entry) = database.cache_entry(
            &scope.provider,
            &scope.account_id,
            &scope.root_id,
            kind.as_str(),
            key,
        )?
        else {
            let _ = fs::remove_file(&path);
            return Ok(None);
        };
        match fs::read(&path) {
            Ok(bytes) => {
                if bytes.len() as u64 != entry.size_bytes {
                    let _ = fs::remove_file(&path);
                    database.delete_cache_entry(&entry.id)?;
                    return Ok(None);
                }
                database.touch_cache_entry(&entry.id, now_micros())?;
                Ok(Some(bytes))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                database.delete_cache_entry(&entry.id)?;
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn evict_lru(&self, database: &Database) -> Result<usize, CacheError> {
        let mut total = database.cache_total_bytes()?;
        if total <= self.quota_bytes {
            return Ok(0);
        }
        let mut evicted = 0;
        for entry in database.cache_entries_by_lru()? {
            if total <= self.quota_bytes {
                break;
            }
            let kind = CacheKind::parse(&entry.kind).ok_or(CacheError::InvalidScope)?;
            let scope = CacheScope {
                provider: entry.provider.clone(),
                account_id: entry.account_id.clone(),
                root_id: entry.root_id.clone(),
            };
            let (_, path) = self.entry_path(kind, &scope, &entry.cache_key)?;
            let _ = fs::remove_file(&path);
            database.delete_cache_entry(&entry.id)?;
            total = total.saturating_sub(entry.size_bytes);
            evicted += 1;
        }
        Ok(evicted)
    }

    pub fn cleanup_stale(
        &self,
        database: &Database,
        max_age: Duration,
    ) -> Result<usize, CacheError> {
        let now = now_micros();
        let max_age_micros = max_age.as_micros().min(i64::MAX as u128) as i64;
        let threshold = now.saturating_sub(max_age_micros);
        let mut removed = 0;
        for entry in database.cache_entries_by_lru()? {
            if entry.last_accessed >= threshold {
                break;
            }
            let kind = CacheKind::parse(&entry.kind).ok_or(CacheError::InvalidScope)?;
            let scope = CacheScope {
                provider: entry.provider.clone(),
                account_id: entry.account_id.clone(),
                root_id: entry.root_id.clone(),
            };
            let (_, path) = self.entry_path(kind, &scope, &entry.cache_key)?;
            let _ = fs::remove_file(&path);
            database.delete_cache_entry(&entry.id)?;
            removed += 1;
        }
        Ok(removed)
    }

    pub fn path_for(
        &self,
        kind: CacheKind,
        scope: &CacheScope,
        key: &str,
    ) -> Result<PathBuf, CacheError> {
        validate_key(key)?;
        Ok(self.entry_path(kind, scope, key)?.1)
    }

    fn entry_path(
        &self,
        kind: CacheKind,
        scope: &CacheScope,
        key: &str,
    ) -> Result<(String, PathBuf), CacheError> {
        validate_key(key)?;
        let scope_hash = sha256_hex(&format!(
            "{}\0{}\0{}",
            scope.provider, scope.account_id, scope.root_id
        ));
        let key_hash = sha256_hex(key);
        let id = format!("{scope_hash}:{}:{key_hash}", kind.as_str());
        let path = self
            .root
            .join(kind.as_str())
            .join(&scope_hash)
            .join(format!("{key_hash}.bin"));
        Ok((id, path))
    }
}

fn validate_key(key: &str) -> Result<(), CacheError> {
    if key.trim().is_empty() || key.len() > 512 || key.chars().any(char::is_control) {
        return Err(CacheError::InvalidKey);
    }
    Ok(())
}

fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn now_micros() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn set_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn set_private_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_private_file(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_file(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CacheKind, CacheManager, CacheScope};
    use crate::db::Database;
    use std::path::PathBuf;

    fn temp_root(label: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "dockdrive-cache-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn cache_isolated_by_account_and_root() {
        let root = temp_root("isolation");
        let database = Database::open_in_memory().unwrap();
        let manager = CacheManager::new(&root, 1024).unwrap();
        let account_a = CacheScope::new("local", "account-a", "root-1").unwrap();
        let account_b = CacheScope::new("local", "account-b", "root-1").unwrap();
        let other_root = CacheScope::new("local", "account-a", "root-2").unwrap();

        assert!(manager
            .store_content(&database, &account_a, "same-key", b"AAAA")
            .unwrap());
        assert!(manager
            .store_content(&database, &account_b, "same-key", b"BBBB")
            .unwrap());
        assert!(manager
            .store_content(&database, &other_root, "same-key", b"CCCC")
            .unwrap());
        assert_eq!(
            manager
                .get_content(&database, &account_a, "same-key")
                .unwrap(),
            Some(b"AAAA".to_vec())
        );
        assert_eq!(
            manager
                .get_content(&database, &account_b, "same-key")
                .unwrap(),
            Some(b"BBBB".to_vec())
        );
        assert_eq!(
            manager
                .get_content(&database, &other_root, "same-key")
                .unwrap(),
            Some(b"CCCC".to_vec())
        );
        assert_ne!(
            manager
                .path_for(CacheKind::Content, &account_a, "same-key")
                .unwrap(),
            manager
                .path_for(CacheKind::Content, &account_b, "same-key")
                .unwrap()
        );
        assert!(CacheScope::new("local", "", "root").is_err());
        assert!(CacheScope::new("local", "account", "root").is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cache_evicts_lru_and_cleans_temp_files() {
        let root = temp_root("lru");
        let database = Database::open_in_memory().unwrap();
        let manager = CacheManager::new(&root, 12).unwrap();
        let scope = CacheScope::new("local", "account", "root").unwrap();
        assert!(manager
            .store_content(&database, &scope, "key-1", b"111111")
            .unwrap());
        assert!(manager
            .store_content(&database, &scope, "key-2", b"222222")
            .unwrap());
        let first = database
            .cache_entry("local", "account", "root", "content", "key-1")
            .unwrap()
            .unwrap();
        let second = database
            .cache_entry("local", "account", "root", "content", "key-2")
            .unwrap()
            .unwrap();
        database.touch_cache_entry(&first.id, 100).unwrap();
        database.touch_cache_entry(&second.id, 200).unwrap();
        assert!(manager
            .store_content(&database, &scope, "key-3", b"333333")
            .unwrap());
        assert_eq!(
            manager.get_content(&database, &scope, "key-1").unwrap(),
            None
        );
        assert_eq!(
            manager.get_content(&database, &scope, "key-2").unwrap(),
            Some(b"222222".to_vec())
        );
        assert_eq!(
            manager.get_content(&database, &scope, "key-3").unwrap(),
            Some(b"333333".to_vec())
        );
        assert!(database.cache_total_bytes().unwrap() <= 12);

        let path = manager
            .path_for(CacheKind::Content, &scope, "key-2")
            .unwrap();
        let parent = path.parent().unwrap();
        assert!(std::fs::read_dir(parent).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".part-")));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oversized_entries_are_not_cached_and_missing_files_are_cleaned() {
        let root = temp_root("oversize");
        let database = Database::open_in_memory().unwrap();
        let manager = CacheManager::new(&root, 4).unwrap();
        let scope = CacheScope::new("local", "account", "root").unwrap();
        assert!(!manager
            .store_content(&database, &scope, "large", b"12345")
            .unwrap());
        assert_eq!(
            manager.get_content(&database, &scope, "large").unwrap(),
            None
        );
        assert_eq!(database.cache_total_bytes().unwrap(), 0);

        assert!(manager
            .store(&database, CacheKind::Metadata, &scope, "meta", b"abcd")
            .unwrap());
        assert_eq!(
            manager
                .get(&database, CacheKind::Metadata, &scope, "meta")
                .unwrap(),
            Some(b"abcd".to_vec())
        );
        let path = manager
            .path_for(CacheKind::Metadata, &scope, "meta")
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            manager
                .get(&database, CacheKind::Metadata, &scope, "meta")
                .unwrap(),
            None
        );
        assert!(database
            .cache_entry("local", "account", "root", "metadata", "meta")
            .unwrap()
            .is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn cleanup_stale_removes_old_cache_entries_and_files() {
        let root = temp_root("stale");
        let database = Database::open_in_memory().unwrap();
        let manager = CacheManager::new(&root, 1024).unwrap();
        let scope = CacheScope::new("local", "account", "root").unwrap();
        assert!(manager
            .store_content(&database, &scope, "old", b"old")
            .unwrap());
        assert!(manager
            .store_content(&database, &scope, "fresh", b"fresh")
            .unwrap());
        let old_entry = database
            .cache_entry("local", "account", "root", "content", "old")
            .unwrap()
            .unwrap();
        database
            .touch_cache_entry(&old_entry.id, super::now_micros() - 10_000_000)
            .unwrap();
        assert_eq!(
            manager
                .cleanup_stale(&database, std::time::Duration::from_secs(1))
                .unwrap(),
            1
        );
        assert_eq!(manager.get_content(&database, &scope, "old").unwrap(), None);
        assert_eq!(
            manager.get_content(&database, &scope, "fresh").unwrap(),
            Some(b"fresh".to_vec())
        );
        assert_eq!(
            manager
                .cleanup_stale(&database, std::time::Duration::from_secs(1))
                .unwrap(),
            0
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
