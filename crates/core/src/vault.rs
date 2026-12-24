use keyring::{Entry, Error as KeyringError};

const SERVICE_NAME: &str = "com.dockdrive.app";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretId(String);

impl SecretId {
    pub fn parse(value: impl Into<String>) -> Result<Self, VaultError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
        {
            return Err(VaultError::InvalidSecretId);
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub trait Vault: Send + Sync {
    fn store(&self, id: &SecretId, secret: &str) -> Result<(), VaultError>;
    fn load(&self, id: &SecretId) -> Result<String, VaultError>;
    fn remove(&self, id: &SecretId) -> Result<(), VaultError>;
}

pub struct KeyringVault;

impl KeyringVault {
    fn entry(&self, id: &SecretId) -> Result<Entry, VaultError> {
        Entry::new(SERVICE_NAME, &id.0).map_err(map_keyring_error)
    }
}

impl Vault for KeyringVault {
    fn store(&self, id: &SecretId, secret: &str) -> Result<(), VaultError> {
        self.entry(id)?
            .set_password(secret)
            .map_err(map_keyring_error)
    }

    fn load(&self, id: &SecretId) -> Result<String, VaultError> {
        self.entry(id)?.get_password().map_err(map_keyring_error)
    }

    fn remove(&self, id: &SecretId) -> Result<(), VaultError> {
        self.entry(id)?
            .delete_credential()
            .map_err(map_keyring_error)
    }
}

fn map_keyring_error(error: KeyringError) -> VaultError {
    match error {
        KeyringError::NoEntry => VaultError::NotFound,
        KeyringError::NoStorageAccess(_) => VaultError::Locked,
        _ => VaultError::Unavailable,
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VaultError {
    #[error("secret identifier is invalid")]
    InvalidSecretId,
    #[error("credential was not found")]
    NotFound,
    #[error("credential vault is locked or unavailable to this user")]
    Locked,
    #[error("credential vault is unavailable")]
    Unavailable,
}

#[cfg(test)]
mod tests {
    use super::SecretId;

    #[test]
    fn secret_ids_reject_path_and_control_characters() {
        for value in [
            "",
            "../token",
            "account/token",
            "account\\token",
            "account\0token",
        ] {
            assert!(SecretId::parse(value).is_err());
        }

        assert!(SecretId::parse("telegram:account_123").is_ok());
    }
}
