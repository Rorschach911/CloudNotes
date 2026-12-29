use std::io::Cursor;
use std::path::Path;

use image::ImageFormat;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use cn_core::{
    format_blob_uri, new_id, now_ms, AppError, AppResult, AttachmentMeta, HlcClock,
};
use cn_search::{delete_fts_entry, upsert_fts_entry, ENTITY_ATTACHMENT_NAME};

use crate::cipher::{read_encrypted_blob, write_encrypted_blob, BlobCipher};
use crate::db::{insert_sync_op, map_sql_err, VaultDb};
use crate::pages::load_page_meta_in_conn;

/// Default maximum dimension (width or height) in pixels for generated encrypted WebP thumbnails.
pub const DEFAULT_THUMB_MAX_DIM: u32 = 480;

/// Output of thumbnail generation: encoded WebP bytes plus original `(width, height)`.
#[derive(Debug, Clone)]
pub struct GeneratedThumbnail {
    pub webp_bytes: Vec<u8>,
    pub original_width: u32,
    pub original_height: u32,
    pub thumb_width: u32,
    pub thumb_height: u32,
}

/// Generate a WebP thumbnail (preserving aspect ratio, max side `max_dim` px) from image bytes.
/// Returns `Ok(None)` if `bytes` is not a decodable raster image format.
pub fn generate_webp_thumbnail(
    bytes: &[u8],
    max_dim: u32,
) -> AppResult<Option<GeneratedThumbnail>> {
    let Ok(img) = image::load_from_memory(bytes) else {
        return Ok(None);
    };
    let original_width = img.width();
    let original_height = img.height();
    let max_dim = max_dim.max(1);
    let thumb = if original_width > max_dim || original_height > max_dim {
        img.thumbnail(max_dim, max_dim)
    } else {
        img
    };
    let thumb_width = thumb.width();
    let thumb_height = thumb.height();

    let mut cursor = Cursor::new(Vec::new());
    thumb
        .write_to(&mut cursor, ImageFormat::WebP)
        .map_err(|e| AppError::StorageError(format!("webp thumbnail encode failed: {e}")))?;

    Ok(Some(GeneratedThumbnail {
        webp_bytes: cursor.into_inner(),
        original_width,
        original_height,
        thumb_width,
        thumb_height,
    }))
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub(crate) fn row_to_attachment_meta(
    workspace_id: &str,
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<AttachmentMeta> {
    let blob_id: String = row.get(3)?;
    let thumb_blob_id: Option<String> = row.get(4)?;
    let blob_uri = format_blob_uri(workspace_id, &blob_id);
    let thumb_uri = thumb_blob_id
        .as_ref()
        .map(|tb| format_blob_uri(workspace_id, tb));

    Ok(AttachmentMeta {
        id: row.get(0)?,
        page_id: row.get(1)?,
        block_id: row.get(2)?,
        blob_id,
        thumb_blob_id,
        original_name: row.get(5)?,
        mime_type: row.get(6)?,
        size_bytes: row.get::<_, i64>(7)? as u64,
        sha256_plain: row.get(8)?,
        meta_json: row.get(9)?,
        blob_uri,
        thumb_uri,
        created_at: row.get(10)?,
    })
}

pub(crate) fn load_page_attachments_in_conn(
    conn: &Connection,
    workspace_id: &str,
    page_id: &str,
) -> AppResult<Vec<AttachmentMeta>> {
    let mut stmt = conn
        .prepare(
            r#"
            SELECT
                id, page_id, block_id, blob_id, thumb_blob_id,
                original_name, mime_type, size_bytes, sha256_plain,
                meta_json, created_at
            FROM attachments
            WHERE page_id = ?1 AND is_deleted = 0
            ORDER BY created_at DESC
            "#,
        )
        .map_err(map_sql_err)?;
    let rows = stmt
        .query_map(params![page_id], |r| row_to_attachment_meta(workspace_id, r))
        .map_err(map_sql_err)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(map_sql_err)?);
    }
    Ok(out)
}

