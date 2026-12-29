//! The server and the replica each encrypt their own content-addressed blobs.
//! Only the authenticated transport carries plaintext. Never spool it to disk.

use super::{readable, response, vault::check_path, Endpoint, Space, MISMATCH};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use cn_core::{AppError, AppResult, LockMode};
use cn_crypto::{encrypt_blob_reader, VaultKeys};
use cn_storage::{blob_file_path, CnCryptoBlobCipher, SyncOpRecord};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use tauri::http::{header, Request, Response};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

// Serialize the small window between writing an encrypted file and committing
// its attachment row with garbage collection. Never held across an await.
static INSERTION: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

const MAX_UPLOAD: usize = 16 * 1024 * 1024;
const MAX_CHUNK: usize = 1024 * 1024;
const FILES_PER_ROUND: usize = 8;
const MAX_RESPONSE: u64 = 64 * 1024 * 1024;

fn check(active: &AtomicBool) -> AppResult<()> {
    if active.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(AppError::ClientLocked {
            mode: LockMode::Quick,
        })
    }
}

fn path_for(dir: &Path, id: &str) -> AppResult<PathBuf> {
    let path = blob_file_path(dir, id)?;
    check_path(&dir.join("blobs"))?;
    check_path(path.parent().unwrap())?;
    check_path(&path)?;
    Ok(path)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    workspace_id: String,
    page_id: String,
    block_id: Option<String>,
    original_name: String,
    mime_type: Option<String>,
    bytes_base64: String,
}

pub(super) fn ingest(space: &Space, mut args: Value) -> AppResult<Value> {
    check(&space.active)?;
    let invalid = || AppError::InvalidInput("附件参数无效，单个附件上限为 16 MiB。".into());
    let request: Upload = serde_json::from_value(args["input"].take()).map_err(|_| invalid())?;
    let encoded = Zeroizing::new(request.bytes_base64);
    if request.workspace_id != space.db.workspace_id()
        || encoded.len() > MAX_UPLOAD.div_ceil(3) * 4
        || request
            .mime_type
            .as_deref()
            .is_some_and(|mime| mime.len() > 255 || mime.chars().any(char::is_control))
    {
        return Err(invalid());
    }
    let page = space.db.get_page_meta(&request.page_id)?;
    if page.is_deleted
        || !space
            .db
            .with_conn(|conn| cn_storage::replica::page_visible(conn, &page.id))?
    {
        return Err(AppError::InvalidInput(
            "无法在已锁定或删除的页面添加附件。".into(),
        ));
    }
    let bytes = Zeroizing::new(BASE64.decode(encoded.as_bytes()).map_err(|_| invalid())?);
    if bytes.len() > MAX_UPLOAD {
        return Err(invalid());
    }
    let _guard = INSERTION.lock();
    check(&space.active)?;
    let file = space.db.ingest_attachment(
        &space.dir,
        &CnCryptoBlobCipher::new(space.keys.clone()),
        &request.page_id,
        request.block_id.as_deref(),
        &cn_port::sanitize_filename(&request.original_name, "attachment.bin"),
        request.mime_type.as_deref(),
        &bytes,
        &space.clock,
    )?;
    Ok(serde_json::to_value(file)?)
}

