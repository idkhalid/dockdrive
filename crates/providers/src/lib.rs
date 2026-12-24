use async_trait::async_trait;
use std::{
    fmt::{Display, Formatter},
    pin::Pin,
};
use tokio::io::AsyncRead;

pub mod gdrive;
pub mod local;

pub type ReadStream = Pin<Box<dyn AsyncRead + Send>>;
pub type WriteStream = Pin<Box<dyn AsyncRead + Send>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end: Option<u64>,
}

impl ByteRange {
    pub fn new(start: u64, end: Option<u64>) -> Result<Self, ProviderError> {
        if end.is_some_and(|end| end < start) {
            return Err(ProviderError::InvalidRange);
        }
        Ok(Self { start, end })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePath(String);

impl RemotePath {
    pub fn root() -> Self {
        Self(String::new())
    }

    pub fn parse(value: impl Into<String>) -> Result<Self, ProviderError> {
        let value = value.into();
        if value.is_empty()
            || value.starts_with('/')
            || value.ends_with('/')
            || value.contains('\0')
            || value.contains('\\')
            || value.split('/').any(|segment| {
                segment.is_empty()
                    || segment == "."
                    || segment == ".."
                    || segment.chars().any(char::is_control)
            })
        {
            return Err(ProviderError::InvalidPath);
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }
}

impl Display for RemotePath {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        if self.0.is_empty() {
            formatter.write_str("/")
        } else {
            formatter.write_str(&self.0)
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProviderCapabilities {
    pub range_reads: bool,
    pub atomic_rename: bool,
    pub server_side_copy: bool,
    pub checksums: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checksum {
    pub algorithm: String,
    pub value: String,
}

impl Checksum {
    pub fn new(algorithm: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            algorithm: algorithm.into().trim().to_ascii_lowercase(),
            value: value.into().trim().to_ascii_lowercase(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub remote_id: String,
    pub name: String,
    pub is_directory: bool,
    pub size: Option<u64>,
    pub modified_at: Option<u64>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProviderError {
    #[error("remote path is invalid")]
    InvalidPath,
    #[error("byte range is invalid")]
    InvalidRange,
    #[error("remote entry was not found")]
    NotFound,
    #[error("remote entry already exists")]
    AlreadyExists,
    #[error("operation is unsupported by this provider")]
    Unsupported,
    #[error("provider operation failed")]
    OperationFailed,
}

#[async_trait]
pub trait StorageProvider: Send + Sync {
    fn capabilities(&self) -> ProviderCapabilities;
    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>, ProviderError>;
    async fn stat(&self, path: &RemotePath) -> Result<Entry, ProviderError>;
    async fn read(&self, path: &RemotePath) -> Result<ReadStream, ProviderError>;
    async fn read_range(
        &self,
        path: &RemotePath,
        range: ByteRange,
    ) -> Result<ReadStream, ProviderError>;
    async fn write(&self, path: &RemotePath, input: WriteStream) -> Result<Entry, ProviderError>;
    async fn create_dir(&self, path: &RemotePath) -> Result<(), ProviderError>;
    async fn delete(&self, path: &RemotePath) -> Result<(), ProviderError>;
    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), ProviderError>;

    async fn checksum(&self, _path: &RemotePath) -> Result<Option<Checksum>, ProviderError> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{ByteRange, Checksum, ProviderError, RemotePath};

    #[test]
    fn rejects_path_traversal_and_platform_separators() {
        for path in [
            "../secret",
            "files/../secret",
            "files\\secret",
            "files\0secret",
            ".",
            "files/./secret",
            "files//secret",
            "/absolute",
            "trailing/",
            "control\nname",
        ] {
            assert!(RemotePath::parse(path).is_err());
        }
    }

    #[test]
    fn root_and_relative_paths_are_distinct() {
        assert!(RemotePath::root().is_root());
        assert_eq!(RemotePath::root().to_string(), "/");
        assert!(!RemotePath::parse("files/report.txt").unwrap().is_root());
        assert_eq!(
            RemotePath::parse("files/report.txt").unwrap().as_str(),
            "files/report.txt"
        );
    }

    #[test]
    fn rejects_reversed_byte_ranges() {
        assert_eq!(
            ByteRange::new(10, Some(5)),
            Err(ProviderError::InvalidRange)
        );
        assert!(ByteRange::new(5, Some(10)).is_ok());
    }

    #[test]
    fn checksums_normalize_algorithm_and_value() {
        let checksum = Checksum::new(" SHA256 ", " ABCDEF ");
        assert_eq!(checksum.algorithm, "sha256");
        assert_eq!(checksum.value, "abcdef");
    }
}
