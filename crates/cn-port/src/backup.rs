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
use cn_crypto::{read_blob_header_from_file, VaultMeta};
use cn_storage::{blob_file_path, ensure_workspace_layout, validate_blob_id, VaultDb};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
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
    export_vault_backup_for_device(db, workspace_dir, input, None)
}

pub fn export_vault_backup_for_device(
    db: &VaultDb,
    workspace_dir: &Path,
    input: &ExportVaultBackupInput,
    device_id: Option<&str>,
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
    if db.workspace_id() != meta.workspace_id || meta.workspace_id != input.workspace_id {
        return Err(AppError::InvalidInput(
            "备份的工作空间与数据库不匹配".into(),
        ));
    }
    let output_path = PathBuf::from(&input.output_file_path);
    if !output_path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cnote-vault"))
    {
        return Err(AppError::InvalidInput(
            "请选择 .cnote-vault 备份文件名".into(),
        ));
    }

    // Perform consistent SQLCipher online backup to an isolated temporary file
    let tmp_dir = workspace_dir
        .join("backups")
        .join(format!(".tmp_backup_{}", new_id()));
    fs::create_dir_all(&tmp_dir)?;
    let tmp_db_path = tmp_dir.join("vault.db");

    let backup_res = (|| -> AppResult<ExportResult> {
        let required = db.backup_inventory(&tmp_db_path, device_id)?;
        let db_size_bytes = fs::metadata(&tmp_db_path)?.len();

        let parent = output_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let tmp_zip = tempfile::NamedTempFile::new_in(parent)?;

        // Gather all `.cnblob` files under `<workspace_dir>/blobs/`
        let blobs_root = workspace_dir.join("blobs");
        let mut blob_files: Vec<(String, PathBuf)> = Vec::new();
        if blobs_root.exists() {
            for entry in WalkDir::new(&blobs_root) {
                let entry = entry.map_err(|e| AppError::IoError(e.to_string()))?;
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("cnblob") {
                    continue;
                }
                let id = path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default();
                let header = read_blob_header_from_file(path)?;
                header.verify_context(db.workspace_id(), id)?;
                if blob_file_path(workspace_dir, id)? != path
                    || header.expected_encrypted_size()? != fs::metadata(path)?.len()
                {
                    return Err(AppError::CryptoIntegrityFailed(
                        "附件路径错误或密文不完整".into(),
                    ));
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
        let found: std::collections::HashSet<_> = blob_files.iter().map(|(_, path)| path).collect();
        let mut missing = 0;
        for id in required {
            if !found.contains(&blob_file_path(workspace_dir, &id)?) {
                missing += 1;
            }
        }
        if missing > 0 {
            return Err(AppError::InvalidInput(format!(
                "本地缺少 {missing} 个附件或缩略图文件，未生成备份。请先下载或同步完整附件。"
            )));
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
            let mut zip = ZipWriter::new(tmp_zip.as_file());

            let stored_opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .large_file(true);
            let deflated_opts =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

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

        let bytes_written = tmp_zip.as_file().metadata()?.len();
        let pages_exported = db.get_page_tree()?.len() as u32;
        tmp_zip.persist(&output_path).map_err(|e| e.error)?;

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
    restore_limited(backup_file_path, target_workspace_dir, u64::MAX)
}

pub fn restore_limited(
    backup_file_path: &Path,
    target_workspace_dir: &Path,
    max_bytes: u64,
) -> AppResult<RestoreBackupResult> {
    if !backup_file_path.exists() {
        return Err(AppError::NotFound(format!(
            "backup archive '{}' not found",
            backup_file_path.display()
        )));
    }

    let file = File::open(backup_file_path)?;
    if file.metadata()?.len() > max_bytes {
        return Err(AppError::InvalidInput("归档文件过大".into()));
    }
    let mut archive = ZipArchive::new(file).map_err(map_zip_err)?;

    let manifest: BackupManifest = read_metadata(&mut archive, "manifest.json")?;
    let meta: VaultMeta = read_metadata(&mut archive, "vault.meta")?;
    meta.validate()?;
    validate_blob_id(&meta.workspace_id)?;
    if manifest.format_version != BACKUP_FORMAT_VERSION
        || manifest.workspace_id != meta.workspace_id
        || manifest.db_size_bytes == 0
        || archive.by_name("vault.db").map_err(map_zip_err)?.size() != manifest.db_size_bytes
        || archive.len().checked_sub(3) != Some(manifest.blob_count as usize)
        || (max_bytes != u64::MAX && manifest.blob_count > 4096)
    {
        return Err(AppError::CryptoIntegrityFailed(
            "备份清单与归档内容不一致，或版本不受支持".into(),
        ));
    }

    // Never extract into a user-supplied existing directory, even if it
    // appears empty. On error we only own the directory created here.
    fs::create_dir(target_workspace_dir)?;
    let result = extract_backup(archive, &meta, target_workspace_dir, max_bytes);
    if result.is_err() {
        let _ = fs::remove_dir_all(target_workspace_dir);
    }
    result
}

fn read_metadata<T: DeserializeOwned>(archive: &mut ZipArchive<File>, name: &str) -> AppResult<T> {
    const LIMIT: u64 = 64 * 1024;
    let entry = archive.by_name(name).map_err(map_zip_err)?;
    let mut buf = Vec::new();
    if entry.take(LIMIT + 1).read_to_end(&mut buf)? as u64 > LIMIT {
        return Err(AppError::InvalidInput(format!("备份中的 {name} 过大")));
    }
    serde_json::from_slice(&buf)
        .map_err(|e| AppError::CryptoIntegrityFailed(format!("备份中的 {name} 无效: {e}")))
}

fn extract_backup(
    mut archive: ZipArchive<File>,
    meta: &VaultMeta,
    target_workspace_dir: &Path,
    max_bytes: u64,
) -> AppResult<RestoreBackupResult> {
    ensure_workspace_layout(target_workspace_dir)?;

    let mut blobs_restored: u32 = 0;
    let mut bytes_restored: u64 = 0;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(map_zip_err)?;
        let raw_name = entry.name().to_owned();
        if raw_name == "manifest.json" {
            continue;
        }
        if entry.size() > max_bytes.saturating_sub(bytes_restored) {
            return Err(AppError::InvalidInput("归档解压后超过容量限制".into()));
        }
        if entry.is_dir()
            || (raw_name != "vault.meta"
                && (entry.compression() != CompressionMethod::Stored
                    || entry.size() != entry.compressed_size()))
        {
            return Err(AppError::InvalidInput("归档条目不是有效的密文文件".into()));
        }
        if raw_name.contains("..") || raw_name.starts_with('/') {
            return Err(AppError::InvalidInput(format!(
                "unsafe path in backup archive: '{raw_name}'"
            )));
        }

        let dest_path = match raw_name.as_str() {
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
                let filename = parts[1];
                let Some(blob_id) = filename.strip_suffix(".cnblob") else {
                    return Err(AppError::InvalidInput(format!(
                        "non-cnblob file in backup blobs/: '{other}'"
                    )));
                };
                let path = blob_file_path(target_workspace_dir, blob_id)?;
                if path != target_workspace_dir.join(other) {
                    return Err(AppError::InvalidInput(format!(
                        "invalid blob prefix in backup archive: '{other}'"
                    )));
                }
                blobs_restored += 1;
                path
            }
        };

        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create_new(&dest_path)?;
        let copied = std::io::copy(&mut entry, &mut out_file)?;
        if copied != entry.size() {
            return Err(AppError::CryptoIntegrityFailed("备份文件不完整".into()));
        }
        out_file.sync_all()?;
        bytes_restored += copied;
    }

    Ok(RestoreBackupResult {
        workspace_id: meta.workspace_id.clone(),
        target_dir: target_workspace_dir.to_string_lossy().into_owned(),
        blobs_restored,
        bytes_restored,
    })
}

fn map_zip_err(e: zip::result::ZipError) -> AppError {
    AppError::IoError(format!("zip archive error: {e}"))
}
