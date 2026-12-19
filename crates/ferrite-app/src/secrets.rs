//! Secrets other than account tokens, such as the CurseForge API key.

use std::collections::HashMap;
use std::sync::Mutex;

use ferrite_accounts::{Keychain, TokenStoreError};

/// Keychain entry of the CurseForge API key.
pub const CURSEFORGE_API_KEY: &str = "curseforge-api-key";

/// Named secrets.
pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>, TokenStoreError>;
    fn set(&self, name: &str, value: &str) -> Result<(), TokenStoreError>;
    /// Removing a missing secret is not an error.
    fn delete(&self, name: &str) -> Result<(), TokenStoreError>;
}

/// The system keychain, under the launcher's service name.
#[derive(Debug, Clone, Default)]
pub struct KeychainSecrets(Keychain);

impl KeychainSecrets {
    pub fn new(keychain: Keychain) -> Self {
        Self(keychain)
    }
}

impl SecretStore for KeychainSecrets {
    fn get(&self, name: &str) -> Result<Option<String>, TokenStoreError> {
        self.0.get(name)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), TokenStoreError> {
        self.0.set(name, value)
    }

    fn delete(&self, name: &str) -> Result<(), TokenStoreError> {
        self.0.remove(name)
    }
}

/// Secrets in memory only (tests).
#[derive(Debug, Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

impl MemorySecrets {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecrets {
    fn get(&self, name: &str) -> Result<Option<String>, TokenStoreError> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }

    fn set(&self, name: &str, value: &str) -> Result<(), TokenStoreError> {
        self.0
            .lock()
            .unwrap()
            .insert(name.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), TokenStoreError> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}
