//! The caller holds the server writer lock throughout each snapshot. All durable
//! SQLCipher files, including live WALs, must stay unchanged until copied.
mod archive;

#[cfg(test)]
mod tests;

use cn_core::{now_ms, AppError, AppResult};
use cn_crypto::{decrypt_aead_packed, encrypt_aead_packed, hkdf_sha256_32, write_bytes_atomic};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, File},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const SETTINGS: &str = "backup-settings.enc";
const SETTINGS_AAD: &[u8] = b"cn-server-backup-settings-v1";
const DEFAULT_DIR: &str = "backups-web";
const MINUTE: i64 = 60_000;
const DAY: i64 = 1440 * MINUTE;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub enabled: bool,
    pub hour: u8,
    pub minute: u8,
    pub utc_offset_minutes: i32,
    pub retain: u8,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            enabled: false,
            hour: 3,
            minute: 0,
            utc_offset_minutes: 480,
            retain: 30,
        }
    }
}

impl Schedule {
    fn validate(&self) -> AppResult<()> {
        if self.hour > 23
            || self.minute > 59
            || !(-720..=840).contains(&self.utc_offset_minutes)
            || !(1..=90).contains(&self.retain)
        {
            return Err(AppError::InvalidInput("invalid backup schedule".into()));
        }
        Ok(())
    }

    fn next(&self, now: i64) -> Option<i64> {
        self.enabled.then(|| {
            let offset = i64::from(self.utc_offset_minutes) * MINUTE;
            let midnight = (now + offset).div_euclid(DAY) * DAY - offset;
            let today = midnight + (i64::from(self.hour) * 60 + i64::from(self.minute)) * MINUTE;
            if today > now {
                today
            } else {
                today + DAY
            }
        })
    }
}

#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    pub created_at: i64,
    pub size: u64,
}

#[derive(Serialize)]
pub struct Status {
    pub schedule: Schedule,
    pub next_run_at: Option<i64>,
    pub last_error: Option<String>,
    pub backups: Vec<Entry>,
}

#[derive(Default, Serialize, Deserialize)]
struct Settings {
    #[serde(default)]
    snapshot_limit: Option<u16>,
    schedule: Schedule,
    next_run_at: Option<i64>,
}

pub struct Backups {
    data: PathBuf,
    dir: PathBuf,
    key: Zeroizing<[u8; 32]>,
    settings: Settings,
    last_error: Option<String>,
}

fn backup_key(key: [u8; 32]) -> AppResult<Zeroizing<[u8; 32]>> {
    hkdf_sha256_32(&*Zeroizing::new(key), None, b"cn-server-backup-v1")
}

