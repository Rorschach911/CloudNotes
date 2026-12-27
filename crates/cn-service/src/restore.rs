//! Native personal archive recovery. Only publish a workspace after verifying
//! the encrypted DB, every attachment and the local unlock credentials.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use cn_core::{new_id, now_ms, AppError, AppResult, KeyMode, SyncProviderKind};
use cn_crypto::{
    decrypt_blob_range, encrypt_blob_reader, read_blob_header_from_file, VaultKeys, VaultMeta,
};
use cn_security::SecurityGuard;
use cn_storage::{blob_file_path, VaultDb, WorkspaceRegistryEntry};
use zeroize::Zeroizing;

use crate::AppCoreService;

const TRANSFER_LIMIT: u64 = 16 * 1024 * 1024;

impl AppCoreService {
    /// Produce a separate transport key and password. Neither the master
    /// password nor the original sync keys are ever submitted to the server.
    pub fn export_transfer(&self, workspace: &str, output: &Path) -> AppResult<String> {
        let (db, keys, dir) = self.get_or_open_db(workspace)?;
        if !output
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cnote-transfer"))
        {
            return Err(AppError::InvalidInput(
                "请选择 .cnote-transfer 文件名".into(),
            ));
        }
        let code = format!(
            "CN-MOVE-{}",
            cn_crypto::generate_random_key_32()[..16]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let (meta, transfer_keys) = VaultMeta::create_new(
            workspace,
            KeyMode::SharedMaster,
            &code,
            &cn_crypto::generate_recovery_words()?,
            self.kdf_override.clone(),
        )?;
        let staging = tempfile::tempdir_in(&self.data_dir)?;
        let target = staging.path();
        cn_storage::ensure_workspace_layout(target)?;
        meta.save_atomic(target.join("vault.meta"))?;
        let db_path = target.join("vault.db");
        db.copy_to_new_vault(&db_path, &transfer_keys.db_key)?;
        let copy = VaultDb::open(db_path, workspace, &transfer_keys.db_key)?;
        copy.prepare_restored_vault(workspace, u64::MAX)?;
        copy.with_tx(|tx| tx.execute_batch(
            "DELETE FROM sync_cursors; DELETE FROM sync_ops; DELETE FROM page_drafts; DELETE FROM search_history;"
        ).map_err(|e| AppError::StorageError(e.to_string())))?;
        let mut total = 0_u64;
        for id in copy.referenced_blob_ids()? {
            self.security.require_workspace_unlocked(workspace)?;
            let path = blob_file_path(target, &id)?;
            fs::create_dir_all(path.parent().unwrap())?;
            let original = blob_file_path(&dir, &id)?;
            total = total.saturating_add(original.metadata()?.len());
            if total > TRANSFER_LIMIT {
                return Err(AppError::InvalidInput(
                    "迁移包超过服务器 16 MiB 上限".into(),
                ));
            }
            fs::copy(&original, &path)?;
            verify_or_reencrypt_blob(
                &path,
                &id,
                workspace,
                &keys,
                workspace,
                Some(&transfer_keys),
            )?;
        }
        let archive = target.join("migration.cnote-vault");
        let result = cn_port::export_vault_backup(
            &copy,
            target,
            &cn_core::ExportVaultBackupInput {
                workspace_id: workspace.to_owned(),
                output_file_path: archive.to_string_lossy().into_owned(),
            },
        )?;
        if result.bytes_written > TRANSFER_LIMIT {
            return Err(AppError::InvalidInput(
                "迁移包超过服务器 16 MiB 上限".into(),
            ));
        }
        self.security.require_workspace_unlocked(workspace)?;
        let mut dest = tempfile::NamedTempFile::new_in(output.parent().unwrap_or(Path::new(".")))?;
        io::copy(&mut File::open(archive)?, &mut dest)?;
        dest.as_file().sync_all()?;
        dest.persist_noclobber(output).map_err(|e| e.error)?;
        Ok(code)
    }

    /// Authenticated web upload. The web host supplies a temporary local file
    /// and the remaining quota, never a caller-selected filesystem path.
    pub fn import_transfer(
        &self,
        archive: &Path,
        code: &str,
        remaining: u64,
    ) -> AppResult<(String, u32)> {
        if !code
            .strip_prefix("CN-MOVE-")
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(AppError::InvalidInput("请输入客户端生成的迁移码".into()));
        }
        self.restore_archive(archive, code, false, Some(remaining))
    }

