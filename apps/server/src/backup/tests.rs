use super::*;
use cn_core::HlcClock;
use cn_storage::VaultDb;
use std::io::{Read, Seek, SeekFrom, Write};
use tempfile::{tempdir, TempDir};

const KEY: [u8; 32] = [8; 32];

fn setup() -> (TempDir, Backups) {
    let data = tempdir().unwrap();
    fs::write(
        data.path().join("accounts.enc"),
        b"private authenticator credentials",
    )
    .unwrap();
    let service = Backups::open_in(data.path(), &data.path().join(DEFAULT_DIR), KEY).unwrap();
    (data, service)
}

#[test]
fn daily_schedule_persists_and_catches_up_once() {
    let (_data, mut b) = setup();
    assert_eq!(b.status().unwrap().next_run_at, None);
    let daily = Schedule {
        enabled: true,
        ..Schedule::default()
    };
    let utc_19 = 19 * 60 * MINUTE;
    assert_eq!(daily.next(0), Some(utc_19)); // 03:00 at UTC+8
    assert_eq!(daily.next(utc_19), Some(utc_19 + DAY));
    for schedule in [
        Schedule {
            retain: 91,
            ..daily
        },
        Schedule { retain: 0, ..daily },
        Schedule { hour: 24, ..daily },
        Schedule {
            minute: 60,
            ..daily
        },
        Schedule {
            utc_offset_minutes: -721,
            ..daily
        },
    ] {
        assert!(b.configure(schedule).is_err());
    }
    b.configure(daily).unwrap();
    b.settings.next_run_at = Some(now_ms() - DAY * 10);
    b.save(&b.settings).unwrap();
    let mut restarted = Backups::open_in(&b.data, &b.dir, KEY).unwrap();
    restarted.tick();
    let mut second = Backups::open_in(&b.data, &b.dir, KEY).unwrap();
    second.tick();
    let status = second.status().unwrap();
    assert!(status.schedule.enabled && status.next_run_at.unwrap() > now_ms());
    assert_eq!(status.backups.len(), 1);
    assert!(Backups::open_in(&b.data, &b.dir, [7; 32]).is_err());
}

#[test]
fn rotate_after_verification_only() {
    let (_data, mut b) = setup();
    b.configure(Schedule {
        retain: 90,
        ..Schedule::default()
    })
    .unwrap();
    fs::write(b.dir.join("README"), b"untouched").unwrap();
    let oldest = b.create().unwrap().backups.remove(0);
    for _ in 0..89 {
        b.create().unwrap();
    }
    assert!(b.download(&oldest.name).is_ok());
    let newest = b.create().unwrap().backups;
    assert_eq!(newest.len(), 90);
    assert!(newest.windows(2).all(|e| e[0].created_at > e[1].created_at));
    assert!(!b.dir.join(oldest.name).exists());
    b.configure(Schedule {
        retain: 1,
        enabled: true,
        ..Schedule::default()
    })
    .unwrap();
    fs::remove_file(b.data.join("accounts.enc")).unwrap();
    b.settings.next_run_at = Some(0);
    b.tick();
    let status = b.status().unwrap();
    assert!(status.last_error.is_some());
    assert!(status.next_run_at.unwrap() > now_ms());
    assert_eq!(status.backups.len(), 90);
    fs::write(b.data.join("accounts.enc"), b"restored").unwrap();
    assert_eq!(b.create().unwrap().backups.len(), 1);
    assert_eq!(fs::read_dir(&b.dir).unwrap().count(), 2);
    assert!(b.download("../accounts.enc").is_err());
    assert!(b.download("README").is_err());
}

