use std::collections::HashSet;

use rusqlite::{params, OptionalExtension, Transaction};

use cn_core::{
    new_id, now_ms, AppError, AppResult, BlockRecord, HlcClock, PageBlocksResponse,
    PageSnapshotMeta,
};
use cn_search::{delete_fts_entry, upsert_fts_entry, ENTITY_BLOCK};

use crate::blocks::{load_block_by_id, load_page_blocks_in_conn, rebuild_block_links};
use crate::db::{insert_sync_op, map_sql_err, VaultDb};
use crate::pages::load_page_meta_in_conn;

const ZSTD_LEVEL: i32 = 3;

pub(crate) fn create_page_snapshot_in_tx(
    tx: &Transaction<'_>,
    page_id: &str,
    reason: &str,
) -> AppResult<PageSnapshotMeta> {
    let _ = load_page_meta_in_conn(tx, page_id)?;
    let blocks = load_page_blocks_in_conn(tx, page_id)?;
    let block_count = blocks.len() as u32;
    let raw_json = serde_json::to_vec(&blocks)?;
    let compressed = zstd::encode_all(raw_json.as_slice(), ZSTD_LEVEL)
        .map_err(|e| AppError::StorageError(format!("zstd compress failed: {e}")))?;

    let id = new_id();
    let created_at = now_ms();

    tx.execute(
        r#"
        INSERT INTO page_snapshots (id, page_id, snapshot_reason, blocks_zstd, block_count, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6)
        "#,
        params![id, page_id, reason, compressed, block_count as i64, created_at],
    )
    .map_err(map_sql_err)?;

    Ok(PageSnapshotMeta {
        id,
        page_id: page_id.to_string(),
        snapshot_reason: reason.to_string(),
        block_count,
        created_at,
    })
}

impl VaultDb {
    /// Capture a Zstd-compressed local history snapshot of a page's active block tree.
    /// `reason` is typically `'auto'`, `'manual'`, or `'conflict_backup'`.
    pub fn create_page_snapshot(&self, page_id: &str, reason: &str) -> AppResult<PageSnapshotMeta> {
        self.with_tx(|tx| create_page_snapshot_in_tx(tx, page_id, reason))
    }

    /// List local snapshots for a page, newest first.
    pub fn list_page_snapshots(&self, page_id: &str) -> AppResult<Vec<PageSnapshotMeta>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT id, page_id, snapshot_reason, block_count, created_at
                    FROM page_snapshots
                    WHERE page_id = ?1
                    ORDER BY created_at DESC
                    "#,
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![page_id], |row| {
                    Ok(PageSnapshotMeta {
                        id: row.get(0)?,
                        page_id: row.get(1)?,
                        snapshot_reason: row.get(2)?,
                        block_count: row.get::<_, i64>(3)? as u32,
                        created_at: row.get(4)?,
                    })
                })
                .map_err(map_sql_err)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(map_sql_err)?);
            }
            Ok(out)
        })
    }

    /// Decompress and restore a Zstd snapshot back onto its page in a single transaction,
    /// rebuilding `fts_index`, `block_links`, and `sync_ops` atomically.
    pub fn restore_page_snapshot(
        &self,
        snapshot_id: &str,
        hlc_clock: &HlcClock,
    ) -> AppResult<PageBlocksResponse> {
        let page_id = self.with_tx(|tx| {
            let (page_id, compressed): (String, Vec<u8>) = tx
                .query_row(
                    "SELECT page_id, blocks_zstd FROM page_snapshots WHERE id = ?1",
                    params![snapshot_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(map_sql_err)?
                .ok_or_else(|| AppError::NotFound(format!("snapshot '{snapshot_id}' not found")))?;

            let _ = load_page_meta_in_conn(tx, &page_id)?;
            let decompressed = zstd::decode_all(compressed.as_slice())
                .map_err(|e| AppError::StorageError(format!("zstd decompress failed: {e}")))?;
            let snapshot_blocks: Vec<BlockRecord> = serde_json::from_slice(&decompressed)?;
            let keep_ids: HashSet<String> = snapshot_blocks.iter().map(|b| b.id.clone()).collect();

            let now = now_ms();

            // Soft-delete current blocks that are not in the restored snapshot
            let current_blocks = load_page_blocks_in_conn(tx, &page_id)?;
            for cur in current_blocks {
                if !keep_ids.contains(&cur.id) {
                    let hlc = hlc_clock.tick();
                    tx.execute(
                        "UPDATE blocks SET is_deleted = 1, updated_at = ?1, hlc = ?2 WHERE id = ?3",
                        params![now, hlc, cur.id],
                    )
                    .map_err(map_sql_err)?;
                    delete_fts_entry(tx, &cur.id, ENTITY_BLOCK)?;
                    tx.execute(
                        "DELETE FROM block_links WHERE source_block_id = ?1",
                        params![cur.id],
                    )
                    .map_err(map_sql_err)?;

                    let tombstone = serde_json::json!({
                        "id": cur.id,
                        "page_id": page_id,
                        "is_deleted": true,
                        "updated_at": now,
                        "hlc": hlc,
                    });
                    insert_sync_op(
                        tx,
                        &hlc,
                        hlc_clock.device_id(),
                        "block",
                        &cur.id,
                        "delete",
                        Some(&cur.hlc),
                        &tombstone.to_string(),
                        now,
                    )?;
                }
            }

            // Upsert every block from the snapshot
            for mut b in snapshot_blocks {
                let existing = load_block_by_id(tx, &b.id)?;
                let base_hlc = existing.as_ref().map(|e| e.hlc.clone());
                let hlc = hlc_clock.tick();

                tx.execute(
                    r#"
                    INSERT INTO blocks (
                        id, page_id, parent_id, order_key, block_type,
                        props_json, content_json, plain_text, is_deleted,
                        created_at, updated_at, hlc
                    )
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10, ?11)
                    ON CONFLICT(id) DO UPDATE SET
                        page_id = excluded.page_id,
                        parent_id = excluded.parent_id,
                        order_key = excluded.order_key,
                        block_type = excluded.block_type,
                        props_json = excluded.props_json,
                        content_json = excluded.content_json,
                        plain_text = excluded.plain_text,
                        is_deleted = 0,
                        updated_at = excluded.updated_at,
                        hlc = excluded.hlc
                    "#,
                    params![
                        b.id,
                        page_id,
                        b.parent_id,
                        b.order_key,
                        b.block_type,
                        b.props_json,
                        b.content_json,
                        b.plain_text,
                        b.created_at,
                        now,
                        hlc,
                    ],
                )
                .map_err(map_sql_err)?;

                upsert_fts_entry(tx, &b.id, &page_id, ENTITY_BLOCK, &b.plain_text)?;
                rebuild_block_links(
                    tx,
                    &page_id,
                    &b.id,
                    &b.block_type,
                    &b.props_json,
                    &b.content_json,
                    now,
                )?;

                b.page_id = page_id.clone();
                b.is_deleted = false;
                b.updated_at = now;
                b.hlc = hlc.clone();

                let payload_json = serde_json::to_string(&b)?;
                insert_sync_op(
                    tx,
                    &hlc,
                    hlc_clock.device_id(),
                    "block",
                    &b.id,
                    "upsert",
                    base_hlc.as_deref(),
                    &payload_json,
                    now,
                )?;
            }

            tx.execute(
                "UPDATE pages SET updated_at = ?1 WHERE id = ?2",
                params![now, page_id],
            )
            .map_err(map_sql_err)?;

            Ok(page_id)
        })?;

        self.get_page_blocks(&page_id)
    }
}
