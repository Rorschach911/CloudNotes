//! Device-local backup scheduling and verified, workspace-scoped rotation.

use std::{fs, path::Path};

use cn_core::{
    new_id, now_ms, AppError, AppResult, ExportResult, ExportVaultBackupInput, KeyMode,
    LocalBackupFile, LocalBackupStatus,
};
use cn_crypto::{write_bytes_atomic, VaultMeta};
use cn_security::SecurityGuard;
use cn_storage::{blob_file_path, VaultDb};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    restore::{for_each_archived_blob, validate_external_meta, verify_or_reencrypt_blob},
    AppCoreService,
};

#[derive(Serialize, Deserialize)]
struct Schedule {
    interval_hours: u32,
    keep: usize,
    last_failure: Option<i64>,
    files: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    id: String,
    created_at: i64,
}

impl Record {
    fn filename(&self) -> String {
        format!("auto-{}.cnote-vault", self.id)
    }
}

impl Schedule {
    fn load(dir: &Path) -> AppResult<Self> {
        let settings = dir.join("schedule.json");
        if !settings.try_exists()? {
            return Ok(Self {
                interval_hours: 0,
                keep: 7,
                last_failure: None,
                files: vec![],
            });
        }
        let mut schedule: Self = serde_json::from_slice(&fs::read(settings)?)?;
        if schedule
            .files
            .iter()
            .any(|f| f.id.len() != 26 || !f.id.bytes().all(|b| b.is_ascii_alphanumeric()))
            || !(1..=90).contains(&schedule.keep)
        {
            return Err(AppError::InvalidInput(
                "本机备份记录损坏，请检查目录".into(),
            ));
        }
        schedule.files.retain(|f| dir.join(f.filename()).is_file());
        Ok(schedule)
    }

    fn save(&self, dir: &Path) -> AppResult<()> {
        write_bytes_atomic(&dir.join("schedule.json"), &serde_json::to_vec(self)?)
    }

    fn status(&self, dir: &Path) -> LocalBackupStatus {
        LocalBackupStatus {
            interval_hours: self.interval_hours,
            keep: self.keep as u32,
            directory: dir.to_string_lossy().into_owned(),
            last_failure: self.last_failure,
            files: self
                .files
                .iter()
                .map(|record| LocalBackupFile {
                    path: dir.join(record.filename()).to_string_lossy().into_owned(),
                    created_at: record.created_at,
                })
                .collect(),
        }
    }

    fn due(&self, now: i64) -> bool {
        self.interval_hours > 0
            && self
                .last_failure
                .is_none_or(|t| now.saturating_sub(t) >= 900_000)
            && self.files.first().is_none_or(|f| {
                now.saturating_sub(f.created_at) >= i64::from(self.interval_hours) * 3_600_000
            })
    }
}

