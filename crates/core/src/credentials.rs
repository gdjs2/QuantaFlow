//! Secret storage behind an injectable interface. Secrets are never serialized
//! into profiles; the system implementation delegates exclusively to the OS vault.
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use crate::protocols::{
    ProtocolError, ProtocolResult, ftp::FtpCredentialProvider, sftp::SftpCredentialProvider,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CredentialStoreError {
    #[error("credential vault is unavailable")]
    Unavailable,
    #[error("credential is not available")]
    NotFound,
}

pub trait CredentialStore: Send + Sync {
    fn set(&self, id: &str, secret: &str) -> Result<(), CredentialStoreError>;
    fn get(&self, id: &str) -> Result<String, CredentialStoreError>;
    fn delete(&self, id: &str) -> Result<(), CredentialStoreError>;
}

/// Keyring crate's native backends use Windows Credential Manager, macOS
/// Keychain, and Linux kernel keyrings. No file-based fallback exists.
#[derive(Default)]
pub struct SystemCredentialStore;

impl CredentialStore for SystemCredentialStore {
    fn set(&self, id: &str, secret: &str) -> Result<(), CredentialStoreError> {
        keyring::Entry::new("quantaflow", id)
            .map_err(|_| CredentialStoreError::Unavailable)?
            .set_password(secret)
            .map_err(|_| CredentialStoreError::Unavailable)
    }
    fn get(&self, id: &str) -> Result<String, CredentialStoreError> {
        keyring::Entry::new("quantaflow", id)
            .map_err(|_| CredentialStoreError::Unavailable)?
            .get_password()
            .map_err(|error| match error {
                keyring::Error::NoEntry => CredentialStoreError::NotFound,
                _ => CredentialStoreError::Unavailable,
            })
    }
    fn delete(&self, id: &str) -> Result<(), CredentialStoreError> {
        match keyring::Entry::new("quantaflow", id)
            .map_err(|_| CredentialStoreError::Unavailable)?
            .delete_credential()
        {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(CredentialStoreError::Unavailable),
        }
    }
}

/// Process-memory vault used for secrets that the user chose not to persist.
#[derive(Default)]
pub struct MemoryCredentialStore(Mutex<std::collections::HashMap<String, String>>);
impl CredentialStore for MemoryCredentialStore {
    fn set(&self, id: &str, secret: &str) -> Result<(), CredentialStoreError> {
        self.0
            .lock()
            .map_err(|_| CredentialStoreError::Unavailable)?
            .insert(id.to_owned(), secret.to_owned());
        Ok(())
    }
    fn get(&self, id: &str) -> Result<String, CredentialStoreError> {
        self.0
            .lock()
            .map_err(|_| CredentialStoreError::Unavailable)?
            .get(id)
            .cloned()
            .ok_or(CredentialStoreError::NotFound)
    }
    fn delete(&self, id: &str) -> Result<(), CredentialStoreError> {
        self.0
            .lock()
            .map_err(|_| CredentialStoreError::Unavailable)?
            .remove(id);
        Ok(())
    }
}

/// Resolves `session:` IDs only from memory and all other IDs only from the
/// persistent system vault. A temporary value can therefore never silently
/// fall back to a previously saved keyring secret.
pub struct SessionCredentialStore {
    persistent: Arc<dyn CredentialStore>,
    temporary: Arc<MemoryCredentialStore>,
}

impl SessionCredentialStore {
    pub fn new(
        persistent: Arc<dyn CredentialStore>,
        temporary: Arc<MemoryCredentialStore>,
    ) -> Self {
        Self {
            persistent,
            temporary,
        }
    }

    fn is_temporary(id: &str) -> bool {
        id.starts_with("session:")
    }
}

impl CredentialStore for SessionCredentialStore {
    fn set(&self, id: &str, secret: &str) -> Result<(), CredentialStoreError> {
        if Self::is_temporary(id) {
            self.temporary.set(id, secret)
        } else {
            self.persistent.set(id, secret)
        }
    }

    fn get(&self, id: &str) -> Result<String, CredentialStoreError> {
        if Self::is_temporary(id) {
            self.temporary.get(id)
        } else {
            self.persistent.get(id)
        }
    }

    fn delete(&self, id: &str) -> Result<(), CredentialStoreError> {
        if Self::is_temporary(id) {
            self.temporary.delete(id)
        } else {
            self.persistent.delete(id)
        }
    }
}

pub fn provider_adapters(
    store: Arc<dyn CredentialStore>,
) -> (
    Arc<dyn FtpCredentialProvider>,
    Arc<dyn SftpCredentialProvider>,
) {
    (
        Arc::new(StoreProviders(store.clone())),
        Arc::new(StoreProviders(store)),
    )
}

struct StoreProviders(Arc<dyn CredentialStore>);
#[async_trait]
impl FtpCredentialProvider for StoreProviders {
    async fn password(&self, id: &str) -> ProtocolResult<String> {
        self.0
            .get(id)
            .map_err(|_| ProtocolError::AuthenticationFailed)
    }
}
#[async_trait]
impl SftpCredentialProvider for StoreProviders {
    async fn resolve_secret(&self, id: &str) -> Option<String> {
        self.0.get(id).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn protocol_providers_resolve_secrets_from_injected_vault() {
        let vault = Arc::new(MemoryCredentialStore::default());
        vault.set("ftp-credential", "do-not-log-this").unwrap();
        let (ftp, sftp) = provider_adapters(vault);
        assert_eq!(
            ftp.password("ftp-credential").await.unwrap(),
            "do-not-log-this"
        );
        assert_eq!(
            sftp.resolve_secret("ftp-credential").await.as_deref(),
            Some("do-not-log-this")
        );
    }

    #[test]
    fn session_credentials_stay_in_memory_and_never_fall_back_to_persistent_vault() {
        let persistent = Arc::new(MemoryCredentialStore::default());
        let temporary = Arc::new(MemoryCredentialStore::default());
        let combined = SessionCredentialStore::new(persistent.clone(), temporary.clone());
        combined.set("saved", "persistent-secret").unwrap();
        combined.set("session:one-time", "memory-secret").unwrap();

        assert_eq!(persistent.get("saved").unwrap(), "persistent-secret");
        assert_eq!(temporary.get("session:one-time").unwrap(), "memory-secret");
        assert_eq!(
            combined.get("session:missing"),
            Err(CredentialStoreError::NotFound)
        );

        combined.delete("session:one-time").unwrap();
        assert_eq!(
            temporary.get("session:one-time"),
            Err(CredentialStoreError::NotFound)
        );
    }
}
