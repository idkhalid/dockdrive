use async_trait::async_trait;
use std::fmt::{Display, Formatter};

pub mod gdrive;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePath(String);

impl RemotePath {
    pub fn parse(value: impl Into<String>) -> Result<Self, ProviderError> {
        let value = value.into();
        if value.is_empty()
            || value.contains('\0')
            || value.contains('\\')
            || value.split('/').any(|segment| segment == "..")
        {
            return Err(ProviderError::InvalidPath);
        }

        Ok(Self(value))
    }
}

impl Display for RemotePath {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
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
pub struct Entry {
    pub remote_id: String,
    pub name: String,
    pub is_directory: bool,
    pub size: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("remote path is invalid")]
    InvalidPath,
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
}

#[cfg(test)]
mod tests {
    use super::RemotePath;

    #[test]
    fn rejects_path_traversal_and_platform_separators() {
        for path in [
            "../secret",
            "files/../secret",
            "files\\secret",
            "files\0secret",
        ] {
            assert!(RemotePath::parse(path).is_err());
        }
    }
}
