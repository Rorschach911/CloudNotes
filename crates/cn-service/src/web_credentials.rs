//! Headless credential storage. The installation key is provided by the host,
//! independently of the volume that stores the encrypted credentials.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use cn_core::{AppError, AppResult};
use cn_crypto::{decrypt_aead_packed, encrypt_aead_packed, write_bytes_atomic};
use cn_security::{
    security_meta_path, BiometricVerifier, CredentialStore, ACCOUNT_BLIND_QUEUE_KEY,
    ACCOUNT_DEVICE_SECRET, ACCOUNT_META_HMAC_KEY,
};
use parking_lot::Mutex;
use zeroize::Zeroizing;

pub(super) struct WebCredentialStore {
    dir: PathBuf,
    key: Zeroizing<[u8; 32]>,
    // write_bytes_atomic uses a fixed temporary name per target.
    writes: Mutex<()>,
}

impl WebCredentialStore {
    pub(super) fn new(data_dir: &Path, key: [u8; 32]) -> AppResult<Self> {
        let dir = data_dir.join("web-credentials");
        if !security_meta_path(data_dir).try_exists()?
            && (dir.join(ACCOUNT_META_HMAC_KEY).try_exists()?
                || data_dir.join("workspace_registry.json").try_exists()?)
        {
            return Err(AppError::CryptoIntegrityFailed(
                "security.meta is missing from an existing installation".into(),
            ));
        }
        Ok(Self {
            dir,
            key: Zeroizing::new(key),
            writes: Mutex::new(()),
        })
    }

    fn path(&self, account: &str) -> AppResult<PathBuf> {
        match account {
            ACCOUNT_META_HMAC_KEY | ACCOUNT_DEVICE_SECRET | ACCOUNT_BLIND_QUEUE_KEY => {
                Ok(self.dir.join(account))
            }
            _ => Err(AppError::InvalidInput("unknown credential account".into())),
        }
    }

    fn aad(account: &str) -> String {
        format!("cn-v1-web-credential:{account}")
    }
}

impl CredentialStore for WebCredentialStore {
    fn set_secret(&self, account: &str, secret: &[u8]) -> AppResult<()> {
        let path = self.path(account)?;
        let encrypted = encrypt_aead_packed(&self.key, secret, Self::aad(account).as_bytes())?;
        let _guard = self.writes.lock();
        write_bytes_atomic(&path, &encrypted)
    }

    fn get_secret(&self, account: &str) -> AppResult<Option<Zeroizing<Vec<u8>>>> {
        match fs::read(self.path(account)?) {
            Ok(bytes) => {
                decrypt_aead_packed(&self.key, &bytes, Self::aad(account).as_bytes()).map(Some)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn delete_secret(&self, account: &str) -> AppResult<()> {
        let _guard = self.writes.lock();
        match fs::remove_file(self.path(account)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

pub(super) struct NoBiometrics;

impl BiometricVerifier for NoBiometrics {
    fn is_available(&self) -> bool {
        false
    }

    fn verify(&self, _reason: &str) -> AppResult<bool> {
        Err(AppError::InvalidInput(
            "biometrics are unavailable on the Web".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_encrypted_and_bound_to_the_account() {
        let root = tempfile::tempdir().unwrap();
        let store = WebCredentialStore::new(root.path(), [9; 32]).unwrap();
        let secret = [4; 32];
        store.set_secret(ACCOUNT_DEVICE_SECRET, &secret).unwrap();
        let device = store.path(ACCOUNT_DEVICE_SECRET).unwrap();
        let blind = store.path(ACCOUNT_BLIND_QUEUE_KEY).unwrap();
        let bytes = fs::read(&device).unwrap();
        assert!(!bytes.windows(secret.len()).any(|chunk| chunk == secret));
        assert_eq!(
            store.get_secret(ACCOUNT_DEVICE_SECRET).unwrap().unwrap().as_slice(),
            &secret
        );
        fs::copy(device, blind).unwrap();
        assert!(matches!(
            store.get_secret(ACCOUNT_BLIND_QUEUE_KEY),
            Err(AppError::CryptoIntegrityFailed(_))
        ));
        store.delete_secret(ACCOUNT_DEVICE_SECRET).unwrap();
        assert!(store.get_secret(ACCOUNT_DEVICE_SECRET).unwrap().is_none());
        assert!(store.set_secret("../bad", &secret).is_err());
    }
}
