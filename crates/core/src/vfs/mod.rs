use std::fmt::{Display, Formatter};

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

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VfsError {
    #[error("virtual path is invalid")]
    InvalidPath,
    #[error("virtual filesystem identity is invalid")]
    InvalidIdentity,
}

#[cfg(test)]
mod tests {
    use super::{VfsError, VfsIdentity, VirtualPath};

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
}