// Restrict uploads to this exact operation batch. A concurrent attachment
// insertion will be picked up by the next batch, together with its metadata.
pub(super) async fn upload(
    endpoint: &Endpoint,
    session: &str,
    space: &Space,
    ops: &[SyncOpRecord],
) -> Result<(), String> {
    let mut seen = HashSet::new();
    let cipher = CnCryptoBlobCipher::new(space.keys.clone());
    for op in ops
        .iter()
        .filter(|op| op.entity_type == "attachment" && op.op_type != "delete")
    {
        let payload: Value = serde_json::from_str(&op.payload_json).map_err(|_| MISMATCH)?;
        for field in ["blob_id", "thumb_blob_id"] {
            let Some(id) = payload[field].as_str() else {
                continue;
            };
            if !seen.insert(id.to_owned()) {
                continue;
            }
            check(&space.active).map_err(readable)?;
            // Snapshot copies can reference files that are still being
            // cached, or larger legacy imports. The server independently
            // checks the digest and accessibility of any existing content.
            if !path_for(&space.dir, id).map_err(readable)?.is_file() {
                continue;
            }
            let header = cipher.read_file_header(&space.dir, id).map_err(readable)?;
            header
                .verify_context(space.db.workspace_id(), id)
                .map_err(readable)?;
            if header.plain_size > MAX_UPLOAD as u64 {
                continue;
            }
            let bytes = Zeroizing::new(
                space
                    .db
                    .read_blob(&space.dir, &cipher, id)
                    .map_err(readable)?,
            );
            let body = json!({"input":{"workspace_id":space.db.workspace_id(), "blob_id":id, "bytes_base64":BASE64.encode(&*bytes)}}).to_string();
            drop(bytes);
            check(&space.active).map_err(readable)?;
            response::<()>(
                endpoint
                    .request("rpc/offline_blob_upload", Some(body), Some(session))
                    .await?,
            )?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Chunk {
    size: u64,
    bytes_base64: String,
}

async fn read_chunk(
    endpoint: &Endpoint,
    session: &str,
    space: &Space,
    id: &str,
    offset: u64,
) -> Result<Option<Chunk>, String> {
    check(&space.active).map_err(readable)?;
    let body =
        json!({"input":{"workspace_id":space.db.workspace_id(),"blob_id":id,"offset":offset}})
            .to_string();
    let reply = endpoint
        .request("rpc/offline_blob_read", Some(body), Some(session))
        .await?;
    check(&space.active).map_err(readable)?;
    response(reply)
}

// Backpressure keeps at most two network chunks in memory while cn-crypto
// writes its 64 KiB authenticated records. Closing the channel early causes
// encrypt_blob_reader to reject truncated input, including on cancellation.
struct Chunks {
    incoming: mpsc::Receiver<Zeroizing<Vec<u8>>>,
    current: io::Cursor<Zeroizing<Vec<u8>>>,
}

impl Read for Chunks {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let n = self.current.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            let Some(chunk) = self.incoming.blocking_recv() else {
                return Ok(0);
            };
            self.current = io::Cursor::new(chunk);
        }
    }
}

fn store(
    mut reader: impl Read,
    path: &Path,
    workspace_id: &str,
    id: &str,
    expected: &Expected,
    keys: &VaultKeys,
    active: &AtomicBool,
) -> AppResult<()> {
    check(active)?;
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::Builder::new()
        .prefix("offline-")
        .suffix(".part")
        .tempfile_in(dir)?;
    let stats = encrypt_blob_reader(
        &mut reader,
        &mut temp,
        expected.size,
        workspace_id,
        id,
        &keys.blob_master_key,
    )?;
    let digest = &stats.sha256_plain_hex;
    if (id != &digest[..32] && id != format!("th_{}", &digest[..28]))
        || expected.digest.as_ref().is_some_and(|hash| hash != digest)
    {
        return Err(AppError::CryptoIntegrityFailed("附件内容校验失败。".into()));
    }
    temp.as_file().sync_all()?;
    check(active)?;
    // A local insertion may have committed the same blob during download.
    match temp.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.error.into()),
    }
}

