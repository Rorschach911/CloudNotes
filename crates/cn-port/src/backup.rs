//! Cold encrypted `.cnote-vault` backup archive export and restore (DESIGN-02 §6).
//!
//! Security guarantee:
//! - **ZERO decryption** during both export and restore!
//! - Archives `manifest.json` (non-sensitive metadata only), raw `vault.meta`, a consistent
//!   SQLCipher online backup (`VaultDb::online_backup_to`), and all `blobs/<prefix>/*.cnblob`.
//! - Uses `CompressionMethod::Stored` for encrypted files since ciphertext is incompressible.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use cn_core::{new_id, now_ms, AppError, AppResult, ExportResult, ExportVaultBackupInput};
use cn_crypto::VaultMeta;
use cn_storage::{ensure_workspace_layout, validate_blob_id, VaultDb};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const BACKUP_FORMAT_VERSION: u32 = 1;

/// Non-sensitive manifest embedded inside `.cnote-vault` archives.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format_version: u32,
    pub workspace_id: String,
    pub created_at: i64,
    pub db_size_bytes: u64,
    pub blob_count: u32,
}

/// Summary returned after restoring a `.cnote-vault` cold encrypted archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreBackupResult {
    pub workspace_id: String,
    pub target_dir: String,
    pub blobs_restored: u32,
    pub bytes_restored: u64,
}

/// Create a cold encrypted `.cnote-vault` ZIP archive without decrypting any data.
pub fn export_vault_backup(
    db: &VaultDb,
    workspace_dir: &Path,
    input: &ExportVaultBackupInput,
) -> AppResult<ExportResult> {
    let vault_meta_path = workspace_dir.join("vault.meta");
    if !vault_meta_path.exists() {
        return Err(AppError::NotFound(format!(
            "vault.meta not found in {}",
            workspace_dir.display()
        )));
    }
    let meta_bytes = fs::read(&vault_meta_path)?;
    let meta: VaultMeta = serde_json::from_slice(&meta_bytes).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("invalid vault.meta during backup: {e}"))
    })?;
    meta.validate()?;

    // Perform consistent SQLCipher online backup to an isolated temporary file
    let tmp_dir = workspace_dir
        .join("backups")
        .join(format!(".tmp_backup_{}", new_id()));
    fs::create_dir_all(&tmp_dir)?;
    let tmp_db_path = tmp_dir.join("vault.db");

    let backup_res = (|| -> AppResult<ExportResult> {
        db.online_backup_to(&tmp_db_path)?;
        let db_size_bytes = fs::metadata(&tmp_db_path)?.len();

        let output_path = PathBuf::from(&input.output_file_path);
        if let Some(parent) = output_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp_zip_path = output_path.with_extension("cnote-vault.tmp");

        // Gather all `.cnblob` files under `<workspace_dir>/blobs/`
        let blobs_root = workspace_dir.join("blobs");
        let mut blob_files: Vec<(String, PathBuf)> = Vec::new();
        if blobs_root.exists() {
            for entry in WalkDir::new(&blobs_root).into_iter().filter_map(Result::ok) {
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("cnblob") {
                    continue;
                }
                let rel = path.strip_prefix(workspace_dir).map_err(|e| {
                    AppError::IoError(format!("failed to compute relative blob path: {e}"))
                })?;
                let zip_name = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                blob_files.push((zip_name, path.to_path_buf()));
            }
        }
        blob_files.sort_by(|a, b| a.0.cmp(&b.0));

        let manifest = BackupManifest {
            format_version: BACKUP_FORMAT_VERSION,
            workspace_id: meta.workspace_id.clone(),
            created_at: now_ms(),
            db_size_bytes,
            blob_count: blob_files.len() as u32,
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;

        {
            let zip_file = File::create(&tmp_zip_path)?;
            let mut zip = ZipWriter::new(zip_file);

            let stored_opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .large_file(true);
            let deflated_opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated);

            // 1. manifest.json
            zip.start_file("manifest.json", deflated_opts)
                .map_err(map_zip_err)?;
            zip.write_all(&manifest_bytes)?;

            // 2. vault.meta
            zip.start_file("vault.meta", deflated_opts)
                .map_err(map_zip_err)?;
            zip.write_all(&meta_bytes)?;

            // 3. vault.db (encrypted SQLCipher snapshot, stream copy)
            zip.start_file("vault.db", stored_opts)
                .map_err(map_zip_err)?;
            {
                let mut src = File::open(&tmp_db_path)?;
                std::io::copy(&mut src, &mut zip)?;
            }

            // 4. blobs/<prefix>/<blob_id>.cnblob (encrypted containers, stream copy)
            for (zip_name, abs_path) in &blob_files {
                zip.start_file(zip_name, stored_opts).map_err(map_zip_err)?;
                let mut src = File::open(abs_path)?;
                std::io::copy(&mut src, &mut zip)?;
            }

            let file = zip.finish().map_err(map_zip_err)?;
            file.sync_all()?;
        }

        if output_path.exists() {
            let _ = fs::remove_file(&output_path);
        }
        fs::rename(&tmp_zip_path, &output_path)?;

        let bytes_written = fs::metadata(&output_path)?.len();
        let pages_exported = db.get_page_tree()?.len() as u32;

        Ok(ExportResult {
            output_path: output_path.to_string_lossy().into_owned(),
            pages_exported,
            attachments_exported: blob_files.len() as u32,
            bytes_written,
        })
    })();

    // Always clean up temp encrypted backup dir
    let _ = fs::remove_dir_all(&tmp_dir);
    backup_res
}

