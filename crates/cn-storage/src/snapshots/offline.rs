//! Snapshot history is separate from the mutable operation stream. An anchor
//! that rotated out of retention forces an idempotent rescan, never a skip.
use super::*;
use serde::{Deserialize, Serialize};

const CURSOR: &str = "local.replica.history.v1";
const MAX_BATCH: usize = 64;
const TARGET_BYTES: usize = 2 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Version {
    meta: PageSnapshotMeta,
    blocks: Vec<BlockRecord>,
}

#[derive(Serialize, Deserialize)]
pub struct HistoryRequest {
    after: Option<String>,
    upload: Option<Version>,
}

#[derive(Serialize, Deserialize)]
pub struct HistoryReply {
    versions: Vec<Version>,
    pub more: bool,
}

fn meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<PageSnapshotMeta> {
    Ok(PageSnapshotMeta {
        id: row.get(0)?,
        page_id: row.get(1)?,
        snapshot_reason: row.get(2)?,
        block_count: row.get(3)?,
        created_at: row.get(4)?,
    })
}

fn store(tx: &Transaction<'_>, version: &Version, uploading: bool) -> AppResult<()> {
    let m = &version.meta;
    let invalid = || AppError::InvalidInput("历史版本与页面不匹配。".into());
    if m.id.is_empty()
        || m.id.len() > 128
        || m.snapshot_reason.len() > 1024
        || version.blocks.len() != m.block_count as usize
        || m.created_at < 0
        || m.created_at > now_ms() + 86_400_000
    {
        return Err(invalid());
    }
    if !crate::replica::page_visible(tx, &m.page_id)? {
        return Err(invalid());
    }
    let mut ids = HashSet::new();
    for block in &version.blocks {
        if block.page_id != m.page_id || block.is_deleted || !ids.insert(&block.id) {
            return Err(invalid());
        }
        // The restore routine reuses block IDs. A snapshot may never import a
        // reference to a block owned by another document.
        if uploading
            && !tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM blocks WHERE id=?1 AND page_id=?2)",
                    params![block.id, m.page_id],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(map_sql_err)?
        {
            return Err(invalid());
        }
    }
    let compressed = zstd::encode_all(serde_json::to_vec(&version.blocks)?.as_slice(), ZSTD_LEVEL)?;
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO page_snapshots(id,page_id,snapshot_reason,blocks_zstd,block_count,created_at)
        VALUES (?1,?2,?3,?4,?5,?6)",
        params![m.id,m.page_id,m.snapshot_reason,compressed,m.block_count,m.created_at]
    ).map_err(map_sql_err)?;
    if inserted == 0 && uploading {
        let (page, blocks) = read_snapshot(tx, &m.id)?;
        if page != m.page_id || serde_json::to_vec(&blocks)? != serde_json::to_vec(&version.blocks)?
        {
            return Err(invalid());
        }
    }
    if inserted != 0 {
        prune(tx, &m.page_id, &m.snapshot_reason)?;
    }
    Ok(())
}

impl VaultDb {
    pub fn init_replica_history(&self) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS offline_snapshots(
             id TEXT PRIMARY KEY REFERENCES page_snapshots(id) ON DELETE CASCADE)",
            )
            .map_err(map_sql_err)
        })
    }

    pub fn queue_replica_snapshot(&self, page: &str, reason: &str) -> AppResult<PageSnapshotMeta> {
        if reason.len() > 1024 {
            return Err(AppError::InvalidInput("版本说明过长。".into()));
        }
        self.with_tx(|tx| {
            let m = create_page_snapshot_in_tx(tx, page, reason)?;
            tx.execute("INSERT INTO offline_snapshots(id) VALUES(?1)", [&m.id])
                .map_err(map_sql_err)?;
            Ok(m)
        })
    }

    pub fn pending_snapshots(&self) -> AppResult<u64> {
        self.with_conn(|c| {
            c.query_row("SELECT COUNT(*) FROM offline_snapshots", [], |r| r.get(0))
                .map_err(map_sql_err)
        })
    }

    pub fn history_request(&self) -> AppResult<HistoryRequest> {
        let after = self.get_kv(CURSOR)?;
        self.with_conn(|conn| {
            let queued = conn.query_row(
                "SELECT s.id,s.page_id,s.snapshot_reason,s.block_count,s.created_at
                 FROM offline_snapshots q JOIN page_snapshots s ON q.id=s.id ORDER BY q.rowid LIMIT 1",
                 [],meta
            ).optional().map_err(map_sql_err)?;
            let upload = match queued {
                Some(meta) => Some(Version {blocks:read_snapshot(conn,&meta.id)?.1,meta}),
                None => None,
            };
            Ok(HistoryRequest{after,upload})
        })
    }

    pub fn history_exchange(&self, request: &HistoryRequest) -> AppResult<HistoryReply> {
        self.with_tx(|tx| {
            if let Some(version) = &request.upload {
                store(tx, version, true)?;
            }
            let mut stmt = tx
                .prepare(
                    "SELECT s.id,s.page_id,s.snapshot_reason,s.block_count,s.created_at
                 FROM page_snapshots s JOIN pages p ON p.id=s.page_id AND p.is_node_locked=0
                 WHERE s.rowid>coalesce((SELECT rowid FROM page_snapshots WHERE id=?1),0)
                 ORDER BY s.rowid",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![request.after], meta)
                .map_err(map_sql_err)?;
            let mut versions = vec![];
            let mut bytes = 0;
            for row in rows {
                if versions.len() == MAX_BATCH || bytes >= TARGET_BYTES {
                    return Ok(HistoryReply {
                        versions,
                        more: true,
                    });
                }
                let meta = row.map_err(map_sql_err)?;
                if !crate::replica::page_visible(tx, &meta.page_id)? {
                    continue;
                }
                let blocks = read_snapshot(tx, &meta.id)?.1;
                bytes += serde_json::to_vec(&blocks)?.len();
                versions.push(Version { meta, blocks });
            }
            Ok(HistoryReply {
                versions,
                more: false,
            })
        })
    }

    pub fn history_accept(&self, request: &HistoryRequest, reply: &HistoryReply) -> AppResult<()> {
        if reply.versions.is_empty() && request.upload.is_none() {
            return Ok(());
        }
        self.with_tx(|tx| {
            if let Some(upload) = &request.upload {
                tx.execute(
                    "DELETE FROM offline_snapshots WHERE id=?1",
                    [&upload.meta.id],
                )
                .map_err(map_sql_err)?;
            }
            for version in &reply.versions {
                store(tx, version, false)?;
            }
            if let Some(last) = reply.versions.last() {
                tx.execute(
                    "INSERT OR REPLACE INTO workspace_kv(key,value_json,updated_at,hlc)
                    VALUES (?1,?2,?3,'local')",
                    params![CURSOR, last.meta.id, now_ms()],
                )
                .map_err(map_sql_err)?;
            }
            Ok(())
        })
    }
}
