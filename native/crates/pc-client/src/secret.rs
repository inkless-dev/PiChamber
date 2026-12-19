//! Secrets (bearer tokens, URL tokens, passwords) and token storage.
//!
//! [`Secret`] never prints its value: `Debug` shows `Secret(<redacted>)`
//! and there is no `Display`. Read the value with [`Secret::expose`] only
//! where it goes on the wire or into the keychain.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

/// A secret string with a redacting `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Arc<str>);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Arc::from(value.into()))
    }

    /// The raw value, for the `Authorization` header or a token store.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

/// Where long-lived `oc_client_…` tokens live, keyed by server (normally
/// its base URL or server id).
pub trait TokenStore: Send + Sync {
    fn load(&self, server: &str) -> anyhow::Result<Option<Secret>>;
    fn save(&self, server: &str, token: &Secret) -> anyhow::Result<()>;
    fn delete(&self, server: &str) -> anyhow::Result<()>;
}

/// Process-local store (tests, and the local CLI token, which is re-read
/// from the run file on every launch and never persisted).
#[derive(Default)]
pub struct MemoryTokenStore {
    tokens: Mutex<HashMap<String, Secret>>,
}

impl MemoryTokenStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for MemoryTokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.tokens.lock().map(|t| t.len()).unwrap_or(0);
        f.debug_struct("MemoryTokenStore")
            .field("tokens", &count)
            .finish()
    }
}

impl TokenStore for MemoryTokenStore {
    fn load(&self, server: &str) -> anyhow::Result<Option<Secret>> {
        Ok(lock(&self.tokens).get(server).cloned())
    }

    fn save(&self, server: &str, token: &Secret) -> anyhow::Result<()> {
        lock(&self.tokens).insert(server.to_owned(), token.clone());
        Ok(())
    }

    fn delete(&self, server: &str) -> anyhow::Result<()> {
        lock(&self.tokens).remove(server);
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// OS keychain store (Windows Credential Manager, Linux Secret Service).
/// One entry per server under `service`.
#[cfg(feature = "keyring")]
#[derive(Debug, Clone)]
pub struct KeyringTokenStore {
    service: String,
}

#[cfg(feature = "keyring")]
impl KeyringTokenStore {
    /// `service` names the app in the keychain, e.g. `"PiChamber Native"`.
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, server: &str) -> anyhow::Result<keyring::Entry> {
        Ok(keyring::Entry::new(&self.service, server)?)
    }
}

#[cfg(feature = "keyring")]
impl TokenStore for KeyringTokenStore {
    fn load(&self, server: &str) -> anyhow::Result<Option<Secret>> {
        match self.entry(server)?.get_password() {
            Ok(value) => Ok(Some(Secret::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&self, server: &str, token: &Secret) -> anyhow::Result<()> {
        Ok(self.entry(server)?.set_password(token.expose())?)
    }

    fn delete(&self, server: &str) -> anyhow::Result<()> {
        match self.entry(server)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts() {
        let secret = Secret::new("oc_client_abc");
        assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
        let store = MemoryTokenStore::new();
        store.save("http://x", &secret).unwrap();
        assert!(!format!("{store:?}").contains("oc_client"));
        assert_eq!(store.load("http://x").unwrap(), Some(secret));
        store.delete("http://x").unwrap();
        assert_eq!(store.load("http://x").unwrap(), None);
    }
}