    /// Defaults to a new identity. Explicitly joining preserves the original ID
    /// and remote encryption keys, but never imports the provider credentials.
    pub fn restore_vault_backup(
        &self,
        backup: &Path,
        password: &str,
        join_sync: bool,
    ) -> AppResult<(String, u32)> {
        self.restore_archive(backup, password, join_sync, None)
    }

    fn restore_archive(
        &self,
        backup: &Path,
        password: &str,
        join_sync: bool,
        server_quota: Option<u64>,
    ) -> AppResult<(String, u32)> {
        self.security.require_unlocked()?;
        if password.is_empty() {
            return Err(AppError::InvalidInput("请输入创建备份时使用的密码".into()));
        }
        let root = self.data_dir.join("workspaces");
        fs::create_dir_all(&root)?;
        // Resolve only the trusted parent, before extraction. SQLite can
        // then enforce NOFOLLOW on the entire path to the restored vault.
        let staging = tempfile::tempdir_in(root.canonicalize()?)?;
        let dir = staging.path().join("vault");
        let limit = server_quota.map_or(u64::MAX, |quota| quota.min(TRANSFER_LIMIT));
        let restored = cn_port::backup::restore_limited(backup, &dir, limit)?;
        let src = VaultMeta::load(dir.join("vault.meta"))?;
        if server_quota.is_some()
            && (src.key_mode != KeyMode::SharedMaster
                || src.workspace_id.len() != 26
                || restored.blobs_restored > 4096)
        {
            return Err(AppError::InvalidInput("无效的个人迁移包".into()));
        }
        let id = if join_sync {
            src.workspace_id.clone()
        } else {
            new_id()
        };
        self.check_vault_destination(&id)?;

        validate_external_meta(&src)?;
        let keys = unlock_source(&src, password).map_err(|_| {
            AppError::InvalidInput("备份恢复词或密码不正确，或加密信息已损坏".into())
        })?;
        let db_path = dir.join("vault.db");
        let source =
            VaultDb::open_existing(db_path.clone(), &src.workspace_id, &keys.db_key, true)?;
        source.verify_backup_db()?;
        let mut missing = 0;
        for blob_id in source.referenced_blob_ids()? {
            if !blob_file_path(&dir, &blob_id)?.is_file() {
                missing += 1;
            }
        }
        if missing > 0 {
            return Err(AppError::InvalidInput(format!(
                "归档缺少 {missing} 个附件或缩略图文件。请在原设备下载完整附件后重新备份。"
            )));
        }
        let master = self.security.get_cached_master_password()?;
        let recovery = Zeroizing::new(
            self.load_recovery_words_with_password(&master)
                .ok_or_else(|| AppError::InvalidInput("无法读取本机恢复信息，请重新解锁".into()))?,
        );
        let target_password = match src.key_mode {
            KeyMode::SharedMaster => master.as_str(),
            KeyMode::IndependentPassword => password,
        };
        let (meta, target_keys) = if join_sync {
            let local = VaultMeta::wrap_existing_keys(
                &id,
                src.key_mode,
                target_password,
                &recovery,
                self.kdf_override.clone(),
                &keys,
            )?;
            (local, None)
        } else {
            let (local, fresh) = VaultMeta::create_new(
                &id,
                src.key_mode,
                target_password,
                &recovery,
                self.kdf_override.clone(),
            )?;
            source.copy_to_new_vault(&dir.join("new.db"), &fresh.db_key)?;
            (local, Some(fresh))
        };
        drop(source);
        if !join_sync {
            fs::rename(dir.join("new.db"), &db_path)?;
        }

        for_each_archived_blob(&dir, |path, blob_id| {
            self.security.require_unlocked()?;
            verify_or_reencrypt_blob(
                path,
                blob_id,
                &src.workspace_id,
                &keys,
                &id,
                target_keys.as_ref(),
            )
        })?;
        let target_keys = target_keys.unwrap_or(keys);
        let db = VaultDb::open(&db_path, &id, &target_keys.db_key)?;
        db.verify_backup_db()?;
        db.prepare_restored_vault(
            &src.workspace_id,
            server_quota.map_or(u64::MAX, |_| 64 * 1024 * 1024),
        )?;
        let mut profile = db.get_workspace_profile()?;
        if !join_sync {
            profile.name.push_str(if server_quota.is_some() {
                "（迁移副本）"
            } else {
                "（恢复副本）"
            });
            db.set_workspace_profile(&profile, &self.hlc_clock)?;
            if server_quota.is_none() {
                let (ops, _) = cn_sync::engine::collect_full_workspace_snapshot(
                    &db,
                    self.hlc_clock.device_id(),
                )?;
                db.enqueue_restored_snapshot(&ops)?;
            }
        }
        drop(db);
        meta.save_atomic(dir.join("vault.meta"))?;
        if server_quota.is_some_and(|quota| cn_storage::compute_workspace_disk_usage(&dir) > quota)
        {
            return Err(AppError::InvalidInput("账号剩余空间不足".into()));
        }

        self.publish_staged_vault(&dir, &meta, target_keys, &master, SyncProviderKind::None)?;
        Ok((id, restored.blobs_restored))
    }

