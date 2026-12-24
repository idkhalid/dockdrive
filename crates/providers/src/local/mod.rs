use crate::{
    ByteRange, Checksum, Entry, ProviderCapabilities, ProviderError, ReadStream, RemotePath,
    StorageProvider, WriteStream,
};
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use std::{
    io::{ErrorKind, SeekFrom},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

pub struct LocalProvider {
    root: PathBuf,
}

impl LocalProvider {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, ProviderError> {
        let root = root.into();
        std::fs::create_dir_all(&root).map_err(map_io)?;
        let root = std::fs::canonicalize(&root).map_err(map_io)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn join(&self, path: &RemotePath) -> PathBuf {
        if path.is_root() {
            self.root.clone()
        } else {
            self.root.join(path.as_str())
        }
    }

    fn relative_id(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .map(|relative| relative.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default()
    }

    fn resolve_existing(&self, path: &RemotePath) -> Result<PathBuf, ProviderError> {
        let canonical = std::fs::canonicalize(self.join(path)).map_err(map_io)?;
        if !canonical.starts_with(&self.root) {
            return Err(ProviderError::InvalidPath);
        }
        Ok(canonical)
    }

    fn resolve_for_create(&self, path: &RemotePath) -> Result<PathBuf, ProviderError> {
        if path.is_root() {
            return Err(ProviderError::InvalidPath);
        }
        let candidate = self.join(path);
        if candidate.exists() {
            let canonical = std::fs::canonicalize(&candidate).map_err(map_io)?;
            if !canonical.starts_with(&self.root) {
                return Err(ProviderError::InvalidPath);
            }
            return Ok(canonical);
        }
        let parent = candidate.parent().ok_or(ProviderError::InvalidPath)?;
        let parent = std::fs::canonicalize(parent).map_err(map_io)?;
        if !parent.starts_with(&self.root) {
            return Err(ProviderError::InvalidPath);
        }
        let name = candidate.file_name().ok_or(ProviderError::InvalidPath)?;
        Ok(parent.join(name))
    }

    async fn entry_for(&self, path: &Path) -> Result<Entry, ProviderError> {
        let metadata = tokio::fs::metadata(path).await.map_err(map_io)?;
        let relative = self.relative_id(path);
        let is_directory = metadata.is_dir();
        let name = if relative.is_empty() {
            "/".to_owned()
        } else {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("/")
                .to_owned()
        };
        Ok(Entry {
            remote_id: if relative.is_empty() {
                "/".to_owned()
            } else {
                relative
            },
            name,
            is_directory,
            size: (!is_directory).then_some(metadata.len()),
            modified_at: modified_seconds(&metadata),
        })
    }
}

fn modified_seconds(metadata: &std::fs::Metadata) -> Option<u64> {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs())
}

fn map_io(error: std::io::Error) -> ProviderError {
    match error.kind() {
        ErrorKind::NotFound => ProviderError::NotFound,
        ErrorKind::AlreadyExists => ProviderError::AlreadyExists,
        _ => ProviderError::OperationFailed,
    }
}

fn temp_name() -> String {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!(".dockdrive-{}-{nonce}.part", std::process::id())
}

#[async_trait]
impl StorageProvider for LocalProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            range_reads: true,
            atomic_rename: true,
            server_side_copy: false,
            checksums: true,
        }
    }

    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>, ProviderError> {
        let resolved = self.resolve_existing(path)?;
        let metadata = tokio::fs::metadata(&resolved).await.map_err(map_io)?;
        if !metadata.is_dir() {
            return Err(ProviderError::OperationFailed);
        }
        let mut directory = tokio::fs::read_dir(&resolved).await.map_err(map_io)?;
        let mut entries = Vec::new();
        while let Some(item) = directory.next_entry().await.map_err(map_io)? {
            let entry_path = item.path();
            let entry_metadata = tokio::fs::metadata(&entry_path).await.map_err(map_io)?;
            let name = item.file_name().to_string_lossy().to_string();
            entries.push(Entry {
                remote_id: self.relative_id(&entry_path),
                name,
                is_directory: entry_metadata.is_dir(),
                size: (!entry_metadata.is_dir()).then_some(entry_metadata.len()),
                modified_at: modified_seconds(&entry_metadata),
            });
        }
        entries.sort_by_key(|entry| entry.name.to_lowercase());
        Ok(entries)
    }

    async fn stat(&self, path: &RemotePath) -> Result<Entry, ProviderError> {
        let resolved = self.resolve_existing(path)?;
        self.entry_for(&resolved).await
    }

    async fn read(&self, path: &RemotePath) -> Result<ReadStream, ProviderError> {
        let resolved = self.resolve_existing(path)?;
        let metadata = tokio::fs::metadata(&resolved).await.map_err(map_io)?;
        if metadata.is_dir() {
            return Err(ProviderError::OperationFailed);
        }
        let file = tokio::fs::File::open(&resolved).await.map_err(map_io)?;
        Ok(Box::pin(file))
    }

    async fn read_range(
        &self,
        path: &RemotePath,
        range: ByteRange,
    ) -> Result<ReadStream, ProviderError> {
        let resolved = self.resolve_existing(path)?;
        let metadata = tokio::fs::metadata(&resolved).await.map_err(map_io)?;
        if metadata.is_dir() {
            return Err(ProviderError::OperationFailed);
        }
        let mut file = tokio::fs::File::open(&resolved).await.map_err(map_io)?;
        file.seek(SeekFrom::Start(range.start))
            .await
            .map_err(map_io)?;
        match range.end {
            Some(end) => {
                let length = end.saturating_sub(range.start).saturating_add(1);
                Ok(Box::pin(file.take(length)))
            }
            None => Ok(Box::pin(file)),
        }
    }

    async fn write(
        &self,
        path: &RemotePath,
        mut input: WriteStream,
    ) -> Result<Entry, ProviderError> {
        let destination = self.resolve_for_create(path)?;
        let parent = destination.parent().ok_or(ProviderError::InvalidPath)?;
        let temp_path = parent.join(temp_name());
        let result = async {
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)
                .await
                .map_err(map_io)?;
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let read = input
                    .read(&mut buffer)
                    .await
                    .map_err(|_| ProviderError::OperationFailed)?;
                if read == 0 {
                    break;
                }
                file.write_all(&buffer[..read]).await.map_err(map_io)?;
            }
            file.sync_all().await.map_err(map_io)?;
            drop(file);
            if destination.exists() {
                tokio::fs::remove_file(&destination).await.map_err(map_io)?;
            }
            tokio::fs::rename(&temp_path, &destination)
                .await
                .map_err(map_io)?;
            self.entry_for(&destination).await
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&temp_path).await;
        }
        result
    }

    async fn create_dir(&self, path: &RemotePath) -> Result<(), ProviderError> {
        let destination = self.resolve_for_create(path)?;
        tokio::fs::create_dir(&destination).await.map_err(map_io)
    }

    async fn delete(&self, path: &RemotePath) -> Result<(), ProviderError> {
        if path.is_root() {
            return Err(ProviderError::InvalidPath);
        }
        let resolved = self.resolve_existing(path)?;
        let metadata = tokio::fs::metadata(&resolved).await.map_err(map_io)?;
        if metadata.is_dir() {
            tokio::fs::remove_dir_all(&resolved).await.map_err(map_io)
        } else {
            tokio::fs::remove_file(&resolved).await.map_err(map_io)
        }
    }

    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), ProviderError> {
        if from.is_root() || to.is_root() {
            return Err(ProviderError::InvalidPath);
        }
        let source = self.resolve_existing(from)?;
        let destination = self.resolve_for_create(to)?;
        if destination.exists() {
            return Err(ProviderError::AlreadyExists);
        }
        tokio::fs::rename(&source, &destination)
            .await
            .map_err(map_io)
    }

    async fn checksum(&self, path: &RemotePath) -> Result<Option<Checksum>, ProviderError> {
        let resolved = self.resolve_existing(path)?;
        let metadata = tokio::fs::metadata(&resolved).await.map_err(map_io)?;
        if metadata.is_dir() {
            return Err(ProviderError::OperationFailed);
        }
        let mut file = tokio::fs::File::open(&resolved).await.map_err(map_io)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer).await.map_err(map_io)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        let digest = hasher.finalize();
        let value = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(Some(Checksum::new("sha256", value)))
    }
}