impl Backups {
    pub fn open(data: &Path, key: [u8; 32]) -> AppResult<Self> {
        let dir = env::var_os("CLOUDNOTES_BACKUP_DIR")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| data.join(DEFAULT_DIR));
        Self::open_in(data, &dir, key)
    }

    fn open_in(data: &Path, dir: &Path, key: [u8; 32]) -> AppResult<Self> {
        fs::create_dir_all(dir)?;
        let data = data.canonicalize()?;
        let dir = dir.canonicalize()?;
        if data.starts_with(&dir) || (dir.starts_with(&data) && dir != data.join(DEFAULT_DIR)) {
            return Err(AppError::InvalidInput(
                "choose a dedicated backup directory outside the data directory".into(),
            ));
        }

        let key = backup_key(key)?;
        let settings: Settings = match fs::read(data.join(SETTINGS)) {
            Ok(bytes) => serde_json::from_slice(&decrypt_aead_packed(&key, &bytes, SETTINGS_AAD)?)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
            Err(e) => return Err(e.into()),
        };
        settings.schedule.validate()?;
        Ok(Self {
            data,
            dir,
            key,
            settings,
            last_error: None,
        })
    }

    fn save(&self, settings: &Settings) -> AppResult<()> {
        let encrypted =
            encrypt_aead_packed(&self.key, &serde_json::to_vec(settings)?, SETTINGS_AAD)?;
        write_bytes_atomic(&self.data.join(SETTINGS), &encrypted)
    }

    pub fn snapshot_limit(&self) -> Option<u16> {
        self.settings.snapshot_limit
    }

    pub fn set_snapshot_limit(&mut self, limit: u16) -> AppResult<()> {
        if !(1..=1000).contains(&limit) {
            return Err(AppError::InvalidInput("历史版本数量需为 1 至 1000。".into()));
        }
        let settings = Settings {
            snapshot_limit: Some(limit),
            ..self.settings
        };
        self.save(&settings)?;
        self.settings = settings;
        Ok(())
    }

    pub fn configure(&mut self, schedule: Schedule) -> AppResult<Status> {
        schedule.validate()?;
        let settings = Settings {
            snapshot_limit: self.settings.snapshot_limit,
            schedule,
            next_run_at: schedule.next(now_ms()),
        };
        self.save(&settings)?;
        self.settings = settings;
        self.status()
    }

    pub fn status(&self) -> AppResult<Status> {
        Ok(Status {
            schedule: self.settings.schedule,
            next_run_at: self.settings.next_run_at,
            last_error: self.last_error.clone(),
            backups: self.entries()?,
        })
    }

    fn entries(&self) -> AppResult<Vec<Entry>> {
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            let Some(created_at) = timestamp(&name) else {
                continue;
            };
            if item.file_type()?.is_file() {
                entries.push(Entry {
                    name,
                    created_at,
                    size: item.metadata()?.len(),
                });
            }
        }
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.created_at));
        Ok(entries)
    }

    pub fn download(&self, name: &str) -> AppResult<File> {
        if timestamp(name).is_none()
            || !self
                .dir
                .join(name)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file())
        {
            return Err(AppError::NotFound("backup".into()));
        }
        Ok(File::open(self.dir.join(name))?)
    }

    fn snapshot(&self) -> AppResult<()> {
        let previous = self.entries()?;
        let now = now_ms();
        let created_at = previous
            .first()
            .map_or(now, |entry| now.max(entry.created_at + 1));
        let destination = self.dir.join(format!("cloudnotes-{created_at}.cnserver"));
        if created_at >= 10_000_000_000_000 {
            return Err(AppError::StorageError("invalid backup timestamp".into()));
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.dir)?;
        archive::write(temp.as_file_mut(), &self.data, &self.key)?;
        temp.as_file().sync_all()?;
        archive::read(temp.reopen()?, &self.key, None)?;
        temp.persist_noclobber(destination).map_err(|e| e.error)?;
        // A full volume or failed validation must never cost the last good copy.
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        let keep = usize::from(self.settings.schedule.retain) - 1;
        for old in previous.iter().skip(keep).rev() {
            fs::remove_file(self.dir.join(&old.name))?;
        }
        Ok(())
    }

    pub fn create(&mut self) -> AppResult<Status> {
        let result = self.snapshot();
        self.last_error = result.as_ref().err().map(|e| e.to_string());
        result?;
        self.status()
    }

    pub fn tick(&mut self) {
        let now = now_ms();
        if self.settings.next_run_at.is_none_or(|due| now < due) {
            return;
        }
        // Coalesce missed days (e.g. after a NAS shutdown) into a single run.
        // On failure keep the last persisted due date for retry after restart.
        let result = self.snapshot().and_then(|()| {
            self.settings.next_run_at = self.settings.schedule.next(now_ms());
            self.save(&self.settings)
        });
        self.last_error = result.err().map(|e| {
            self.settings.next_run_at = Some(now_ms() + 15 * MINUTE);
            eprintln!("Scheduled backup failed: {e}");
            e.to_string()
        });
    }
}

fn timestamp(name: &str) -> Option<i64> {
    let value = name
        .strip_prefix("cloudnotes-")?
        .strip_suffix(".cnserver")?;
    if value.len() != 13 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// Offline operation. Only a fully authenticated snapshot may populate a fresh target.
pub fn restore(archive: &Path, target: &Path, key: [u8; 32]) -> AppResult<()> {
    fs::create_dir_all(target)?;
    if !target.symlink_metadata()?.is_dir() || fs::read_dir(target)?.next().is_some() {
        return Err(AppError::InvalidInput(
            "restore target must be an empty directory".into(),
        ));
    }
    let staging = tempfile::tempdir_in(target)?;
    archive::read(
        File::open(archive)?,
        &*backup_key(key)?,
        Some(staging.path()),
    )?;
    for entry in fs::read_dir(staging.path())? {
        let entry = entry?;
        fs::rename(entry.path(), target.join(entry.file_name()))?;
    }
    Ok(())
}
