//! Best-effort secure file and directory wiping (DESIGN-03 §4).

use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use cn_core::AppResult;
use rand::rngs::OsRng;
use rand::RngCore;
use zeroize::Zeroizing;

const WIPE_BUF_SIZE: usize = 64 * 1024;

/// Overwrite a file on disk with CSPRNG random bytes, then zeros, flush/sync, truncate, and delete.
///
/// Returns `Ok(())` cleanly if the file does not exist.
pub fn secure_wipe_file(path: impl AsRef<Path>) -> AppResult<()> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(());
    }

    // Ensure owner-writable if file was marked read-only (never world-writable on Unix).
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                perms.set_mode(0o600);
            }
            #[cfg(not(unix))]
            {
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
            }
            let _ = fs::set_permissions(path, perms);
        }
    }

    let len = fs::metadata(path)?.len();
    if len > 0 {
        let mut file = OpenOptions::new().write(true).open(path)?;
        let mut buf = Zeroizing::new(vec![0u8; WIPE_BUF_SIZE]);

        // Pass 1: random bytes
        let mut remaining = len;
        while remaining > 0 {
            let n = remaining.min(WIPE_BUF_SIZE as u64) as usize;
            OsRng.fill_bytes(&mut buf[..n]);
            file.write_all(&buf[..n])?;
            remaining -= n as u64;
        }
        file.sync_all()?;

        // Pass 2: zeros
        file.seek(SeekFrom::Start(0))?;
        buf.fill(0);
        let mut remaining = len;
        while remaining > 0 {
            let n = remaining.min(WIPE_BUF_SIZE as u64) as usize;
            file.write_all(&buf[..n])?;
            remaining -= n as u64;
        }
        file.sync_all()?;

        file.set_len(0)?;
        file.sync_all()?;
    }

    fs::remove_file(path)?;
    Ok(())
}

/// Recursively securely wipe all files in `dir` and remove the directory tree.
/// Returns `Ok(())` cleanly if the directory does not exist.
pub fn secure_wipe_dir(dir: impl AsRef<Path>) -> AppResult<()> {
    let dir = dir.as_ref();
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            secure_wipe_dir(&path)?;
        } else {
            secure_wipe_file(&path)?;
        }
    }
    fs::remove_dir(dir)?;
    Ok(())
}