#[cfg(test)]
mod tests {
    use super::LocalProvider;
    use crate::{ByteRange, ProviderError, RemotePath, StorageProvider, WriteStream};
    use std::path::PathBuf;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn temp_root(label: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "dockdrive-local-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    fn stream_from_bytes(bytes: &'static [u8]) -> WriteStream {
        let (mut writer, reader) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            let _ = writer.write_all(bytes).await;
        });
        Box::pin(reader)
    }

    async fn read_all(stream: crate::ReadStream) -> Vec<u8> {
        let mut reader = stream;
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.unwrap();
        bytes
    }

    #[tokio::test]
    async fn local_provider_supports_crud_ranges_and_root_scope() {
        let root = temp_root("crud");
        let provider = LocalProvider::new(&root).unwrap();

        let root_entry = provider.stat(&RemotePath::root()).await.unwrap();
        assert!(root_entry.is_directory);
        assert_eq!(root_entry.name, "/");

        provider
            .create_dir(&RemotePath::parse("docs").unwrap())
            .await
            .unwrap();
        let file_path = RemotePath::parse("docs/hello.txt").unwrap();
        let written = provider
            .write(&file_path, stream_from_bytes(b"hello world"))
            .await
            .unwrap();
        assert_eq!(written.size, Some(11));
        assert_eq!(written.remote_id, "docs/hello.txt");

        let checksum = provider.checksum(&file_path).await.unwrap().unwrap();
        assert_eq!(checksum.algorithm, "sha256");
        assert_eq!(
            checksum.value,
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
        assert!(provider.capabilities().checksums);

        let listed = provider
            .list(&RemotePath::parse("docs").unwrap())
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "hello.txt");
        assert!(listed[0].modified_at.is_some());

        let stat = provider.stat(&file_path).await.unwrap();
        assert_eq!(stat.size, Some(11));
        assert!(!stat.is_directory);
        assert!(stat.modified_at.is_some());

        assert_eq!(
            read_all(provider.read(&file_path).await.unwrap()).await,
            b"hello world"
        );
        let range = ByteRange::new(6, Some(10)).unwrap();
        assert_eq!(
            read_all(provider.read_range(&file_path, range).await.unwrap()).await,
            b"world"
        );

        let renamed = RemotePath::parse("docs/renamed.txt").unwrap();
        provider.rename(&file_path, &renamed).await.unwrap();
        assert_eq!(
            provider.stat(&file_path).await.unwrap_err(),
            ProviderError::NotFound
        );
        assert_eq!(provider.stat(&renamed).await.unwrap().size, Some(11));

        provider.delete(&renamed).await.unwrap();
        assert_eq!(
            provider.stat(&renamed).await.unwrap_err(),
            ProviderError::NotFound
        );

        drop(provider);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn local_provider_rejects_escaping_paths() {
        let root = temp_root("escape");
        let provider = LocalProvider::new(&root).unwrap();
        assert!(RemotePath::parse("../escape.txt").is_err());
        assert!(RemotePath::parse("/absolute").is_err());
        assert_eq!(
            provider.delete(&RemotePath::root()).await.unwrap_err(),
            ProviderError::InvalidPath
        );
        drop(provider);
        std::fs::remove_dir_all(root).unwrap();
    }
}
