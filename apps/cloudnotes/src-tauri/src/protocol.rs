//! Custom streaming decryption protocol `cn-blob://` (DESIGN-03 §3.3 & §4).
//!
//! Serves encrypted `.cnblob` attachments & WebP thumbnails directly from memory with O(1)
//! HTTP Range random-access decryption (206 Partial Content / 200 OK) — ZERO plaintext temp files.

use std::path::PathBuf;

use cn_crypto::{decrypt_blob_http_range, decrypt_blob_range, read_blob_header_from_file};
use cn_security::SecurityGuard;
use cn_storage::{blob_file_path, validate_blob_id};
use percent_encoding::percent_decode_str;
use tauri::http::{header, Request, Response, StatusCode};
use url::Url;

use crate::state::AppCoreService;

/// Structured protocol response separated from `tauri::http::Response` so unit tests can assert
/// status codes, headers, and exact decrypted byte ranges without booting a WebView.
#[derive(Debug, Clone)]
pub struct BlobHttpResponse {
    pub status: u16,
    pub content_type: String,
    pub content_range: Option<String>,
    pub content_length: u64,
    pub body: Vec<u8>,
}

impl BlobHttpResponse {
    fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8".to_string(),
            content_range: None,
            content_length: 0,
            body: Vec::new(),
        }
    }

    pub fn into_tauri_response(self) -> Response<Vec<u8>> {
        let mut builder = Response::builder()
            .status(StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
            .header(header::CONTENT_TYPE, self.content_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CACHE_CONTROL, "no-store, no-cache, must-revalidate")
            .header(header::CONTENT_LENGTH, self.content_length.to_string())
            .header("Access-Control-Allow-Origin", "*");

        if let Some(cr) = self.content_range {
            builder = builder.header(header::CONTENT_RANGE, cr);
        }

        builder.body(self.body).unwrap_or_else(|_| {
            Response::builder()
                .status(StatusCode::INTERNAL_SERVER_ERROR)
                .body(Vec::new())
                .unwrap()
        })
    }
}

/// Parse both standard `cn-blob://localhost/<workspace_id>/<id>` and Windows WebView2 rewritten
/// `http://cn-blob.localhost/<workspace_id>/<id>` (or `https://cn-blob.localhost/...`).
pub fn parse_blob_uri(uri_str: &str) -> Option<(String, String)> {
    let parsed = Url::parse(uri_str).ok()?;
    let scheme = parsed.scheme();
    let host = parsed.host_str().unwrap_or("");

    let valid = (scheme == "cn-blob" && (host == "localhost" || host.is_empty()))
        || ((scheme == "http" || scheme == "https") && host == "cn-blob.localhost");
    if !valid {
        return None;
    }

    let mut segments = parsed.path_segments()?.filter(|s| !s.is_empty());
    let ws_raw = segments.next()?;
    let id_raw = segments.next()?;
    let ws = percent_decode_str(ws_raw).decode_utf8().ok()?.into_owned();
    let id = percent_decode_str(id_raw).decode_utf8().ok()?.into_owned();
    if ws.is_empty() || id.is_empty() {
        return None;
    }
    Some((ws, id))
}

/// Parse RFC 7233 single byte range header (`bytes=start-end`, `bytes=start-`, `bytes=-suffix`).
/// Returns inclusive `(start, end_inclusive)`.
pub fn parse_http_range(range_header: &str, total_len: u64) -> Result<(u64, u64), ()> {
    let trimmed = range_header.trim();
    let spec = trimmed
        .strip_prefix("bytes=")
        .or_else(|| trimmed.strip_prefix("BYTES="))
        .ok_or(())?;
    // Multi-range not required; take first spec if comma-separated only if single range.
    if spec.contains(',') {
        return Err(());
    }
    let (start_s, end_s) = spec.split_once('-').ok_or(())?;
    if total_len == 0 {
        return Err(());
    }

    if start_s.is_empty() {
        // Suffix range: bytes=-N
        let suffix: u64 = end_s.trim().parse().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        let start = total_len.saturating_sub(suffix);
        Ok((start, total_len - 1))
    } else if end_s.is_empty() {
        // Open-ended range: bytes=start-
        let start: u64 = start_s.trim().parse().map_err(|_| ())?;
        if start >= total_len {
            return Err(());
        }
        Ok((start, total_len - 1))
    } else {
        let start: u64 = start_s.trim().parse().map_err(|_| ())?;
        let end: u64 = end_s.trim().parse().map_err(|_| ())?;
        if start >= total_len || start > end {
            return Err(());
        }
        Ok((start, end.min(total_len - 1)))
    }
}