    pub(crate) fn check_vault_destination(&self, id: &str) -> AppResult<()> {
        let registry = self.registry.read();
        let target = registry.default_workspace_dir(id);
        if registry.get(id).is_some() || target.try_exists()? || target.is_symlink() {
            return Err(occupied());
        }
        Ok(())
    }

    /// Both archive restores and direct cloud joins validate an isolated
    /// directory first. Recheck ownership and credentials under the write lock.
    pub(crate) fn publish_staged_vault(
        &self,
        dir: &Path,
        meta: &VaultMeta,
        target_keys: VaultKeys,
        master: &str,
        provider: SyncProviderKind,
    ) -> AppResult<()> {
        let id = &meta.workspace_id;
        let mut registry = self.registry.write();
        let target = registry.default_workspace_dir(id);
        if registry.get(id).is_some() || target.try_exists()? || target.is_symlink() {
            return Err(occupied());
        }
        if self.security.get_cached_master_password()?.as_str() != master {
            return Err(AppError::InvalidInput(
                "本机保险库凭据已更改，请重新恢复".into(),
            ));
        }
        self.security.register_workspace_keys(id, target_keys)?;
        // Keep the original registry and active workspace unchanged on failure.
        let mut next = registry.clone();
        let mut publish = || -> AppResult<()> {
            fs::rename(dir, &target)?;
            if let Err(err) = next.register(WorkspaceRegistryEntry {
                workspace_id: id.clone(),
                local_path: target.to_string_lossy().into_owned(),
                key_mode: meta.key_mode,
                sync_provider: provider,
                independent_sync: provider != SyncProviderKind::None,
                created_at: now_ms(),
            }) {
                let _ = fs::rename(&target, dir);
                return Err(err);
            }
            Ok(())
        };
        if let Err(err) = publish() {
            self.security.evict_workspace_keys(id);
            return Err(err);
        }
        *registry = next;
        if meta.key_mode == KeyMode::IndependentPassword {
            self.security.evict_workspace_keys(id);
        }
        Ok(())
    }
}

