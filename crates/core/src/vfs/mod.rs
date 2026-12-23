use dockdrive_providers::{RemotePath, StorageProvider};
use std::{
    collections::HashMap,
    fmt::{Display, Formatter},
    sync::Arc,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VirtualPath(String);

impl VirtualPath {
    pub fn root() -> Self {
        Self("/".to_owned())
    }

    pub fn parse(value: impl Into<String>) -> Result<Self, VfsError> {
        let raw = value.into();
        if raw.is_empty()
            || !raw.starts_with('/')
            || raw.contains('\0')
            || raw.contains('\\')
            || raw.chars().any(char::is_control)
        {
            return Err(VfsError::InvalidPath);
        }

        let raw_segments: Vec<&str> = raw
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if raw_segments
            .iter()
            .any(|segment| *segment == "." || *segment == "..")
        {
            return Err(VfsError::InvalidPath);
        }

        if let Ok(decoded) = decode_percent(&raw).and_then(|once| decode_percent(&once)) {
            if decoded.contains('\0')
                || decoded.contains('\\')
                || decoded.chars().any(char::is_control)
                || decoded
                    .split('/')
                    .any(|segment| segment == "." || segment == "..")
            {
                return Err(VfsError::InvalidPath);
            }
        }

        let normalized = if raw_segments.is_empty() {
            "/".to_owned()
        } else {
            format!("/{}", raw_segments.join("/"))
        };
        Ok(Self(normalized))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0 == "/"
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|segment| !segment.is_empty())
    }

    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        let parent = self
            .0
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("");
        Some(Self(if parent.is_empty() {
            "/".to_owned()
        } else {
            parent.to_owned()
        }))
    }
}

impl Display for VirtualPath {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VfsIdentity {
    provider: String,
    account_id: String,
    remote_id: String,
}

impl VfsIdentity {
    pub fn new(
        provider: impl Into<String>,
        account_id: impl Into<String>,
        remote_id: impl Into<String>,
    ) -> Result<Self, VfsError> {
        let provider = provider.into();
        let account_id = account_id.into();
        let remote_id = remote_id.into();
        if provider.trim().is_empty()
            || account_id.trim().is_empty()
            || remote_id.trim().is_empty()
            || remote_id.contains('\0')
        {
            return Err(VfsError::InvalidIdentity);
        }
        Ok(Self {
            provider,
            account_id,
            remote_id,
        })
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub fn remote_id(&self) -> &str {
        &self.remote_id
    }
}

fn decode_percent(value: &str) -> Result<String, VfsError> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(VfsError::InvalidPath);
            }
            let high = hex_value(bytes[index + 1]).ok_or(VfsError::InvalidPath)?;
            let low = hex_value(bytes[index + 2]).ok_or(VfsError::InvalidPath)?;
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| VfsError::InvalidPath)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn valid_mount_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageRoot {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub account_id: String,
    pub remote_root: RemotePath,
}

impl StorageRoot {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        provider: impl Into<String>,
        account_id: impl Into<String>,
        remote_root: RemotePath,
    ) -> Result<Self, VfsError> {
        let id = id.into();
        let name = name.into();
        let provider = provider.into();
        let account_id = account_id.into();
        if id.trim().is_empty()
            || !valid_mount_name(&name)
            || provider.trim().is_empty()
            || account_id.trim().is_empty()
        {
            return Err(VfsError::InvalidMount);
        }
        Ok(Self {
            id,
            name,
            provider,
            account_id,
            remote_root,
        })
    }
}

#[derive(Clone)]
struct MountedProvider {
    root: StorageRoot,
    provider: Arc<dyn StorageProvider>,
}

#[derive(Clone)]
pub struct ResolvedPath {
    pub provider: Arc<dyn StorageProvider>,
    pub root: StorageRoot,
    pub remote_path: RemotePath,
}

impl std::fmt::Debug for ResolvedPath {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResolvedPath")
            .field("root", &self.root)
            .field("remote_path", &self.remote_path)
            .finish()
    }
}

#[derive(Default, Clone)]
pub struct VfsResolver {
    mounts: HashMap<String, MountedProvider>,
}