impl AppCoreService {
    /// Reopen and verify the completed archive before replacing any user file.
    /// Stage on the destination filesystem so publication is a single rename.
    pub fn export_verified_backup(
        &self,
        workspace: &str,
        output: &Path,
        max_bytes: u64,
    ) -> AppResult<ExportResult> {
        let (db, keys, ws) = self.get_or_open_db(workspace)?;
        if !output
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cnote-vault"))
        {
            return Err(AppError::InvalidInput(
                "请选择 .cnote-vault 备份文件名".into(),
            ));
        }
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        // SQLite NOFOLLOW rejects links in any component (including macOS
        // /var). Resolve the destination before creating the private staging
        // directory so no links inside the archive are followed.
        let staged = tempfile::tempdir_in(parent.canonicalize()?)?;
        let archive = staged.path().join("archive.cnote-vault");
        let mut result = cn_port::backup::export_vault_backup_for_device(
            &db,
            &ws,
            &ExportVaultBackupInput {
                workspace_id: workspace.into(),
                output_file_path: archive.to_string_lossy().into_owned(),
            },
            Some(self.hlc_clock.device_id()),
        )?;
        if result.bytes_written > max_bytes {
            return Err(AppError::InvalidInput(format!(
                "备份超过导出上限 {} MiB",
                max_bytes / 1_048_576
            )));
        }
        let verify = staged.path().join("verify");
        cn_port::restore_vault_backup(&archive, &verify)?;
        let meta = VaultMeta::load(verify.join("vault.meta"))?;
        validate_external_meta(&meta)?;
        // Test the password envelope independently of the active in-memory DB.
        // The independent password is never retained; verify its recovery key.
        let master = self.security.get_cached_master_password()?;
        let recovered = match meta.key_mode {
            KeyMode::SharedMaster => meta.unlock_with_password(&master)?,
            KeyMode::IndependentPassword => {
                let recovery =
                    Zeroizing::new(self.load_recovery_words_with_password(&master).ok_or_else(
                        || AppError::InvalidInput("无法读取本机恢复信息，请重新解锁".into()),
                    )?);
                meta.unlock_with_recovery(&recovery)?
            }
        };
        if recovered.dek != keys.dek {
            return Err(AppError::CryptoIntegrityFailed("备份密钥不匹配".into()));
        }
        let copy =
            VaultDb::open_existing(verify.join("vault.db"), workspace, &recovered.db_key, true)?;
        copy.verify_backup_db()?;
        for id in copy.referenced_blob_ids()? {
            if !blob_file_path(&verify, &id)?.is_file() {
                return Err(AppError::CryptoIntegrityFailed("备份缺少附件".into()));
            }
        }
        for_each_archived_blob(&verify, |path, id| {
            self.security.require_workspace_unlocked(workspace)?;
            verify_or_reencrypt_blob(path, id, workspace, &recovered, workspace, None)
        })?;
        self.security.require_workspace_unlocked(workspace)?;
        if meta != VaultMeta::load(ws.join("vault.meta"))? {
            return Err(AppError::CryptoIntegrityFailed(
                "备份时密码已变更，请重试".into(),
            ));
        }
        fs::rename(&archive, output)?;
        result.output_path = output.to_string_lossy().into_owned();
        Ok(result)
    }

    pub fn local_backup_status(&self, workspace: &str) -> AppResult<LocalBackupStatus> {
        let _gate = self.backup_gate.lock();
        let (_, _, ws) = self.get_or_open_db(workspace)?;
        let dir = ws.join("backups/automatic");
        Ok(Schedule::load(&dir)?.status(&dir))
    }

    pub fn set_local_backup_schedule(
        &self,
        workspace: &str,
        hours: u32,
        keep: usize,
    ) -> AppResult<LocalBackupStatus> {
        let _gate = self.backup_gate.lock();
        if !matches!(hours, 0 | 1 | 6 | 12 | 24 | 168) || !(1..=90).contains(&keep) {
            return Err(AppError::InvalidInput(
                "备份间隔无效，或保留数量不在 1–90 之间".into(),
            ));
        }
        let (_, _, ws) = self.get_or_open_db(workspace)?;
        let dir = ws.join("backups/automatic");
        let mut schedule = Schedule::load(&dir)?;
        schedule.interval_hours = hours;
        schedule.keep = keep;
        schedule.save(&dir)?;
        Ok(schedule.status(&dir))
    }

    pub fn run_local_backup(&self, workspace: &str, force: bool) -> AppResult<LocalBackupStatus> {
        let _gate = self.backup_gate.lock();
        let (_, _, ws) = self.get_or_open_db(workspace)?;
        let dir = ws.join("backups/automatic");
        let mut schedule = Schedule::load(&dir)?;
        if !force && !schedule.due(now_ms()) {
            return Ok(schedule.status(&dir));
        }
        fs::create_dir_all(&dir)?;
        let next = Record {
            id: new_id(),
            created_at: now_ms(),
        };
        if let Err(err) =
            self.export_verified_backup(workspace, &dir.join(next.filename()), u64::MAX)
        {
            schedule.last_failure = Some(now_ms());
            schedule.save(&dir)?;
            return Err(err);
        }
        schedule.last_failure = None;
        schedule.files.insert(0, next);
        // Persist the verified replacement before deleting any older file.
        schedule.save(&dir)?;
        while schedule.files.len() > schedule.keep {
            if let Some(oldest) = schedule.files.last() {
                fs::remove_file(dir.join(oldest.filename()))?;
            }
            schedule.files.pop();
        }
        schedule.save(&dir)?;
        Ok(schedule.status(&dir))
    }

    pub fn run_due_backups(&self) {
        let entries = self.registry.read().list().to_owned();
        for entry in entries {
            if self.security.is_workspace_unlocked(&entry.workspace_id)
                && Path::new(&entry.local_path)
                    .join("backups/automatic/schedule.json")
                    .is_file()
            {
                let _ = self.run_local_backup(&entry.workspace_id, false);
            }
        }
    }
}