fn occupied() -> AppError {
    AppError::InvalidInput("本机已有该工作空间，无法重复加入。可从备份恢复为独立副本。".into())
}

/// Reject untrusted archive / remote cost parameters before running the KDF.
pub(crate) fn validate_external_meta(src: &VaultMeta) -> AppResult<()> {
    src.validate()?;
    if src.kdf.m_cost_kib > cn_crypto::DEFAULT_M_COST_KIB
        || src.kdf.t_cost > cn_crypto::DEFAULT_T_COST
        || src.kdf.p_cost > cn_crypto::DEFAULT_P_COST
    {
        return Err(AppError::InvalidInput(
            "工作空间使用了不受支持的密码参数".into(),
        ));
    }
    Ok(())
}

/// A blob may be retained for a previous version even when no live attachment
/// references it. Verify exactly the same set during export and recovery.
pub(crate) fn for_each_archived_blob(
    dir: &Path,
    mut visit: impl FnMut(&Path, &str) -> AppResult<()>,
) -> AppResult<()> {
    for prefix in fs::read_dir(dir.join("blobs"))? {
        for file in fs::read_dir(prefix?.path())? {
            let path = file?.path();
            let blob_id = path
                .file_stem()
                .and_then(|v| v.to_str())
                .ok_or_else(|| AppError::InvalidInput("无效的附件文件名".into()))?;
            visit(&path, blob_id)?;
        }
    }
    Ok(())
}

/// Use the existing authenticated range reader to avoid ever writing plaintext
/// to disk or allocating memory proportional to the size of an attachment.
pub(crate) fn verify_or_reencrypt_blob(
    path: &Path,
    blob_id: &str,
    source_id: &str,
    source: &VaultKeys,
    target_id: &str,
    target: Option<&VaultKeys>,
) -> AppResult<()> {
    let size = read_blob_header_from_file(path)?.plain_size;
    let range = |start, end| {
        decrypt_blob_range(
            path,
            source_id,
            blob_id,
            &source.blob_master_key,
            start,
            end,
        )
    };
    if size == 0 {
        range(0, 0)?;
    }
    if let Some(keys) = target {
        let mut offset = 0;
        let mut reader = BlobReader(|buf: &mut [u8]| {
            let end = size.min(offset + buf.len() as u64);
            if end == offset {
                return Ok(0);
            }
            let bytes = range(offset, end).map_err(io::Error::other)?;
            buf[..bytes.len()].copy_from_slice(&bytes);
            offset = end;
            Ok(bytes.len())
        });
        let tmp = path.with_extension("tmp");
        let mut out = File::create_new(&tmp)?;
        encrypt_blob_reader(
            &mut reader,
            &mut out,
            size,
            target_id,
            blob_id,
            &keys.blob_master_key,
        )?;
        out.sync_all()?;
        drop(out);
        fs::rename(tmp, path)?;
    } else {
        const WINDOW: u64 = 1024 * 1024;
        for offset in (0..size).step_by(WINDOW as usize) {
            range(offset, size.min(offset + WINDOW))?;
        }
    }
    Ok(())
}

struct BlobReader<F>(F);

impl<F: FnMut(&mut [u8]) -> io::Result<usize>> Read for BlobReader<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (self.0)(buf)
    }
}

// A PIN belongs to the source device. Portable archives of PIN-only
// installations are opened with their original full recovery kit.
pub(super) fn unlock_source(meta: &VaultMeta, credential: &str) -> AppResult<VaultKeys> {
    if meta.key_mode == KeyMode::SharedMaster
        && credential.split_whitespace().count() == cn_crypto::RECOVERY_WORD_COUNT
    {
        let words = Zeroizing::new(
            credential
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        );
        if let Ok(keys) = meta.unlock_with_recovery(&words) {
            return Ok(keys);
        }
    }
    meta.unlock_with_password(credential)
}