async fn download(
    endpoint: &Endpoint,
    session: &str,
    space: &Space,
    id: &str,
    path: PathBuf,
    expected: Option<Expected>,
) -> Result<bool, String> {
    let Some(first) = read_chunk(endpoint, session, space, id, 0).await? else {
        return Ok(false); // A tombstone is waiting for the next pull.
    };
    let size = first.size;
    // Only thumbnails omit the length and full digest in the metadata.
    let expected = expected.unwrap_or(Expected { size, digest: None });
    if size != expected.size || (expected.digest.is_none() && size > MAX_UPLOAD as u64) {
        return Err(MISMATCH.into());
    }
    let workspace_id = space.db.workspace_id().to_owned();
    let keys = space.keys.clone();
    let blob = id.to_owned();
    let active = space.active.clone();
    let (send, incoming) = mpsc::channel(1);
    let writer = tokio::task::spawn_blocking(move || {
        let chunks = Chunks {
            incoming,
            current: io::Cursor::new(Zeroizing::new(Vec::new())),
        };
        store(
            chunks,
            &path,
            &workspace_id,
            &blob,
            &expected,
            &keys,
            &active,
        )
    });
    let mut offset = 0;
    let mut chunk = first;
    loop {
        let encoded = Zeroizing::new(chunk.bytes_base64);
        if chunk.size != size || encoded.len() > MAX_CHUNK.div_ceil(3) * 4 {
            return Err(MISMATCH.into());
        }
        let bytes = Zeroizing::new(BASE64.decode(encoded.as_bytes()).map_err(|_| MISMATCH)?);
        if bytes.len() as u64 != (size - offset).min(MAX_CHUNK as u64) {
            return Err(MISMATCH.into());
        }
        offset += bytes.len() as u64;
        check(&space.active).map_err(readable)?;
        if size == 0 || send.send(bytes).await.is_err() || offset == size {
            break;
        }
        let Some(next) = read_chunk(endpoint, session, space, id, offset).await? else {
            return Ok(false);
        };
        chunk = next;
    }
    drop(send);
    writer
        .await
        .map_err(|_| "附件缓存中断。")?
        .map_err(readable)?;
    Ok(true)
}

struct Expected {
    size: u64,
    digest: Option<String>,
}

// Rebuild the work list once per database open. SQLCipher's connection-local
// triggers subsequently enqueue only changed blobs, including physical purges.
// Restart after a crash discovers unfinished downloads and stale ciphertext.
fn queue(space: &Space) -> AppResult<Vec<String>> {
    let _guard = INSERTION.lock();
    space.db.with_tx(|tx| {
        let sql = |e: &dyn std::fmt::Display| AppError::StorageError(e.to_string());
        let ready: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='pending_blobs')",
            [], |r| r.get(0)).map_err(|e|sql(&e))?;
        if !ready {
            tx.execute_batch(
                "CREATE TEMP TABLE pending_blobs(id TEXT PRIMARY KEY);
                 INSERT INTO pending_blobs SELECT blob_id FROM attachments WHERE is_deleted=0
                   UNION SELECT thumb_blob_id FROM attachments WHERE is_deleted=0 AND thumb_blob_id IS NOT NULL;"
            ).map_err(|e|sql(&e))?;
            for (action, row) in [("INSERT","NEW"),("DELETE","OLD"),("UPDATE","NEW"),("UPDATE","OLD")] {
                tx.execute_batch(&format!(
                    "CREATE TEMP TRIGGER files_{action}_{row} AFTER {action} ON main.attachments
                     BEGIN
                       INSERT INTO pending_blobs VALUES({row}.blob_id) ON CONFLICT DO NOTHING;
                       INSERT INTO pending_blobs SELECT {row}.thumb_blob_id WHERE {row}.thumb_blob_id IS NOT NULL ON CONFLICT DO NOTHING;
                     END;"
                )).map_err(|e|sql(&e))?;
            }
            let dir = space.dir.join("blobs");
            check_path(&dir)?;
            for shard in fs::read_dir(dir)? {
                let shard = shard?;
                if !shard.file_type()?.is_dir() {continue;}
                for file in fs::read_dir(shard.path())? {
                    check(&space.active)?;
                    let file = file?;
                    if !file.file_type()?.is_file() {continue;}
                    let name = file.file_name();
                    let name = name.to_string_lossy();
                    if let Some(id) = name.strip_suffix(".cnblob") {
                        if blob_file_path(&space.dir,id)? == file.path() {
                            tx.execute("INSERT OR IGNORE INTO pending_blobs VALUES(?1)",[id]).map_err(|e|sql(&e))?;
                        }
                    } else if name.ends_with(".cnblob.tmp") || (name.starts_with("offline-") && name.ends_with(".part")) {
                        fs::remove_file(file.path())?;
                    }
                }
            }
        }
        let mut query = tx.prepare("SELECT id FROM pending_blobs ORDER BY rowid LIMIT 129").map_err(|e|sql(&e))?;
        let rows = query.query_map([], |r|r.get(0)).map_err(|e|sql(&e))?;
        rows.collect::<Result<Vec<_>,_>>().map_err(|e|sql(&e))
    })
}

