//! OS Keyring credential storage abstraction (`CredentialStore`) with
//! native OS keyring (`OsKeyringStore`) and in-memory test implementation (`MemoryKeyringStore`).

use std::collections::HashMap;
#[cfg(feature = "os-keyring")]
use std::path::Path;

#[cfg(all(feature = "os-keyring", not(target_os = "android")))]
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
#[cfg(all(feature = "os-keyring", not(target_os = "android")))]
use cn_core::AppError;
use cn_core::AppResult;
use parking_lot::RwLock;
#[cfg(feature = "os-keyring")]
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const DEFAULT_KEYRING_SERVICE: &str = "com.cloudnotes.vault";

/// Platform credential store abstraction for `DeviceSecret`, `security.meta` HMAC key,
/// and blind quick-capture encryption key.
pub trait CredentialStore: Send + Sync {
    fn set_secret(&self, account: &str, secret: &[u8]) -> AppResult<()>;
    fn get_secret(&self, account: &str) -> AppResult<Option<Zeroizing<Vec<u8>>>>;
    fn delete_secret(&self, account: &str) -> AppResult<()>;
}

/// Native OS Keyring implementation (Windows Credential Manager / macOS Keychain / Linux Secret Service).
#[cfg(feature = "os-keyring")]
#[derive(Debug, Clone)]
pub struct OsKeyringStore {
    service_name: String,
}

#[cfg(feature = "os-keyring")]
impl Default for OsKeyringStore {
    fn default() -> Self {
        Self::new(DEFAULT_KEYRING_SERVICE)
    }
}

#[cfg(feature = "os-keyring")]
impl OsKeyringStore {
    pub fn new(service_name: impl Into<String>) -> Self {
        Self {
            service_name: service_name.into(),
        }
    }

    /// Derive a stable OS keyring service namespace scoped to `data_dir` so separate data
    /// directories (e.g. production vs isolated tests) never overwrite each other's credentials.
    pub fn for_data_dir(data_dir: &Path) -> Self {
        let canonical = data_dir
            .canonicalize()
            .unwrap_or_else(|_| data_dir.to_path_buf());
        let norm = canonical.to_string_lossy().to_ascii_lowercase();
        let digest = Sha256::digest(norm.as_bytes());
        let suffix = hex::encode(&digest[..6]);
        Self::new(format!("{DEFAULT_KEYRING_SERVICE}.{suffix}"))
    }

    pub fn service_name(&self) -> &str {
        &self.service_name
    }
}

// The keyring crate uses its in-memory mock on Android. Use the application Keystore
// bridge there so the metadata authentication key survives process restarts.
#[cfg(all(feature = "os-keyring", target_os = "android"))]
#[path = "android_keyring.rs"]
mod android;

#[cfg(all(feature = "os-keyring", not(target_os = "android")))]
impl CredentialStore for OsKeyringStore {
    fn set_secret(&self, account: &str, secret: &[u8]) -> AppResult<()> {
        let entry = keyring::Entry::new(&self.service_name, account)
            .map_err(|e| AppError::IoError(format!("keyring entry error ({account}): {e}")))?;
        let encoded = Zeroizing::new(BASE64.encode(secret));
        entry
            .set_password(&encoded)
            .map_err(|e| AppError::IoError(format!("keyring set_secret failed ({account}): {e}")))
    }

    fn get_secret(&self, account: &str) -> AppResult<Option<Zeroizing<Vec<u8>>>> {
        let entry = keyring::Entry::new(&self.service_name, account)
            .map_err(|e| AppError::IoError(format!("keyring entry error ({account}): {e}")))?;
        match entry.get_password() {
            Ok(encoded) => {
                let encoded = Zeroizing::new(encoded);
                let decoded = BASE64.decode(encoded.as_bytes()).map_err(|e| {
                    AppError::CryptoIntegrityFailed(format!(
                        "corrupted base64 secret in keyring ({account}): {e}"
                    ))
                })?;
                Ok(Some(Zeroizing::new(decoded)))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(AppError::IoError(format!(
                "keyring get_secret failed ({account}): {e}"
            ))),
        }
    }

    fn delete_secret(&self, account: &str) -> AppResult<()> {
        let entry = keyring::Entry::new(&self.service_name, account)
            .map_err(|e| AppError::IoError(format!("keyring entry error ({account}): {e}")))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AppError::IoError(format!(
                "keyring delete_secret failed ({account}): {e}"
            ))),
        }
    }
}

/// Thread-safe in-memory credential store for deterministic tests and headless CI.
#[derive(Debug, Default)]
pub struct MemoryKeyringStore {
    entries: RwLock<HashMap<String, Zeroizing<Vec<u8>>>>,
}

impl MemoryKeyringStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn contains(&self, account: &str) -> bool {
        self.entries.read().contains_key(account)
    }

    pub fn len(&self) -> usize {
        self.entries.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.read().is_empty()
    }
}

impl CredentialStore for MemoryKeyringStore {
    fn set_secret(&self, account: &str, secret: &[u8]) -> AppResult<()> {
        self.entries
            .write()
            .insert(account.to_string(), Zeroizing::new(secret.to_vec()));
        Ok(())
    }

    fn get_secret(&self, account: &str) -> AppResult<Option<Zeroizing<Vec<u8>>>> {
        Ok(self.entries.read().get(account).cloned())
    }

    fn delete_secret(&self, account: &str) -> AppResult<()> {
        self.entries.write().remove(account);
        Ok(())
    }
}
