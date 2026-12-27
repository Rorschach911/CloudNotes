//! ZIP64 is only a container. The authenticated manifest maps positions to
//! paths. Each member uses the existing chunked vault cipher bound to that
//! snapshot and position. No plaintext paths or temporary plaintext ZIPs.
use cn_core::{new_id, AppError, AppResult};
use cn_crypto::{
    decrypt_aead_packed, decrypt_blob_range_reader, encrypt_aead_packed, encrypt_blob_reader,
    read_blob_header,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const DOMAIN: &str = "cn-server-archive-v1";
const MANIFEST: &str = "manifest";
const MAX_MANIFEST: u64 = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Manifest {
    id: String,
    files: Vec<String>,
}

fn invalid() -> AppError {
    AppError::CryptoIntegrityFailed("invalid or incomplete server backup".into())
}

fn zip_err(err: zip::result::ZipError) -> AppError {
    AppError::StorageError(err.to_string())
}

// Keep unrelated NAS files, secrets, earlier snapshots, temporary files and
// locks out of the export. SHM is a reconstructible WAL index, not durable data.
fn included(path: &str, directory: bool) -> bool {
    if path
        .split('/')
        .any(|p| p.is_empty() || p == "." || p == ".." || p.contains(['\\', ':']))
    {
        return false;
    }
    let parts: Vec<_> = path.split('/').collect();
    let local = match parts.as_slice() {
        ["accounts.enc" | "security-audit.enc" | super::SETTINGS] => return !directory,
        ["users"] | ["users", _] => return directory,
        ["users", _, rest @ ..] => rest,
        other => other,
    };
    if directory {
        return matches!(
            local,
            ["web-credentials" | "blind_capture" | "workspaces"]
                | ["workspaces", _]
                | ["workspaces", _, "blobs"]
                | ["workspaces", _, "blobs", _]
        );
    }
    match local {
        ["workspace_registry.json"
        | "security.meta"
        | "device.id"
        | "recovery_envelope.meta"
        | "mcp_config.json"
        | "background_config.json"]
        | ["web-credentials", "cn_meta_hmac_key" | "cn_device_secret" | "cn_blind_queue_key"]
        | ["workspaces", _, "vault.meta" | "vault.db" | "vault.db-wal" | "vault.db-journal"] => {
            true
        }
        ["blind_capture", name] => name.ends_with(".cnbq"),
        ["workspaces", _, "blobs", _, name] => name.ends_with(".cnblob"),
        _ => false,
    }
}

pub(super) fn write(out: &mut File, data: &Path, key: &[u8; 32]) -> AppResult<()> {
    let mut zip = ZipWriter::new(out);
    let options = SimpleFileOptions::default()
        .large_file(true)
        .compression_method(CompressionMethod::Stored);
    let mut manifest = Manifest {
        id: new_id(),
        files: Vec::new(),
    };
    let mut walk = WalkDir::new(data).min_depth(1).into_iter();
    while let Some(entry) = walk.next() {
        let entry = entry.map_err(io::Error::from)?;
        let relative = entry.path().strip_prefix(data).map_err(|_| invalid())?;
        let relative = relative
            .to_str()
            .ok_or_else(invalid)?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let kind = entry.file_type();
        if kind.is_dir() {
            if !included(&relative, true) {
                walk.skip_current_dir();
            }
            continue;
        }
        if !kind.is_file() && (included(&relative, true) || included(&relative, false)) {
            return Err(AppError::InvalidInput(
                "unexpected link or special file in vault".into(),
            ));
        }
        if !included(&relative, false) {
            continue;
        }

        let index = manifest.files.len();
        let mut input = File::open(entry.path())?;
        let size = input.metadata()?.len();
        zip.start_file(index.to_string(), options)
            .map_err(zip_err)?;
        encrypt_blob_reader(
            &mut input,
            &mut zip,
            size,
            DOMAIN,
            &format!("{}/{index}", manifest.id),
            key,
        )?;
        manifest.files.push(relative);
    }
    let packed = encrypt_aead_packed(key, &serde_json::to_vec(&manifest)?, DOMAIN.as_bytes())?;
    if packed.len() as u64 > MAX_MANIFEST {
        return Err(AppError::StorageError("backup manifest too large".into()));
    }
    zip.start_file(MANIFEST, options).map_err(zip_err)?;
    zip.write_all(&packed)?;
    zip.finish().map_err(zip_err)?;
    Ok(())
}

pub(super) fn read(source: File, key: &[u8; 32], target: Option<&Path>) -> AppResult<()> {
    let mut zip = ZipArchive::new(source).map_err(zip_err)?;
    let mut packed = Vec::new();
    zip.by_name_seek(MANIFEST)
        .map_err(zip_err)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut packed)?;
    if packed.len() as u64 > MAX_MANIFEST {
        return Err(invalid());
    }
    let manifest: Manifest =
        serde_json::from_slice(&decrypt_aead_packed(key, &packed, DOMAIN.as_bytes())?)?;
    if zip.len() != manifest.files.len() + 1 || !manifest.files.iter().any(|p| p == "accounts.enc")
    {
        return Err(invalid());
    }

    for (index, path) in manifest.files.iter().enumerate() {
        if !included(path, false) {
            return Err(invalid());
        }
        let mut dest: Box<dyn Write> = match target {
            None => Box::new(io::sink()),
            Some(root) => {
                let path = root.join(path);
                fs::create_dir_all(path.parent().ok_or_else(invalid)?)?;
                Box::new(File::create_new(path)?)
            }
        };
        let name = index.to_string();
        let len = zip.by_name(&name).map_err(zip_err)?.compressed_size();
        let mut input = zip.by_name_seek(&name).map_err(zip_err)?;
        let size = read_blob_header(&mut input)?.plain_size;
        let context = format!("{}/{index}", manifest.id);
        let mut start = 0;
        // Even an empty file has a tag to authenticate.
        loop {
            let end = size.min(start + 1024 * 1024);
            let chunk =
                decrypt_blob_range_reader(&mut input, len, DOMAIN, &context, key, start, end)?;
            dest.write_all(&chunk)?;
            if end == size {
                break;
            }
            start = end;
        }
    }
    Ok(())
}