#[test]
fn round_trip_accounts_attachments_and_live_sqlcipher_wal() {
    let (data, mut b) = setup();
    let db_path = "users/01USER/workspaces/01WS/vault.db";
    let blob = "users/01USER/workspaces/01WS/blobs/01/01ID.cnblob";
    let payload = vec![0xab; 1024 * 1024 + 11];
    fs::create_dir_all(data.path().join(blob).parent().unwrap()).unwrap();
    fs::write(data.path().join(blob), &payload).unwrap();
    fs::write(data.path().join("security.meta"), b"root vault metadata").unwrap();
    fs::write(
        data.path().join("security-audit.enc"),
        b"private audit events",
    )
    .unwrap();
    fs::write(data.path().join("device.id"), []).unwrap();
    for excluded in [
        ".env",
        ".server.lock",
        "accounts.enc.tmp",
        "security-audit.enc.tmp",
        "users/01USER/security-audit.enc",
        "mcp-grants.enc",
        "CLOUDNOTES_KEY",
    ] {
        fs::write(data.path().join(excluded), b"never export this").unwrap();
    }
    let db = VaultDb::open(data.path().join(db_path), "01WS", &[4; 32]).unwrap();
    db.set_kv("sample", "123", &HlcClock::new("test")).unwrap();
    assert!(data.path().join(format!("{db_path}-wal")).exists());
    let entry = b.create().unwrap().backups.remove(0);
    let path = b.dir.join(entry.name);
    let bytes = fs::read(&path).unwrap();
    for marker in [
        "private authenticator credentials",
        "private audit events",
        "security-audit.enc",
        "root vault metadata",
        "vault.db",
        "accounts.enc",
    ] {
        assert!(!bytes.windows(marker.len()).any(|w| w == marker.as_bytes()));
    }

    let target = tempdir().unwrap();
    let dst = target.path();
    assert!(restore(&path, dst, [0; 32]).is_err());
    assert_eq!(fs::read_dir(dst).unwrap().count(), 0);
    restore(&path, dst, KEY).unwrap();
    assert!(restore(&path, dst, KEY).is_err()); // Never overwrite a live server.
    assert!(!dst.join(DEFAULT_DIR).exists());
    assert!(!dst.join(".env").exists());
    assert!(!dst.join(".server.lock").exists());
    assert!(!dst.join("accounts.enc.tmp").exists());
    assert!(!dst.join("security-audit.enc.tmp").exists());
    assert!(!dst.join("users/01USER/security-audit.enc").exists());
    assert!(!dst.join("mcp-grants.enc").exists());
    assert!(!dst.join("CLOUDNOTES_KEY").exists());
    assert!(!dst.join(format!("{db_path}-shm")).exists());
    assert_eq!(
        fs::read(dst.join("accounts.enc")).unwrap(),
        b"private authenticator credentials"
    );
    assert_eq!(
        fs::read(dst.join("security.meta")).unwrap(),
        b"root vault metadata"
    );
    assert_eq!(
        fs::read(dst.join("security-audit.enc")).unwrap(),
        b"private audit events"
    );
    assert_eq!(fs::metadata(dst.join("device.id")).unwrap().len(), 0);
    assert_eq!(fs::read(dst.join(blob)).unwrap(), payload);
    let copy = VaultDb::open(dst.join(db_path), "01WS", &[4; 32]).unwrap();
    assert_eq!(copy.get_kv("sample").unwrap().as_deref(), Some("123"));
}

#[test]
fn damaged_member_does_not_publish_a_partial_restore() {
    let (_data, mut b) = setup();
    fs::write(b.data.join("device.id"), b"device id").unwrap();
    let entry = b.create().unwrap().backups.remove(0);
    let path = b.dir.join(entry.name);
    let mut archive = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
    let tag = {
        let file = archive.by_name("1").unwrap();
        file.data_start() + file.size() - 1
    };
    let mut file = File::options().read(true).write(true).open(&path).unwrap();
    file.seek(SeekFrom::Start(tag)).unwrap();
    let mut byte = [0u8];
    file.read_exact(&mut byte).unwrap();
    file.seek(SeekFrom::Start(tag)).unwrap();
    file.write_all(&[byte[0] ^ 1]).unwrap();
    let target = tempdir().unwrap();
    assert!(restore(&path, target.path(), KEY).is_err());
    assert_eq!(fs::read_dir(target.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn external_backup_directory_and_no_followed_links() {
    use std::os::unix::fs::symlink;
    let (data, _) = setup();
    let dir = tempdir().unwrap();
    let mut b = Backups::open_in(data.path(), dir.path(), KEY).unwrap();
    let fake = "cloudnotes-1760000000000.cnserver";
    symlink(data.path().join("accounts.enc"), dir.path().join(fake)).unwrap();
    assert!(b.download(fake).is_err());
    assert_eq!(b.create().unwrap().backups.len(), 1);
    symlink(dir.path(), data.path().join("users")).unwrap();
    assert!(b.create().is_err());
    assert_eq!(b.entries().unwrap().len(), 1);
}