/// Core `cn-blob://` streaming decryption handler.
///
/// Enforces `SecurityGuard::require_unlocked()` and workspace unlock, resolves `attachment_id` or
/// `blob_id` (including WebP thumbnails `th_*`), and decrypts ONLY the requested byte range in memory.
pub fn serve_blob_request(
    core: &AppCoreService,
    uri: &str,
    range_header: Option<&str>,
) -> BlobHttpResponse {
    // 1. Defense-in-depth SecurityGuard check -> 403 Forbidden whenever locked!
    if core.security().require_unlocked().is_err() {
        return BlobHttpResponse::empty(403);
    }

    let Some((workspace_id, raw_id)) = parse_blob_uri(uri) else {
        return BlobHttpResponse::empty(400);
    };

    // 2. Verify workspace is unlocked & fetch keys + VaultDb.
    let (db, keys, ws_dir) = match core.get_or_open_db(&workspace_id) {
        Ok(tuple) => tuple,
        Err(_) => return BlobHttpResponse::empty(403),
    };

    // 3. Resolve `raw_id` as either an `attachment.id`, `attachment.blob_id`, or `thumb_blob_id`.
    let (blob_id, mime_type) = resolve_blob_and_mime(&db, &ws_dir, &raw_id);
    if validate_blob_id(&blob_id).is_err() {
        return BlobHttpResponse::empty(400);
    }

    let blob_path = match blob_file_path(&ws_dir, &blob_id) {
        Ok(p) if p.exists() => p,
        _ => return BlobHttpResponse::empty(404),
    };

    let header = match read_blob_header_from_file(&blob_path) {
        Ok(h) => h,
        Err(_) => return BlobHttpResponse::empty(500),
    };
    if header.verify_context(&workspace_id, &blob_id).is_err() {
        return BlobHttpResponse::empty(403);
    }

    let total_size = header.plain_size;

    // 4. HTTP Range streaming (206 Partial Content) vs full in-memory stream (200 OK).
    if let Some(range_val) = range_header {
        let Ok((start, end_inclusive)) = parse_http_range(range_val, total_size) else {
            return BlobHttpResponse {
                status: 416,
                content_type: "text/plain; charset=utf-8".to_string(),
                content_range: Some(format!("bytes */{total_size}")),
                content_length: 0,
                body: Vec::new(),
            };
        };

        match decrypt_blob_http_range(
            &blob_path,
            &workspace_id,
            &blob_id,
            &keys.blob_master_key,
            start,
            end_inclusive,
        ) {
            Ok((bytes, plain_total)) => {
                let len = bytes.len() as u64;
                let actual_end = if len == 0 {
                    start
                } else {
                    start + len - 1
                };
                BlobHttpResponse {
                    status: 206,
                    content_type: mime_type,
                    content_range: Some(format!("bytes {start}-{actual_end}/{plain_total}")),
                    content_length: len,
                    body: bytes.to_vec(),
                }
            }
            Err(_) => BlobHttpResponse::empty(500),
        }
    } else {
        match decrypt_blob_range(
            &blob_path,
            &workspace_id,
            &blob_id,
            &keys.blob_master_key,
            0,
            total_size,
        ) {
            Ok(bytes) => BlobHttpResponse {
                status: 200,
                content_type: mime_type,
                content_range: None,
                content_length: bytes.len() as u64,
                body: bytes.to_vec(),
            },
            Err(_) => BlobHttpResponse::empty(500),
        }
    }
}