fn done(space: &Space, id: &str) -> AppResult<()> {
    check(&space.active)?;
    space.db.with_conn(|conn| {
        conn.execute("DELETE FROM pending_blobs WHERE id=?1", [id])
            .map_err(|e| AppError::StorageError(e.to_string()))?;
        Ok(())
    })
}

fn missing(space: &Space, id: &str, path: &Path) -> AppResult<bool> {
    let _guard = INSERTION.lock();
    check(&space.active)?;
    let live = space
        .db
        .visible_attachment_blob(id)?
        .is_some_and(|(real, _)| real == id);
    if !live {
        // A locally added and then deleted file is still needed to acknowledge
        // its earlier upsert. Wait for the next successful metadata exchange.
        if space.db.count_unpushed_ops()? == 0 {
            if path.is_file() {
                fs::remove_file(path)?;
            }
            done(space, id)?;
        }
        return Ok(false);
    }
    if path.is_file() {
        let length = path.metadata()?.len();
        let valid = cn_crypto::read_blob_header_from_file(path).is_ok_and(|header| {
            header.verify_context(space.db.workspace_id(), id).is_ok()
                && header.expected_encrypted_size().ok() == Some(length)
        });
        if valid {
            done(space, id)?;
            return Ok(false);
        }
        if space.db.count_unpushed_ops()? != 0 {
            return Err(AppError::CryptoIntegrityFailed("待上传附件损坏。".into()));
        }
        fs::remove_file(path)?;
    }
    Ok(true)
}

pub(super) async fn sync(
    endpoint: &Endpoint,
    session: &str,
    space: &Space,
) -> Result<bool, String> {
    check(&space.active).map_err(readable)?;
    let mut count = 0;
    let ids = queue(space).map_err(readable)?;
    let mut more = ids.len() > 128;
    for id in ids.into_iter().take(128) {
        let path = path_for(&space.dir, &id).map_err(readable)?;
        if !missing(space, &id, &path).map_err(readable)? {
            continue;
        }
        if count == FILES_PER_ROUND {
            return Ok(true);
        }
        let expected = if id.starts_with("th_") {
            None
        } else {
            Some(space.db.with_conn(|conn| {
                conn.query_row("SELECT size_bytes,sha256_plain FROM attachments WHERE blob_id=?1 AND is_deleted=0 LIMIT 1",
                    [&id],|r| Ok(Expected{size:r.get(0)?,digest:Some(r.get(1)?)}))
                    .map_err(|_| AppError::InvalidInput("附件元数据已变化，请稍后重试。".into()))
            }).map_err(readable)?)
        };
        if download(endpoint, session, space, &id, path, expected).await? {
            // Re-check the reference in case the user deleted it mid-transfer.
            missing(space, &id, &path_for(&space.dir, &id).map_err(readable)?).map_err(readable)?;
        } else {
            more = true;
        }
        count += 1;
    }
    Ok(more)
}

// Missing or corrupt cache entries are fetched again on the next pull.
// Never discard an unacknowledged local edit during repair.
fn retry(space: &Space, id: &str, path: &Path) {
    let _guard = INSERTION.lock();
    if check(&space.active).is_err() || space.db.count_unpushed_ops().ok() != Some(0) {
        return;
    }
    let _ = space.db.with_conn(|conn| {
        if path.is_file() {
            fs::remove_file(path)?;
        }
        // Before the first pull, queue() will seed the complete work list.
        let _ = conn.execute("INSERT OR IGNORE INTO pending_blobs VALUES(?1)", [id]);
        Ok(())
    });
}