impl VaultDb {
    /// Resolve only active attachments on pages whose entire ancestry is
    /// visible. A deduplicated blob can have more than one referring page.
    pub fn visible_attachment_blob(&self, id: &str) -> AppResult<Option<(String, String)>> {
        crate::validate_blob_id(id)?;
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT page_id,
                        CASE WHEN thumb_blob_id = ?1 THEN thumb_blob_id ELSE blob_id END,
                        CASE WHEN thumb_blob_id = ?1 THEN 'image/webp' ELSE mime_type END
                   FROM attachments WHERE is_deleted = 0
                    AND (id = ?1 OR blob_id = ?1 OR thumb_blob_id = ?1)",
                )
                .map_err(map_sql_err)?;
            let mut rows = stmt.query([id]).map_err(map_sql_err)?;
            while let Some(row) = rows.next().map_err(map_sql_err)? {
                let page: String = row.get(0).map_err(map_sql_err)?;
                if crate::replica::page_visible(conn, &page)? {
                    return Ok(Some((
                        row.get(1).map_err(map_sql_err)?,
                        row.get(2).map_err(map_sql_err)?,
                    )));
                }
            }
            Ok(None)
        })
    }

    /// Ingest raw plaintext attachment bytes into the workspace encrypted blob pool,
    /// generating an encrypted WebP thumbnail (max 480px) for images, indexing `original_name`
    /// in `fts_index`, and logging a `sync_ops` entry.
    #[allow(clippy::too_many_arguments)]
    pub fn ingest_attachment(
        &self,
        workspace_dir: &Path,
        cipher: &dyn BlobCipher,
        page_id: &str,
        block_id: Option<&str>,
        original_name: &str,
        mime_type: Option<&str>,
        plaintext: &[u8],
        hlc_clock: &HlcClock,
    ) -> AppResult<AttachmentMeta> {
        let workspace_id = self.workspace_id().to_string();
        let sha256_plain = sha256_hex(plaintext);
        // Content-addressed blob_id (32 hex chars of plaintext SHA-256) enables zero-copy dedup
        let blob_id = sha256_plain[..32].to_string();

        let resolved_mime = mime_type
            .filter(|m| !m.trim().is_empty())
            .map(|m| m.to_string())
            .unwrap_or_else(|| {
                mime_guess::from_path(original_name)
                    .first_or_octet_stream()
                    .essence_str()
                    .to_string()
            });

        // Encrypt & write main blob atomically
        write_encrypted_blob(workspace_dir, &workspace_id, &blob_id, plaintext, cipher)?;

        // Generate & encrypt WebP thumbnail for images
        let mut thumb_blob_id: Option<String> = None;
        let mut meta_map = serde_json::Map::new();
        if resolved_mime.starts_with("image/") {
            if let Some(thumb) = generate_webp_thumbnail(plaintext, DEFAULT_THUMB_MAX_DIM)? {
                let thumb_hash = sha256_hex(&thumb.webp_bytes);
                let tid = format!("th_{}", &thumb_hash[..28]);
                write_encrypted_blob(
                    workspace_dir,
                    &workspace_id,
                    &tid,
                    &thumb.webp_bytes,
                    cipher,
                )?;
                meta_map.insert("width".into(), serde_json::json!(thumb.original_width));
                meta_map.insert("height".into(), serde_json::json!(thumb.original_height));
                meta_map.insert("thumb_width".into(), serde_json::json!(thumb.thumb_width));
                meta_map.insert("thumb_height".into(), serde_json::json!(thumb.thumb_height));
                thumb_blob_id = Some(tid);
            }
        }
        let meta_json = serde_json::Value::Object(meta_map).to_string();

        self.with_tx(|tx| {
            let _ = load_page_meta_in_conn(tx, page_id)?;
            let id = new_id();
            let now = now_ms();
            let hlc = hlc_clock.tick();
            let size_bytes = plaintext.len() as i64;

            tx.execute(
                r#"
                INSERT INTO attachments (
                    id, page_id, block_id, blob_id, thumb_blob_id,
                    original_name, mime_type, size_bytes, sha256_plain,
                    meta_json, is_deleted, created_at, hlc
                )
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12)
                "#,
                params![
                    id,
                    page_id,
                    block_id,
                    blob_id,
                    thumb_blob_id,
                    original_name,
                    resolved_mime,
                    size_bytes,
                    sha256_plain,
                    meta_json,
                    now,
                    hlc,
                ],
            )
            .map_err(map_sql_err)?;

            upsert_fts_entry(tx, &id, page_id, ENTITY_ATTACHMENT_NAME, original_name)?;

            let meta = AttachmentMeta {
                id: id.clone(),
                page_id: page_id.to_string(),
                block_id: block_id.map(|s| s.to_string()),
                blob_uri: format_blob_uri(&workspace_id, &blob_id),
                thumb_uri: thumb_blob_id
                    .as_ref()
                    .map(|tb| format_blob_uri(&workspace_id, tb)),
                blob_id: blob_id.clone(),
                thumb_blob_id: thumb_blob_id.clone(),
                original_name: original_name.to_string(),
                mime_type: resolved_mime.clone(),
                size_bytes: plaintext.len() as u64,
                sha256_plain: sha256_plain.clone(),
                meta_json: meta_json.clone(),
                created_at: now,
            };

            let payload = serde_json::json!({
                "id": meta.id,
                "page_id": meta.page_id,
                "block_id": meta.block_id,
                "blob_id": meta.blob_id,
                "thumb_blob_id": meta.thumb_blob_id,
                "original_name": meta.original_name,
                "mime_type": meta.mime_type,
                "size_bytes": meta.size_bytes,
                "sha256_plain": meta.sha256_plain,
                "meta_json": meta.meta_json,
                "is_deleted": false,
                "created_at": meta.created_at,
                "hlc": hlc,
            });
            insert_sync_op(
                tx,
                &hlc,
                hlc_clock.device_id(),
                "attachment",
                &id,
                "upsert",
                None,
                &payload.to_string(),
                now,
            )?;

            Ok(meta)
        })
    }

    /// Look up attachment metadata by ID.
    pub fn get_attachment(&self, attachment_id: &str) -> AppResult<AttachmentMeta> {
        let workspace_id = self.workspace_id().to_string();
        self.with_conn(|conn| {
            conn.query_row(
                r#"
                SELECT
                    id, page_id, block_id, blob_id, thumb_blob_id,
                    original_name, mime_type, size_bytes, sha256_plain,
                    meta_json, created_at
                FROM attachments
                WHERE id = ?1 AND is_deleted = 0
                "#,
                params![attachment_id],
                |r| row_to_attachment_meta(&workspace_id, r),
            )
            .optional()
            .map_err(map_sql_err)?
            .ok_or_else(|| AppError::NotFound(format!("attachment '{attachment_id}' not found")))
        })
    }

    /// List all active attachments belonging to a page or folder.
    pub fn list_page_attachments(&self, page_id: &str) -> AppResult<Vec<AttachmentMeta>> {
        let workspace_id = self.workspace_id().to_string();
        self.with_conn(|conn| load_page_attachments_in_conn(conn, &workspace_id, page_id))
    }

    /// Soft-delete an attachment, remove it from `fts_index`, and emit a `sync_ops` tombstone.
    pub fn delete_attachment(&self, attachment_id: &str, hlc_clock: &HlcClock) -> AppResult<()> {
        self.with_tx(|tx| {
            let existing: Option<(String, String)> = tx
                .query_row(
                    "SELECT page_id, hlc FROM attachments WHERE id = ?1 AND is_deleted = 0",
                    params![attachment_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(map_sql_err)?;

            let Some((page_id, base_hlc)) = existing else {
                return Err(AppError::NotFound(format!(
                    "attachment '{attachment_id}' not found"
                )));
            };

            let now = now_ms();
            let hlc = hlc_clock.tick();

            tx.execute(
                "UPDATE attachments SET is_deleted = 1, hlc = ?1 WHERE id = ?2",
                params![hlc, attachment_id],
            )
            .map_err(map_sql_err)?;

            delete_fts_entry(tx, attachment_id, ENTITY_ATTACHMENT_NAME)?;

            let tombstone = serde_json::json!({
                "id": attachment_id,
                "page_id": page_id,
                "is_deleted": true,
                "hlc": hlc,
            });
            insert_sync_op(
                tx,
                &hlc,
                hlc_clock.device_id(),
                "attachment",
                attachment_id,
                "delete",
                Some(&base_hlc),
                &tombstone.to_string(),
                now,
            )?;

            Ok(())
        })
    }

    /// Read and decrypt a blob from this workspace's encrypted blob pool via `BlobCipher`.
    pub fn read_blob(
        &self,
        workspace_dir: &Path,
        cipher: &dyn BlobCipher,
        blob_id: &str,
    ) -> AppResult<Vec<u8>> {
        read_encrypted_blob(workspace_dir, self.workspace_id(), blob_id, cipher)
    }
}
