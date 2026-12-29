//! Browser uploads and downloads never use filenames supplied by the client as
//! paths on the server. Export scratch space lives in the container's tmpfs.

use std::{fs, io, path::Path};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use cn_core::{
    AppError, AppResult, ExportMarkdownInput, ExportPageInput, ExportResult,
    IngestAttachmentBytesInput, PageExportFormat,
};
use cn_service::AppCoreService;
use cn_storage::{validate_blob_id, CnCryptoBlobCipher};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;
use zeroize::Zeroizing;
use zip::{write::SimpleFileOptions, ZipWriter};

const MAX_ATTACHMENT: usize = 16 * 1024 * 1024;
const MAX_EXPORT: u64 = 64 * 1024 * 1024;
const READ_CHUNK: u64 = 1024 * 1024;

fn offline_workspace(core: &AppCoreService, workspace_id: &str) -> AppResult<()> {
    validate_blob_id(workspace_id)?;
    if !core
        .registry()
        .read()
        .get(workspace_id)
        .is_some_and(|ws| ws.key_mode == cn_core::KeyMode::SharedMaster)
    {
        return Err(AppError::WorkspaceLocked {
            workspace_id: workspace_id.into(),
        });
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlobUpload {
    workspace_id: String,
    blob_id: String,
    bytes_base64: String,
}

fn invalid_attachment() -> AppError {
    AppError::InvalidInput("附件未上传或内容校验失败，请重试同步。".into())
}

// An offline page may not exist on the server yet. Stage content by digest
// before the operation batch. Unreferenced files cannot be downloaded.
pub fn upload_offline_blob(core: &AppCoreService, args: Value, remaining: u64) -> AppResult<Value> {
    let request: BlobUpload = super::input(args)?;
    let ws = &request.workspace_id;
    let id = &request.blob_id;
    offline_workspace(core, ws)?;
    validate_blob_id(id)?;
    let (db, keys, dir) = core.get_or_open_db(ws)?;
    let encoded = Zeroizing::new(request.bytes_base64);
    if encoded.len() > MAX_ATTACHMENT.div_ceil(3) * 4 {
        return Err(invalid_attachment());
    }
    let bytes = Zeroizing::new(
        BASE64
            .decode(encoded.as_bytes())
            .map_err(|_| invalid_attachment())?,
    );
    let digest = hex::encode(Sha256::digest(&*bytes));
    if bytes.len() > MAX_ATTACHMENT
        || (id != &digest[..32] && id != &format!("th_{}", &digest[..28]))
    {
        return Err(invalid_attachment());
    }
    let path = cn_storage::blob_file_path(&dir, id)?;
    let chunks = bytes
        .len()
        .div_ceil(cn_crypto::CNBLOB_DEFAULT_CHUNK_SIZE)
        .max(1);
    let size = bytes.len() + cn_crypto::CNBLOB_HEADER_SIZE + chunks * cn_crypto::AES_GCM_TAG_LEN;
    // A retry after a lost acknowledgement consumes no additional space.
    if !path.exists() && size as u64 > remaining {
        return Err(AppError::InvalidInput(
            "存储配额不足，请清空回收站或联系管理员。".into(),
        ));
    }
    let cipher = CnCryptoBlobCipher::new(keys);
    if path.exists() {
        let header = cipher.read_file_header(&dir, id)?;
        header.verify_context(ws, id)?;
        if header.plain_size != bytes.len() as u64
            || Zeroizing::new(cipher.decrypt_file_range(&dir, ws, id, 0, header.plain_size)?)
                != bytes
        {
            return Err(invalid_attachment());
        }
    }
    // Record that the caller proved possession of these bytes. Private local
    // KV entries are excluded from backup, replication and client reads.
    let marker = format!("local.upload.{id}");
    let receipt = serde_json::to_string(&(bytes.len(), &digest))?;
    db.with_conn(|conn| {
        conn.execute(
            "INSERT OR REPLACE INTO workspace_kv(key,value_json,updated_at,hlc)
             VALUES(?1,?2,?3,'local')",
            (marker, receipt, cn_core::now_ms()),
        )
        .map_err(|e| AppError::StorageError(e.to_string()))?;
        Ok(())
    })?;
    cn_storage::write_encrypted_blob(&dir, ws, id, &bytes, &cipher)?;
    Ok(Value::Null)
}

// Staging and metadata submission are separate requests. A lost session
// must not leave unreferenced ciphertext permanently consuming the quota.
pub(super) fn expire_uploads(db: &cn_storage::VaultDb, dir: &Path) -> AppResult<()> {
    let cutoff = cn_core::now_ms() - 24 * 60 * 60 * 1000;
    db.with_tx(|tx| {
        let mut stmt = tx
            .prepare(
                "SELECT key FROM workspace_kv WHERE key GLOB 'local.upload.*'
             AND hlc='local' AND updated_at < ?1 LIMIT 128",
            )
            .map_err(|e| AppError::StorageError(e.to_string()))?;
        let keys = stmt
            .query_map([cutoff], |row| row.get::<_, String>(0))
            .map_err(|e| AppError::StorageError(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::StorageError(e.to_string()))?;
        drop(stmt);
        for key in keys {
            let id = &key["local.upload.".len()..];
            let in_use: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM attachments WHERE blob_id=?1 OR thumb_blob_id=?1)",
                    [id],
                    |r| r.get(0),
                )
                .map_err(|e| AppError::StorageError(e.to_string()))?;
            if !in_use {
                if let Ok(path) = cn_storage::blob_file_path(dir, id) {
                    match fs::remove_file(path) {
                        Ok(()) => (),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                        Err(e) => return Err(e.into()),
                    }
                }
            }
            tx.execute("DELETE FROM workspace_kv WHERE key=?1", [key])
                .map_err(|e| AppError::StorageError(e.to_string()))?;
        }
        Ok(())
    })
}

// Enforce the binding between an incoming operation and its encrypted files.
// In particular, never accept paths or client-selected IDs for existing data.
pub(super) fn validate_attachment(
    core: &AppCoreService,
    workspace_id: &str,
    payload: &Value,
) -> AppResult<()> {
    offline_workspace(core, workspace_id)?;
    let (db, keys, dir) = core.get_or_open_db(workspace_id)?;
    let cipher = CnCryptoBlobCipher::new(keys);
    let name = payload["original_name"]
        .as_str()
        .ok_or_else(invalid_attachment)?;
    let mime = payload["mime_type"]
        .as_str()
        .ok_or_else(invalid_attachment)?;
    let blob = payload["blob_id"].as_str().ok_or_else(invalid_attachment)?;
    let hash = payload["sha256_plain"]
        .as_str()
        .ok_or_else(invalid_attachment)?;
    if cn_port::sanitize_filename(name, "attachment.bin") != name
        || mime.len() > 255
        || mime.chars().any(char::is_control)
        || hash.len() != 64
        || hash.get(..32) != Some(blob)
    {
        return Err(invalid_attachment());
    }
    // A history copy can refer to a server attachment which is still being
    // downloaded on this client. Permit reuse only if it is already visible.
    let verify = |id: &str, thumb: bool| -> AppResult<()> {
        validate_blob_id(id)?;
        let header = cipher
            .read_file_header(&dir, id)
            .map_err(|_| invalid_attachment())?;
        header.verify_context(workspace_id, id)?;
        if !thumb && payload["size_bytes"].as_u64() != Some(header.plain_size) {
            return Err(invalid_attachment());
        }
        if let Some(receipt) = db.get_kv(&format!("local.upload.{id}"))? {
            let (size, digest): (u64, String) = serde_json::from_str(&receipt)?;
            if header.plain_size != size
                || size > MAX_ATTACHMENT as u64
                || digest.len() != 64
                || !digest.bytes().all(|b| b.is_ascii_hexdigit())
                || if thumb {
                    id != format!("th_{}", &digest[..28])
                } else {
                    hash != digest
                }
            {
                return Err(invalid_attachment());
            }
        } else {
            if !db
                .visible_attachment_blob(id)?
                .is_some_and(|(resolved, _)| resolved == id)
            {
                return Err(invalid_attachment());
            }
            if thumb {
                if !id.starts_with("th_") {
                    return Err(invalid_attachment());
                }
            } else {
                let matches: bool = db.with_conn(|conn| {
                    conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM attachments
                       WHERE blob_id=?1 AND sha256_plain=?2 AND is_deleted=0)",
                        (id, hash),
                        |r| r.get(0),
                    )
                    .map_err(|e| AppError::StorageError(e.to_string()))
                })?;
                if !matches {
                    return Err(invalid_attachment());
                }
            }
        }
        Ok(())
    };
    verify(blob, false)?;
    if !payload["thumb_blob_id"].is_null() {
        verify(
            payload["thumb_blob_id"]
                .as_str()
                .ok_or_else(invalid_attachment)?,
            true,
        )?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReadChunk {
    workspace_id: String,
    blob_id: String,
    offset: u64,
}

pub(super) fn read_chunk(core: &AppCoreService, request: ReadChunk) -> AppResult<Value> {
    let ws = &request.workspace_id;
    let id = &request.blob_id;
    offline_workspace(core, ws)?;
    validate_blob_id(id)?;
    let (db, keys, dir) = core.get_or_open_db(ws)?;
    if !db
        .visible_attachment_blob(id)?
        .is_some_and(|(found, _)| found == *id)
    {
        // Another device may have deleted this attachment since the last pull.
        return Ok(Value::Null);
    }
    let cipher = CnCryptoBlobCipher::new(keys);
    let header = cipher.read_file_header(&dir, id)?;
    header.verify_context(ws, id)?;
    let start = request.offset;
    if start > header.plain_size || (start != 0 && start == header.plain_size) {
        return Err(invalid_attachment());
    }
    let end = start.saturating_add(READ_CHUNK).min(header.plain_size);
    let bytes = Zeroizing::new(cipher.decrypt_file_range(&dir, ws, id, start, end)?);
    Ok(serde_json::json!({"size":header.plain_size,"bytes_base64":BASE64.encode(&*bytes)}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    code: String,
    bytes_base64: String,
}

pub fn import_transfer(core: &AppCoreService, args: Value, remaining: u64) -> AppResult<Value> {
    let request: Transfer = super::input(args)?;
    let code = zeroize::Zeroizing::new(request.code);
    let invalid = || AppError::InvalidInput("迁移包或迁移码无效，请检查文件和大小（最多 16 MiB）".into());
    if request.bytes_base64.len() > MAX_ATTACHMENT.div_ceil(3) * 4 {
        return Err(invalid());
    }
    let bytes = BASE64.decode(request.bytes_base64).map_err(|_| invalid())?;
    if bytes.is_empty() || bytes.len() > MAX_ATTACHMENT {
        return Err(invalid());
    }
    if bytes.len() as u64 > remaining {
        return Err(AppError::InvalidInput("存储配额不足".into()));
    }
    let temp = tempfile::NamedTempFile::new()?;
    fs::write(temp.path(), bytes)?;
    let (id, files) = core.import_transfer(temp.path(), &code, remaining).map_err(|_| invalid())?;
    super::encode(serde_json::json!({ "workspace_id": id, "blobs_restored": files }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Upload {
    workspace_id: String,
    page_id: String,
    block_id: Option<String>,
    original_name: String,
    mime_type: Option<String>,
    bytes_base64: String,
}

pub(super) fn upload(core: &AppCoreService, request: Upload) -> AppResult<Value> {
    let too_large = || AppError::InvalidInput("网页版附件上限为 16 MiB".into());
    if request.bytes_base64.len() > MAX_ATTACHMENT.div_ceil(3) * 4 {
        return Err(too_large());
    }
    let bytes = BASE64
        .decode(request.bytes_base64)
        .map_err(|_| AppError::InvalidInput("附件编码不正确".into()))?;
    if bytes.len() > MAX_ATTACHMENT {
        return Err(too_large());
    }
    // Verify the page before the storage layer starts writing encrypted blobs.
    let (db, _, _) = core.get_or_open_db(&request.workspace_id)?;
    db.get_page_meta(&request.page_id)?;
    super::encode(core.ingest_attachment_bytes(IngestAttachmentBytesInput {
        workspace_id: request.workspace_id,
        page_id: request.page_id,
        block_id: request.block_id,
        original_name: cn_port::sanitize_filename(&request.original_name, "attachment.bin"),
        mime_type: request.mime_type,
        bytes,
    })?)
}

pub fn blob(core: &AppCoreService, workspace_id: &str, id: &str) -> AppResult<(String, Vec<u8>)> {
    validate_blob_id(workspace_id)?;
    validate_blob_id(id)?;
    let (db, keys, dir) = core.get_or_open_db(workspace_id)?;
    // Accept attachment IDs, content IDs and thumbnail IDs, but never return
    // unreferenced files from the vault or previously deleted attachments.
    let (blob_id, mime) = db.visible_attachment_blob(id)?
        .ok_or_else(|| AppError::NotFound("找不到附件".into()))?;
    let cipher = CnCryptoBlobCipher::new(keys);
    let header = cipher.read_file_header(&dir, &blob_id)?;
    header.verify_context(workspace_id, &blob_id)?;
    if header.plain_size > MAX_ATTACHMENT as u64 {
        return Err(AppError::InvalidInput("网页版附件上限为 16 MiB".into()));
    }
    let body = cipher.decrypt_file_range(&dir, workspace_id, &blob_id, 0, header.plain_size)?;
    // The HTTP layer restricts inline media types and sets nosniff + sandbox.
    Ok((mime, body))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    workspace_id: String,
    page_id: String,
    format: PageExportFormat,
    #[serde(default)]
    output_file_path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Markdown {
    workspace_id: String,
    root_page_id: Option<String>,
    use_wikilinks: bool,
    #[serde(default)]
    output_dir: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Backup {
    workspace_id: String,
    #[serde(default)]
    output_file_path: String,
}

pub(super) fn page(core: &AppCoreService, request: Page) -> AppResult<Value> {
    if !request.output_file_path.is_empty() {
        return Err(super::unsupported());
    }
    let name = match request.format {
        PageExportFormat::Markdown => "page.md",
        PageExportFormat::Docx => "page.docx",
        // PDF uses the browser's print dialog. Never launch a process on the server.
        PageExportFormat::Pdf => return Err(super::unsupported()),
    };
    let (db, keys, ws) = core.get_or_open_db(&request.workspace_id)?;
    let temp = tempfile::tempdir()?;
    let path = temp.path().join(name);
    let result = cn_port::export_page_document(
        &db,
        &ws,
        &CnCryptoBlobCipher::new(keys),
        &ExportPageInput {
            workspace_id: request.workspace_id,
            page_id: request.page_id,
            format: request.format,
            output_file_path: path.to_string_lossy().into_owned(),
        },
    )?;
    if result.attachments_exported > 0 {
        archive(temp.path(), "page.zip", result)
    } else {
        download(&path, name, result)
    }
}

pub(super) fn markdown(core: &AppCoreService, request: Markdown) -> AppResult<Value> {
    if !request.output_dir.is_empty() {
        return Err(super::unsupported());
    }
    let (db, keys, ws) = core.get_or_open_db(&request.workspace_id)?;
    let temp = tempfile::tempdir()?;
    let result = cn_port::export_markdown(
        &db,
        &ws,
        &CnCryptoBlobCipher::new(keys),
        &ExportMarkdownInput {
            workspace_id: request.workspace_id,
            root_page_id: request.root_page_id,
            output_dir: temp.path().to_string_lossy().into_owned(),
            use_wikilinks: request.use_wikilinks,
        },
    )?;
    archive(temp.path(), "cloudnotes.zip", result)
}

pub(super) fn backup(core: &AppCoreService, request: Backup) -> AppResult<Value> {
    if !request.output_file_path.is_empty() {
        return Err(super::unsupported());
    }
    let temp = tempfile::tempdir()?;
    let name = "cloudnotes.cnote-vault";
    let path = temp.path().join(name);
    let result = core.export_verified_backup(&request.workspace_id, &path, MAX_EXPORT)?;
    download(&path, name, result)
}

fn check_size(size: u64) -> AppResult<()> {
    if size > MAX_EXPORT {
        return Err(AppError::InvalidInput("网页版导出上限为 64 MiB".into()));
    }
    Ok(())
}

fn archive(dir: &Path, name: &str, result: ExportResult) -> AppResult<Value> {
    check_size(result.bytes_written)?;
    let temp = tempfile::NamedTempFile::new()?;
    let mut zip = ZipWriter::new(temp.as_file());
    for entry in WalkDir::new(dir) {
        let entry = entry.map_err(io::Error::other)?;
        if entry.file_type().is_file() {
            let relative = entry.path().strip_prefix(dir).map_err(io::Error::other)?;
            zip.start_file_from_path(relative, SimpleFileOptions::default())
                .map_err(io::Error::other)?;
            io::copy(&mut fs::File::open(entry.path())?, &mut zip)?;
        }
    }
    zip.finish().map_err(io::Error::other)?;
    download(temp.path(), name, result)
}

fn download(path: &Path, name: &str, mut result: ExportResult) -> AppResult<Value> {
    result.bytes_written = fs::metadata(path)?.len();
    check_size(result.bytes_written)?;
    result.output_path = name.to_string();
    let mut response = super::encode(result)?;
    response["bytes_base64"] = Value::String(BASE64.encode(fs::read(path)?));
    Ok(response)
}