pub(super) fn serve(
    space: &Space,
    blob: &str,
    request: &Request<Vec<u8>>,
) -> Option<Response<Vec<u8>>> {
    check(&space.active).ok()?;
    let (id, mime) = space.db.visible_attachment_blob(blob).ok()??;
    let mime = match mime.as_str() {
        v @ ("image/jpeg" | "image/png" | "image/gif" | "image/webp" | "image/avif"
        | "audio/mpeg" | "audio/ogg" | "audio/mp4" | "audio/webm" | "audio/wav") => v,
        _ => "application/octet-stream",
    };
    let path = path_for(&space.dir, &id).ok()?;
    if !path.is_file() {
        retry(space, &id, &path);
        return None;
    }
    let cipher = CnCryptoBlobCipher::new(space.keys.clone());
    let ws = space.db.workspace_id();
    let head = cipher.read_file_header(&space.dir, &id).ok()?;
    head.verify_context(ws, &id).ok()?;
    let size = head.plain_size;
    let mut reply = Response::builder()
        .header(header::CACHE_CONTROL, "no-store")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, mime);
    let (start, end) = if let Some(raw) = request.headers().get(header::RANGE) {
        let Ok((start, last)) = crate::protocol::parse_http_range(raw.to_str().ok()?, size) else {
            return reply
                .status(416)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(vec![])
                .ok();
        };
        let end = (last + 1).min(start.saturating_add(MAX_RESPONSE));
        reply = reply.status(206).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", end - 1),
        );
        (start, end)
    } else if size > MAX_RESPONSE {
        return reply.status(413).body(vec![]).ok();
    } else {
        (0, size)
    };
    let bytes = cipher
        .decrypt_file_range(&space.dir, ws, &id, start, end)
        .map_err(|error| {
            if matches!(error, AppError::CryptoIntegrityFailed(_)) {
                retry(space, &id, &path);
            }
        })
        .ok()?;
    check(&space.active).ok()?;
    reply
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(bytes)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cn_core::HlcClock;
    use cn_storage::VaultDb;
    use std::sync::Arc;

    fn replica(root: &Path) -> (Space, String) {
        cn_storage::ensure_workspace_layout(root).unwrap();
        let keys = Arc::new(VaultKeys::from_dek(&[71; 32]).unwrap());
        let db = Arc::new(VaultDb::open(root.join("vault.db"), "space", &keys.db_key).unwrap());
        let clock = Arc::new(HlcClock::new("device"));
        let page = db
            .create_page(
                &serde_json::from_value(
                    json!({"workspace_id":"space","title":"media","node_type":"document"}),
                )
                .unwrap(),
                &clock,
            )
            .unwrap();
        (
            Space {
                db,
                keys,
                dir: root.into(),
                clock,
                active: Arc::new(AtomicBool::new(true)),
            },
            page.id,
        )
    }

    #[test]
    fn encrypted_offline_ingest_range_lock_and_purge() {
        let temp = tempfile::tempdir().unwrap();
        let (space, page) = replica(temp.path());
        let stale = space.dir.join("blobs/aa/offline-crashed.part");
        fs::create_dir_all(stale.parent().unwrap()).unwrap();
        fs::write(&stale, []).unwrap();
        assert!(queue(&space).unwrap().is_empty());
        assert!(!stale.exists());
        let bytes = b"offline-attachment-test-marker";
        let request = json!({"input":{"workspace_id":"space","page_id":page,"original_name":"../a.html",
                              "mime_type":"text/html","bytes_base64":BASE64.encode(bytes)}});
        let metadata = ingest(&space, request.clone()).unwrap();
        let id = metadata["blob_id"].as_str().unwrap();
        let path = path_for(&space.dir, id).unwrap();
        let ciphertext = fs::read(&path).unwrap();
        assert!(!ciphertext.windows(bytes.len()).any(|w| w == bytes));
        assert_eq!(queue(&space).unwrap(), vec![id]);
        assert!(!missing(&space, id, &path).unwrap());
        assert!(queue(&space).unwrap().is_empty());
        let get = |range| {
            Request::builder()
                .header(header::RANGE, range)
                .body(vec![])
                .unwrap()
        };
        let response = serve(&space, id, &get("bytes=3-7")).unwrap();
        assert_eq!(response.status(), 206);
        assert_eq!(response.body(), &bytes[3..8]);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/octet-stream"
        );
        assert_eq!(serve(&space, id, &get("bytes=200-")).unwrap().status(), 416);
        assert!(serve(&space, "../unsafe", &get("bytes=0-")).is_none());
        space.active.store(false, Ordering::Release);
        assert!(serve(&space, id, &get("bytes=0-")).is_none());
        assert!(ingest(&space, request.clone()).is_err());
        space.active.store(true, Ordering::Release);
        ingest(&space, request).unwrap();
        assert_eq!(ciphertext, fs::read(&path).unwrap());
        space
            .db
            .delete_attachment(metadata["id"].as_str().unwrap(), &space.clock)
            .unwrap();
        assert!(!missing(&space, id, &path).unwrap());
        assert!(path.is_file()); // A second attachment shares the same blob.
        space
            .db
            .with_conn(|conn| {
                conn.execute("DELETE FROM attachments", []).unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(queue(&space).unwrap(), vec![id]);
        assert!(!missing(&space, id, &path).unwrap());
        assert!(path.is_file()); // Preserve unacknowledged uploads.
        let ops = space.db.get_unpushed_ops(None).unwrap();
        let ids = ops.into_iter().map(|op| op.op_id).collect::<Vec<_>>();
        space.db.mark_ops_pushed(&ids).unwrap();
        assert!(!missing(&space, id, &path).unwrap());
        assert!(!path.exists());
        assert!(queue(&space).unwrap().is_empty());
    }

    #[test]
    fn streaming_download_commits_only_the_expected_content() {
        let temp = tempfile::tempdir().unwrap();
        let (space, page) = replica(temp.path());
        let bytes = vec![57u8; MAX_CHUNK + 153];
        let file = ingest(
            &space,
            json!({"input":{"workspace_id":"space","page_id":page,
            "original_name":"sample.wav","bytes_base64":BASE64.encode(&bytes)}}),
        )
        .unwrap();
        let id = file["blob_id"].as_str().unwrap();
        let output = path_for(&space.dir, id).unwrap();
        fs::remove_file(&output).unwrap();
        let expected = Expected {
            size: bytes.len() as u64,
            digest: Some(file["sha256_plain"].as_str().unwrap().into()),
        };
        let write = |payload: &[u8]| {
            let (send, incoming) = mpsc::channel(2);
            for chunk in payload.chunks(MAX_CHUNK) {
                send.try_send(Zeroizing::new(chunk.to_vec())).unwrap();
            }
            drop(send);
            let reader = Chunks {
                incoming,
                current: io::Cursor::new(Zeroizing::new(Vec::new())),
            };
            store(
                reader,
                &output,
                "space",
                id,
                &expected,
                &space.keys,
                &space.active,
            )
        };
        assert!(write(&bytes[..MAX_CHUNK]).is_err());
        assert!(write(&vec![58; bytes.len()]).is_err());
        assert_eq!(fs::read_dir(output.parent().unwrap()).unwrap().count(), 0);
        write(&bytes).unwrap();
        assert_eq!(
            serve(&space, id, &Request::new(vec![])).unwrap().body(),
            &bytes
        );
        let mut encrypted = fs::read(&output).unwrap();
        *encrypted.last_mut().unwrap() ^= 128;
        fs::write(&output, encrypted).unwrap();
        assert!(serve(&space, id, &Request::new(vec![])).is_none());
    }
}
