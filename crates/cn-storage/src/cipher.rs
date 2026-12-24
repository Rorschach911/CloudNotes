use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use cn_core::{AppError, AppResult};

/// Injectable encryption boundary for `.cnblob` encrypted attachments.
///
/// Wave 1 decouples `cn-storage` from `cn-crypto` via this trait so both crates build
/// and test independently; Wave 2 binds the concrete `cn-crypto` streaming AEAD adapter.
pub trait BlobCipher: Send + Sync {
    /// Encrypt raw plaintext bytes into a `.cnblob` container for `(workspace_id, blob_id)`.
    fn encrypt_blob(
        &self,
        workspace_id: &str,
        blob_id: &str,
        plaintext: &[u8],
    ) -> AppResult<Vec<u8>>;

    /// Decrypt a `.cnblob` container back into plaintext, verifying integrity/AAD.
    fn decrypt_blob(
        &self,
        workspace_id: &str,
        blob_id: &str,
        ciphertext: &[u8],
    ) -> AppResult<Vec<u8>>;
}

/// Compute the physically isolated `.cnblob` path: `<workspace_dir>/blobs/<2-char-prefix>/<blob_id>.cnblob`.
pub fn blob_file_path(workspace_dir: &Path, blob_id: &str) -> AppResult<PathBuf> {
    validate_blob_id(blob_id)?;
    let prefix: String = blob_id
        .chars()
        .take(2)
        .collect::<String>()
        .to_ascii_lowercase();
    let prefix = if prefix.len() < 2 {
        format!("{prefix:0<2}")
    } else {
        prefix
    };
    Ok(workspace_dir
        .join("blobs")
        .join(prefix)
        .join(format!("{blob_id}.cnblob")))
}

/// Validate `blob_id` to prevent directory traversal.
pub fn validate_blob_id(blob_id: &str) -> AppResult<()> {
    if blob_id.is_empty()
        || blob_id.len() > 128
        || !blob_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(AppError::InvalidInput(format!(
            "invalid blob_id: '{blob_id}'"
        )));
    }
    Ok(())
}

/// Atomically encrypt and persist a `.cnblob` file into `<workspace_dir>/blobs/<prefix>/<blob_id>.cnblob`.
/// If the blob file already exists (content-hash dedup), skips re-writing and returns `Ok(false)`.
pub fn write_encrypted_blob(
    workspace_dir: &Path,
    workspace_id: &str,
    blob_id: &str,
    plaintext: &[u8],
    cipher: &dyn BlobCipher,
) -> AppResult<bool> {
    let dest = blob_file_path(workspace_dir, blob_id)?;
    if dest.exists() {
        return Ok(false);
    }

    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }

    let ciphertext = cipher.encrypt_blob(workspace_id, blob_id, plaintext)?;
    let tmp = dest.with_extension("cnblob.tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&ciphertext)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &dest)?;
    Ok(true)
}

/// Read and decrypt a `.cnblob` file from `<workspace_dir>/blobs/<prefix>/<blob_id>.cnblob`.
pub fn read_encrypted_blob(
    workspace_dir: &Path,
    workspace_id: &str,
    blob_id: &str,
    cipher: &dyn BlobCipher,
) -> AppResult<Vec<u8>> {
    let path = blob_file_path(workspace_dir, blob_id)?;
    if !path.exists() {
        return Err(AppError::NotFound(format!("blob '{blob_id}' not found")));
    }
    let ciphertext = fs::read(&path)?;
    cipher.decrypt_blob(workspace_id, blob_id, &ciphertext)
}

/// Best-effort overwrite & remove orphaned `.cnblob` files from disk.
pub fn shred_blob_files(workspace_dir: &Path, blob_ids: &[String]) -> AppResult<u32> {
    let mut removed = 0u32;
    for blob_id in blob_ids {
        let Ok(path) = blob_file_path(workspace_dir, blob_id) else {
            continue;
        };
        if !path.exists() {
            continue;
        }
        if let Ok(meta) = fs::metadata(&path) {
            let len = meta.len() as usize;
            if len > 0 {
                if let Ok(mut f) = fs::OpenOptions::new().write(true).open(&path) {
                    let zeros = vec![0u8; len.min(65536)];
                    let mut remaining = len;
                    while remaining > 0 {
                        let chunk = remaining.min(zeros.len());
                        if f.write_all(&zeros[..chunk]).is_err() {
                            break;
                        }
                        remaining -= chunk;
                    }
                    let _ = f.sync_all();
                }
            }
        }
        fs::remove_file(&path)?;
        removed += 1;
    }
    Ok(removed)
}