impl VfsResolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mount(
        &mut self,
        root: StorageRoot,
        provider: Arc<dyn StorageProvider>,
    ) -> Result<(), VfsError> {
        if self.mounts.contains_key(&root.name) {
            return Err(VfsError::MountExists);
        }
        self.mounts
            .insert(root.name.clone(), MountedProvider { root, provider });
        Ok(())
    }

    pub fn unmount(&mut self, name: &str) -> Result<StorageRoot, VfsError> {
        self.mounts
            .remove(name)
            .map(|mounted| mounted.root)
            .ok_or(VfsError::MountNotFound)
    }

    pub fn mounts(&self) -> Vec<&StorageRoot> {
        let mut mounts: Vec<&StorageRoot> =
            self.mounts.values().map(|mounted| &mounted.root).collect();
        mounts.sort_by(|left, right| left.name.cmp(&right.name));
        mounts
    }

    pub fn resolve(&self, path: &VirtualPath) -> Result<ResolvedPath, VfsError> {
        let mut segments = path.segments();
        let mount_name = segments.next().ok_or(VfsError::NotMounted)?;
        let mounted = self.mounts.get(mount_name).ok_or(VfsError::MountNotFound)?;
        let relative = segments.collect::<Vec<_>>().join("/");
        let remote_path = if relative.is_empty() {
            mounted.root.remote_root.clone()
        } else if mounted.root.remote_root.is_root() {
            RemotePath::parse(relative).map_err(|_| VfsError::InvalidPath)?
        } else {
            RemotePath::parse(format!(
                "{}/{}",
                mounted.root.remote_root.as_str(),
                relative
            ))
            .map_err(|_| VfsError::InvalidPath)?
        };
        Ok(ResolvedPath {
            provider: Arc::clone(&mounted.provider),
            root: mounted.root.clone(),
            remote_path,
        })
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VfsError {
    #[error("virtual path is invalid")]
    InvalidPath,
    #[error("virtual filesystem identity is invalid")]
    InvalidIdentity,
    #[error("storage root is invalid")]
    InvalidMount,
    #[error("storage root mount name already exists")]
    MountExists,
    #[error("storage root mount was not found")]
    MountNotFound,
    #[error("virtual root is not a provider path")]
    NotMounted,
}

#[cfg(test)]
mod tests {
    use super::{StorageRoot, VfsError, VfsIdentity, VfsResolver, VirtualPath};
    use dockdrive_providers::{local::LocalProvider, RemotePath, StorageProvider};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn normalizes_root_and_duplicate_separators() {
        assert_eq!(VirtualPath::parse("/").unwrap(), VirtualPath::root());
        assert_eq!(VirtualPath::parse("//a//b/").unwrap().as_str(), "/a/b");
        assert_eq!(
            VirtualPath::parse("/a/b")
                .unwrap()
                .parent()
                .unwrap()
                .as_str(),
            "/a"
        );
        assert!(VirtualPath::root().parent().is_none());
    }

    #[test]
    fn rejects_raw_and_encoded_traversal() {
        for path in [
            "",
            "relative/path",
            "/a/../b",
            "/a/./b",
            "/a/%2e%2e/b",
            "/a/%2E%2E/b",
            "/a/%252e%252e/b",
            "/a/%2f..%2fb",
            "/a\\b",
            "/a\0b",
            "/a/%00b",
            "/a/%5cb",
            "/a\nb",
        ] {
            assert_eq!(
                VirtualPath::parse(path),
                Err(VfsError::InvalidPath),
                "path should be rejected: {path:?}"
            );
        }
        assert!(VirtualPath::parse("/100% done.txt").is_ok());
    }

    #[test]
    fn identity_uses_provider_account_and_remote_id() {
        let identity = VfsIdentity::new("google_drive", "account-1", "remote-1").unwrap();
        assert_eq!(identity.provider(), "google_drive");
        assert_eq!(identity.account_id(), "account-1");
        assert_eq!(identity.remote_id(), "remote-1");
        assert_ne!(
            identity,
            VfsIdentity::new("google_drive", "account-2", "remote-1").unwrap()
        );
        assert_eq!(
            VfsIdentity::new("google_drive", "", "remote-1"),
            Err(VfsError::InvalidIdentity)
        );
    }

    #[test]
    fn validates_mount_names_and_rejects_duplicates() {
        for name in ["", "a/b", "..", "with space", "caf\u{e9}"] {
            assert_eq!(
                StorageRoot::new("root-1", name, "local", "account-1", RemotePath::root()),
                Err(VfsError::InvalidMount),
                "mount name should be rejected: {name:?}"
            );
        }
        let root =
            StorageRoot::new("root-1", "local", "local", "account-1", RemotePath::root()).unwrap();
        let mut resolver = VfsResolver::new();
        resolver
            .mount(root.clone(), Arc::new(FakeProvider))
            .unwrap();
        assert_eq!(
            resolver.mount(root, Arc::new(FakeProvider)),
            Err(VfsError::MountExists)
        );
        assert_eq!(
            resolver.resolve(&VirtualPath::root()).unwrap_err(),
            VfsError::NotMounted
        );
        assert_eq!(
            resolver
                .resolve(&VirtualPath::parse("/missing/file.txt").unwrap())
                .unwrap_err(),
            VfsError::MountNotFound
        );
        assert_eq!(resolver.mounts().len(), 1);
        assert_eq!(resolver.unmount("local").unwrap().name, "local");
        assert_eq!(
            resolver.unmount("local").unwrap_err(),
            VfsError::MountNotFound
        );
    }

    #[tokio::test]
    async fn resolves_mounted_paths_to_provider_and_remote_path() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("dockdrive-vfs-{}-{nonce}", std::process::id()));
        let provider = Arc::new(LocalProvider::new(&directory).unwrap());
        let mut resolver = VfsResolver::new();
        resolver
            .mount(
                StorageRoot::new("root-1", "local", "local", "account-1", RemotePath::root())
                    .unwrap(),
                provider.clone(),
            )
            .unwrap();
        resolver
            .mount(
                StorageRoot::new(
                    "root-2",
                    "scoped",
                    "local",
                    "account-1",
                    RemotePath::parse("sub").unwrap(),
                )
                .unwrap(),
                provider.clone(),
            )
            .unwrap();

        let resolved = resolver
            .resolve(&VirtualPath::parse("/local/docs/hello.txt").unwrap())
            .unwrap();
        assert_eq!(resolved.root.name, "local");
        assert_eq!(resolved.remote_path.as_str(), "docs/hello.txt");

        let mount_root = resolver
            .resolve(&VirtualPath::parse("/local").unwrap())
            .unwrap();
        assert!(mount_root.remote_path.is_root());

        let scoped = resolver
            .resolve(&VirtualPath::parse("/scoped/hello.txt").unwrap())
            .unwrap();
        assert_eq!(scoped.remote_path.as_str(), "sub/hello.txt");

        provider
            .create_dir(&RemotePath::parse("docs").unwrap())
            .await
            .unwrap();
        let (mut writer, reader) = tokio::io::duplex(64);
        tokio::spawn(async move {
            writer.write_all(b"mapped").await.unwrap();
        });
        resolved
            .provider
            .write(&resolved.remote_path, Box::pin(reader))
            .await
            .unwrap();
        let mut bytes = Vec::new();
        resolved
            .provider
            .read(&resolved.remote_path)
            .await
            .unwrap()
            .read_to_end(&mut bytes)
            .await
            .unwrap();
        assert_eq!(bytes, b"mapped");
        assert!(VirtualPath::parse("/local/%2e%2e/escape").is_err());

        drop(resolver);
        drop(provider);
        std::fs::remove_dir_all(directory).unwrap();
    }

    struct FakeProvider;

    #[async_trait::async_trait]
    impl StorageProvider for FakeProvider {
        fn capabilities(&self) -> dockdrive_providers::ProviderCapabilities {
            dockdrive_providers::ProviderCapabilities::default()
        }
        async fn list(
            &self,
            _: &RemotePath,
        ) -> Result<Vec<dockdrive_providers::Entry>, dockdrive_providers::ProviderError> {
            Ok(Vec::new())
        }
        async fn stat(
            &self,
            _: &RemotePath,
        ) -> Result<dockdrive_providers::Entry, dockdrive_providers::ProviderError> {
            Err(dockdrive_providers::ProviderError::NotFound)
        }
        async fn read(
            &self,
            _: &RemotePath,
        ) -> Result<dockdrive_providers::ReadStream, dockdrive_providers::ProviderError> {
            Err(dockdrive_providers::ProviderError::OperationFailed)
        }
        async fn read_range(
            &self,
            _: &RemotePath,
            _: dockdrive_providers::ByteRange,
        ) -> Result<dockdrive_providers::ReadStream, dockdrive_providers::ProviderError> {
            Err(dockdrive_providers::ProviderError::OperationFailed)
        }
        async fn write(
            &self,
            _: &RemotePath,
            _: dockdrive_providers::WriteStream,
        ) -> Result<dockdrive_providers::Entry, dockdrive_providers::ProviderError> {
            Err(dockdrive_providers::ProviderError::OperationFailed)
        }
        async fn create_dir(
            &self,
            _: &RemotePath,
        ) -> Result<(), dockdrive_providers::ProviderError> {
            Err(dockdrive_providers::ProviderError::OperationFailed)
        }
        async fn delete(&self, _: &RemotePath) -> Result<(), dockdrive_providers::ProviderError> {
            Err(dockdrive_providers::ProviderError::OperationFailed)
        }
        async fn rename(
            &self,
            _: &RemotePath,
            _: &RemotePath,
        ) -> Result<(), dockdrive_providers::ProviderError> {
            Err(dockdrive_providers::ProviderError::OperationFailed)
        }
    }
}
