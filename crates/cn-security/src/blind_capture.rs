//! Encrypted Blind Quick Capture buffer for locked-mode inspiration capture (DESIGN-03 §5.5).
//!
//! When `blind_quick_capture_when_locked` is enabled, notes submitted while locked are
//! AES-256-GCM encrypted and written atomically to `<data_dir>/blind_capture/<ulid>.cnbq`
//! without exposing any existing notes. Once unlocked, `drain()` decrypts and securely
//! wipes all queued `.cnbq` files.

use std::fs;
use std::path::{Path, PathBuf};

use cn_core::{new_id, AppError, AppResult};
use cn_crypto::{
    decrypt_aead_packed, encrypt_aead_packed, generate_random_key_32, secure_wipe_file,
    write_bytes_atomic,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::keyring_store::CredentialStore;
use crate::meta::ACCOUNT_BLIND_QUEUE_KEY;

const BLIND_DIR_NAME: &str = "blind_capture";
const BLIND_FILE_EXT: &str = "cnbq";

/// A single captured note queued while the client was locked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlindCaptureEntry {
    pub id: String,
    pub content: String,
    pub tags: Vec<String>,
    pub created_at: i64,
}

/// Encrypted on-disk append-only buffer for blind quick captures.
#[derive(Debug, Clone)]
pub struct BlindCaptureQueue {
    dir: PathBuf,
}

impl BlindCaptureQueue {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join(BLIND_DIR_NAME),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Encrypt and persist a blind capture entry. Returns the newly generated entry ULID.
    pub fn enqueue(
        &self,
        keyring: &dyn CredentialStore,
        content: &str,
        tags: Vec<String>,
        now_ms: i64,
    ) -> AppResult<String> {
        if content.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "blind quick capture content must not be empty".to_string(),
            ));
        }

        let key = ensure_blind_key(keyring)?;
        let id = new_id();
        let entry = BlindCaptureEntry {
            id: id.clone(),
            content: content.to_string(),
            tags,
            created_at: now_ms,
        };

        let plain = Zeroizing::new(serde_json::to_vec(&entry)?);
        let aad = blind_entry_aad(&id);
        let packed = encrypt_aead_packed(&key, &plain, aad.as_bytes())?;

        let file_path = self.dir.join(format!("{id}.{BLIND_FILE_EXT}"));
        write_bytes_atomic(&file_path, &packed)?;
        Ok(id)
    }

    /// Count currently queued encrypted blind capture files without decrypting them.
    pub fn pending_count(&self) -> usize {
        if !self.dir.exists() {
            return 0;
        }
        fs::read_dir(&self.dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext == BLIND_FILE_EXT)
                    .unwrap_or(false)
            })
            .count()
    }

    /// Decrypt all queued blind captures in capture-time order and securely wipe
    /// the `.cnbq` files from disk. Must only be invoked while unlocked.
    pub fn drain(&self, keyring: &dyn CredentialStore) -> AppResult<Vec<BlindCaptureEntry>> {
        if !self.dir.exists() {
            return Ok(Vec::new());
        }

        let mut files: Vec<(String, PathBuf)> = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some(BLIND_FILE_EXT) {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    files.push((stem.to_string(), path));
                }
            }
        }
        if files.is_empty() {
            return Ok(Vec::new());
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));

        let key_bytes = keyring
            .get_secret(ACCOUNT_BLIND_QUEUE_KEY)?
            .ok_or_else(|| {
                AppError::CryptoIntegrityFailed(
                    "blind quick capture key missing from keyring".to_string(),
                )
            })?;
        let key: [u8; 32] = key_bytes.as_slice().try_into().map_err(|_| {
            AppError::CryptoIntegrityFailed("invalid blind capture key length".to_string())
        })?;
        let key = Zeroizing::new(key);

        let mut drained = Vec::with_capacity(files.len());
        for (id, path) in &files {
            let packed = fs::read(&path)?;
            let aad = blind_entry_aad(id);
            let plain = decrypt_aead_packed(&key, &packed, aad.as_bytes())?;
            let item: BlindCaptureEntry = serde_json::from_slice(&plain).map_err(|e| {
                AppError::CryptoIntegrityFailed(format!("corrupted blind capture entry {id}: {e}"))
            })?;
            drained.push(item);
        }
        // A ULID has a random suffix. Two enqueues in the same system clock
        // tick can therefore sort in reverse of their capture timestamps.
        drained.sort_by_key(|entry| entry.created_at);
        // Don't consume any entries until all of them have been authenticated.
        for (_, path) in files {
            secure_wipe_file(&path)?;
        }
        Ok(drained)
    }
}

fn blind_entry_aad(id: &str) -> String {
    format!("cn-v1-blind-capture:{id}")
}

fn ensure_blind_key(keyring: &dyn CredentialStore) -> AppResult<Zeroizing<[u8; 32]>> {
    if let Some(existing) = keyring.get_secret(ACCOUNT_BLIND_QUEUE_KEY)? {
        if existing.len() == 32 {
            let mut key = Zeroizing::new([0u8; 32]);
            key.copy_from_slice(&existing);
            return Ok(key);
        }
    }
    let fresh = generate_random_key_32();
    keyring.set_secret(ACCOUNT_BLIND_QUEUE_KEY, &*fresh)?;
    Ok(fresh)
}
