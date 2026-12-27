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
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, ZipWriter};

const MAX_ATTACHMENT: usize = 16 * 1024 * 1024;
const MAX_EXPORT: u64 = 64 * 1024 * 1024;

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
    let (blob_id, mime): (String, String) = db.with_conn(|conn| {
        conn.query_row(
            "SELECT CASE WHEN thumb_blob_id = ?1 THEN thumb_blob_id ELSE blob_id END,
                    CASE WHEN thumb_blob_id = ?1 THEN 'image/webp' ELSE mime_type END
               FROM attachments WHERE is_deleted = 0 AND
                    (id = ?1 OR blob_id = ?1 OR thumb_blob_id = ?1) LIMIT 1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| AppError::NotFound("找不到附件".into()))
    })?;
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
