use dockdrive_providers::Checksum;
use md5::Md5;
use sha2::{Digest, Sha256};

pub struct ContentHasher {
    sha256: Sha256,
    md5: Md5,
}

impl Default for ContentHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl ContentHasher {
    pub fn new() -> Self {
        Self {
            sha256: Sha256::new(),
            md5: Md5::new(),
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.sha256.update(bytes);
        self.md5.update(bytes);
    }

    pub fn finish(self) -> ContentChecksums {
        ContentChecksums {
            sha256: hex(&self.sha256.finalize()),
            md5: hex(&self.md5.finalize()),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentChecksums {
    pub sha256: String,
    pub md5: String,
}

impl ContentChecksums {
    pub fn sha256_checksum(&self) -> Checksum {
        Checksum::new("sha256", self.sha256.clone())
    }

    pub fn verify(&self, expected: &Checksum) -> Result<(), ChecksumError> {
        let algorithm = expected.algorithm.to_ascii_lowercase();
        let actual = match algorithm.as_str() {
            "sha256" => &self.sha256,
            "md5" => &self.md5,
            _ => return Err(ChecksumError::UnsupportedAlgorithm(algorithm)),
        };
        if actual.eq_ignore_ascii_case(expected.value.trim()) {
            Ok(())
        } else {
            Err(ChecksumError::Mismatch {
                algorithm,
                expected: expected.value.to_ascii_lowercase(),
                actual: actual.clone(),
            })
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ChecksumError {
    #[error("unsupported checksum algorithm: {0}")]
    UnsupportedAlgorithm(String),
    #[error("checksum mismatch for {algorithm}")]
    Mismatch {
        algorithm: String,
        expected: String,
        actual: String,
    },
}

#[cfg(test)]
mod tests {
    use super::{ChecksumError, ContentHasher};
    use dockdrive_providers::Checksum;

    #[test]
    fn computes_sha256_and_md5_streaming() {
        let mut hasher = ContentHasher::new();
        hasher.update(b"he");
        hasher.update(b"llo");
        let checksums = hasher.finish();
        assert_eq!(
            checksums.sha256,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(checksums.md5, "5d41402abc4b2a76b9719d911017c592");
        assert!(checksums
            .verify(&Checksum::new("sha256", checksums.sha256.clone()))
            .is_ok());
        assert!(checksums
            .verify(&Checksum::new("MD5", checksums.md5.clone()))
            .is_ok());
    }

    #[test]
    fn rejects_mismatched_and_unsupported_checksums() {
        let checksums = ContentHasher::new().finish();
        assert!(matches!(
            checksums.verify(&Checksum::new("sha256", "deadbeef")),
            Err(ChecksumError::Mismatch { .. })
        ));
        assert_eq!(
            checksums.verify(&Checksum::new("crc32", "deadbeef")),
            Err(ChecksumError::UnsupportedAlgorithm("crc32".to_owned()))
        );
    }
}