fn resolve_blob_and_mime(
    db: &cn_storage::VaultDb,
    _ws_dir: &PathBuf,
    raw_id: &str,
) -> (String, String) {
    // Try attachment primary key first.
    if let Ok(att) = db.get_attachment(raw_id) {
        return (att.blob_id, att.mime_type);
    }

    // Check if `raw_id` matches `thumb_blob_id` (encrypted WebP thumbnail).
    if raw_id.starts_with("th_") {
        return (raw_id.to_string(), "image/webp".to_string());
    }

    // Look up MIME type by `blob_id` in attachments table.
    let looked_up: Option<String> = db
        .with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT mime_type FROM attachments WHERE blob_id = ?1 LIMIT 1")
                .map_err(|e| cn_core::AppError::StorageError(e.to_string()))?;
            let mut rows = stmt
                .query([raw_id])
                .map_err(|e| cn_core::AppError::StorageError(e.to_string()))?;
            if let Some(row) = rows
                .next()
                .map_err(|e| cn_core::AppError::StorageError(e.to_string()))?
            {
                let m: String = row
                    .get(0)
                    .map_err(|e| cn_core::AppError::StorageError(e.to_string()))?;
                return Ok(Some(m));
            }
            Ok(None)
        })
        .ok()
        .flatten();

    (
        raw_id.to_string(),
        looked_up.unwrap_or_else(|| "application/octet-stream".to_string()),
    )
}

/// Fetch only known attachments. A URI embedded in note content must not be
/// able to trigger arbitrary requests to the user's sync provider.
pub async fn ensure_attachment_cached(
    core: &AppCoreService, workspace_id: &str, raw_id: &str,
) -> cn_core::AppResult<()> {
    let (db, keys, dir) = core.get_or_open_db(workspace_id)?;
    let (blob, _) = resolve_blob_and_mime(&db, &dir, raw_id);
    if blob_file_path(&dir, &blob)?.is_file() {
        return Ok(());
    }
    let known = db.with_conn(|conn| conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM attachments WHERE is_deleted=0 AND (blob_id=?1 OR thumb_blob_id=?1))",
        [&blob], |r| r.get::<_, bool>(0),
    ).map_err(|e| cn_core::AppError::StorageError(e.to_string())))?;
    if !known {
        return Err(cn_core::AppError::NotFound("未找到附件记录".into()));
    }
    let config = cn_sync::load_sync_config(&db, &keys)?
        .filter(|c| c.workspace_id == workspace_id && c.provider != cn_core::SyncProviderKind::None)
        .ok_or_else(|| cn_core::AppError::NotFound("附件尚未下载，请先配置同步".into()))?;
    let engine = cn_sync::SyncEngine::from_config(&config, dir, core.hlc_clock().device_id(), keys)?;
    engine.fetch_blob_on_demand(&blob).await?;
    Ok(())
}

pub async fn serve_cached_or_remote(
    core: &AppCoreService, request: Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    if let Some((ws, id)) = parse_blob_uri(&request.uri().to_string()) {
        if let Err(err) = ensure_attachment_cached(core, &ws, &id).await {
            let status = match err {
                cn_core::AppError::NotFound(_) => 404,
                cn_core::AppError::InvalidInput(_) => 400,
                cn_core::AppError::ClientLocked { .. } | cn_core::AppError::WorkspaceLocked { .. } => 403,
                _ => 502,
            };
            return BlobHttpResponse::empty(status).into_tauri_response();
        }
    }
    // Recheck both locks after the network await before decrypting for the WebView.
    handle_cn_blob_protocol(core, request)
}

/// Adapter for requests against a local encrypted blob.
pub fn handle_cn_blob_protocol(
    core: &AppCoreService,
    request: Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let uri = request.uri().to_string();
    let range_header = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    serve_blob_request(core, &uri, range_header).into_tauri_response()
}