/// Restore a cold encrypted `.cnote-vault` ZIP archive into `target_workspace_dir`
/// without decrypting any vault data.
pub fn restore_vault_backup(
    backup_file_path: &Path,
    target_workspace_dir: &Path,
) -> AppResult<RestoreBackupResult> {
    if !backup_file_path.exists() {
        return Err(AppError::NotFound(format!(
            "backup archive '{}' not found",
            backup_file_path.display()
        )));
    }

    let file = File::open(backup_file_path)?;
    let mut archive = ZipArchive::new(file).map_err(map_zip_err)?;

    // First validate vault.meta exists and passes structural validation
    let meta: VaultMeta = {
        let mut entry = archive.by_name("vault.meta").map_err(|_| {
            AppError::CryptoIntegrityFailed("backup archive missing vault.meta".into())
        })?;
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf)?;
        let m: VaultMeta = serde_json::from_slice(&buf).map_err(|e| {
            AppError::CryptoIntegrityFailed(format!("corrupted vault.meta in backup: {e}"))
        })?;
        m.validate()?;
        m
    };

    // Ensure vault.db is present
    if archive.by_name("vault.db").is_err() {
        return Err(AppError::CryptoIntegrityFailed(
            "backup archive missing vault.db".into(),
        ));
    }

    ensure_workspace_layout(target_workspace_dir)?;

    let mut blobs_restored: u32 = 0;
    let mut bytes_restored: u64 = 0;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(map_zip_err)?;
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry.name().replace('\\', "/");
        if raw_name.contains("..") || raw_name.starts_with('/') {
            return Err(AppError::InvalidInput(format!(
                "unsafe path in backup archive: '{raw_name}'"
            )));
        }

        let dest_path = match raw_name.as_str() {
            "manifest.json" => continue,
            "vault.meta" => target_workspace_dir.join("vault.meta"),
            "vault.db" => target_workspace_dir.join("vault.db"),
            other => {
                // Strictly allowlist `blobs/<2-char>/<valid_blob_id>.cnblob`
                let Some(rest) = other.strip_prefix("blobs/") else {
                    return Err(AppError::InvalidInput(format!(
                        "unexpected entry in backup archive: '{other}'"
                    )));
                };
                let parts: Vec<&str> = rest.split('/').collect();
                if parts.len() != 2 {
                    return Err(AppError::InvalidInput(format!(
                        "invalid blob entry path in backup archive: '{other}'"
                    )));
                }
                let prefix = parts[0];
                let filename = parts[1];
                let Some(blob_id) = filename.strip_suffix(".cnblob") else {
                    return Err(AppError::InvalidInput(format!(
                        "non-cnblob file in backup blobs/: '{other}'"
                    )));
                };
                if prefix.len() != 2 || !prefix.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return Err(AppError::InvalidInput(format!(
                        "invalid blob prefix in backup archive: '{other}'"
                    )));
                }
                validate_blob_id(blob_id)?;
                blobs_restored += 1;
                target_workspace_dir
                    .join("blobs")
                    .join(prefix)
                    .join(filename)
            }
        };

        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create(&dest_path)?;
        let copied = std::io::copy(&mut entry, &mut out_file)?;
        out_file.sync_all()?;
        bytes_restored += copied;
    }

    Ok(RestoreBackupResult {
        workspace_id: meta.workspace_id,
        target_dir: target_workspace_dir.to_string_lossy().into_owned(),
        blobs_restored,
        bytes_restored,
    })
}

fn map_zip_err(e: zip::result::ZipError) -> AppError {
    AppError::IoError(format!("zip archive error: {e}"))
}
