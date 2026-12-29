pub mod offline;
use std::collections::{BTreeMap, HashSet};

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

// Preserve the pre-edit state at most once per five minutes.
pub(crate) fn auto_snapshot_if_due(tx: &Transaction<'_>, page: &str, now: i64) -> AppResult<()> {
    let due: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM blocks WHERE page_id=?1 AND is_deleted=0)
         AND NOT EXISTS(SELECT 1 FROM page_snapshots WHERE page_id=?1 AND created_at>=?2)",
            params![page, now - 300_000],
            |r| r.get(0),
        )
        .map_err(map_sql_err)?;
    if due {
        create_page_snapshot_in_tx(tx, page, "auto")?;
    }
    Ok(())
}

fn read_snapshot(conn: &rusqlite::Connection, id: &str) -> AppResult<(String, Vec<BlockRecord>)> {
    let (page, compressed): (String, Vec<u8>) = conn
        .query_row(
            "SELECT page_id, blocks_zstd FROM page_snapshots WHERE id=?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(map_sql_err)?
        .ok_or_else(|| AppError::NotFound(format!("snapshot '{id}' not found")))?;
    let raw = zstd::decode_all(compressed.as_slice())
        .map_err(|e| AppError::StorageError(format!("zstd decompress failed: {e}")))?;
    let blocks: Vec<BlockRecord> = serde_json::from_slice(&raw)?;
    if blocks.iter().any(|b| b.page_id != page) {
        return Err(AppError::StorageError("快照页面不匹配".into()));
    }
    Ok((page, blocks))
}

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

    prune(tx, page_id, reason)?;

    Ok(PageSnapshotMeta {
        id,
        page_id: page_id.to_string(),
        snapshot_reason: reason.to_string(),
        block_count,
        created_at,
    })
}

fn prune(tx: &Transaction<'_>, page_id: &str, reason: &str) -> AppResult<()> {
    // Until a server administrator sets a limit, preserve the original policy:
    // only automatic snapshots rotate. Rowid breaks ties within a millisecond.
    let keep: Option<u16> = tx
        .query_row("SELECT keep FROM temp.snapshot_policy", [], |r| r.get(0))
        .optional()
        .map_err(map_sql_err)?;
    if keep.is_some() || reason == "auto" {
        tx.execute(
            "DELETE FROM page_snapshots WHERE rowid IN
             (SELECT rowid FROM page_snapshots WHERE page_id=?1
              AND (?2 OR snapshot_reason='auto')
              ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET ?3)",
            params![page_id, keep.is_some(), keep.unwrap_or(100)],
        )
        .map_err(map_sql_err)?;
    }

    Ok(())
}

impl VaultDb {
    /// Apply a server-wide cap to this connection. Delegated write connections
    /// only enforce it for the page they edit, avoiding a vault scan per append.
    pub fn set_snapshot_limit(&self, keep: u16, prune_existing: bool) -> AppResult<()> {
        if !(1..=1000).contains(&keep) {
            return Err(AppError::InvalidInput("历史版本数量需为 1 至 1000。".into()));
        }
        self.with_tx(|tx| {
            tx.execute("DELETE FROM temp.snapshot_policy", []).map_err(map_sql_err)?;
            tx.execute("INSERT INTO temp.snapshot_policy VALUES (?1)", [keep])
                .map_err(map_sql_err)?;
            if prune_existing {
                tx.execute(
                    "DELETE FROM page_snapshots WHERE rowid IN (
                        SELECT rid FROM (
                            SELECT rowid AS rid, row_number() OVER (
                                PARTITION BY page_id ORDER BY created_at DESC, rowid DESC
                            ) AS position FROM page_snapshots
                        ) WHERE position > ?1
                    )",
                    [keep],
                ).map_err(map_sql_err)?;
            }
            Ok(())
        })
    }

    /// A history copy has its own block and attachment ids. Retain references to
    /// the same encrypted blobs so purging the source cannot orphan the copy.
    pub fn copy_snapshot(
        &self,
        page_id: &str,
        id: &str,
        clock: &HlcClock,
    ) -> AppResult<cn_core::PageMeta> {
        self.with_tx(|tx| {
            let (source, mut blocks) = read_snapshot(tx, id)?;
            if source != page_id {
                return Err(AppError::NotFound("快照不属于此页面".into()));
            }
            let page = load_page_meta_in_conn(tx, page_id)?;
            let copy = Self::create_page_in_tx(tx, &cn_core::CreatePageInput {
                workspace_id: self.workspace_id().to_owned(), parent_id: page.parent_id,
                after_page_id: Some(source.clone()), node_type: cn_core::NodeType::Document,
                title: format!("{} · 历史副本", page.title), icon: page.icon,
                template_id: None, is_template: None,
            }, clock)?;
            let now = now_ms();
            for att in crate::attachments::load_page_attachments_in_conn(tx, self.workspace_id(), &source)? {
                let new = new_id();
                let mut used = false;
                for block in &mut blocks {
                    for field in [&mut block.props_json, &mut block.content_json] {
                        if field.contains(&att.id) || field.contains(&att.blob_id) {
                            *field = field.replace(&att.id, &new);
                            used = true;
                        }
                    }
                }
                if !used { continue; }
                let hlc = clock.tick();
                tx.execute(
                    "INSERT INTO attachments (id,page_id,block_id,blob_id,thumb_blob_id,original_name,
                       mime_type,size_bytes,sha256_plain,meta_json,is_deleted,created_at,hlc)
                     SELECT ?1,?2,NULL,blob_id,thumb_blob_id,original_name,mime_type,size_bytes,
                       sha256_plain,meta_json,0,?3,?4 FROM attachments WHERE id=?5",
                    params![new, copy.id, now, hlc, att.id],
                ).map_err(map_sql_err)?;
                upsert_fts_entry(tx, &new, &copy.id, cn_search::ENTITY_ATTACHMENT_NAME, &att.original_name)?;
                let mut payload = serde_json::to_value(att)?;
                payload["id"] = new.clone().into();
                payload["page_id"] = copy.id.clone().into();
                payload["block_id"] = serde_json::Value::Null;
                payload["created_at"] = now.into();
                payload["hlc"] = hlc.clone().into();
                payload["is_deleted"] = false.into();
                insert_sync_op(tx, &hlc, clock.device_id(), "attachment", &new, "upsert", None, &payload.to_string(), now)?;
            }
            crate::pages::clone_blocks(tx, blocks, &copy.id, clock, now)?;
            Ok(copy)
        })
    }

    pub fn get_snapshot_blocks(&self, page_id: &str, id: &str) -> AppResult<Vec<BlockRecord>> {
        self.with_conn(|conn| {
            let (page, blocks) = read_snapshot(conn, id)?;
            if page != page_id {
                return Err(AppError::NotFound("快照不属于此页面".into()));
            }
            Ok(blocks)
        })
    }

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
                    ORDER BY created_at DESC, rowid DESC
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
        self.restore_snapshot(snapshot_id, None, hlc_clock)
    }

    /// Require the exact live block set shown to the user. A remote insertion
    /// can have an older HLC than the page's maximum, so checking only the
    /// maximum could silently delete a newly synced paragraph.
    pub fn restore_checked_page_snapshot(
        &self,
        page_id: &str,
        snapshot_id: &str,
        expected_hlcs: &BTreeMap<String, String>,
        hlc_clock: &HlcClock,
    ) -> AppResult<PageBlocksResponse> {
        self.restore_snapshot(snapshot_id, Some((page_id, expected_hlcs)), hlc_clock)
    }

    fn restore_snapshot(
        &self,
        snapshot_id: &str,
        preview: Option<(&str, &BTreeMap<String, String>)>,
        hlc_clock: &HlcClock,
    ) -> AppResult<PageBlocksResponse> {
        let page_id = self.with_tx(|tx| {
            let (page_id, snapshot_blocks) = read_snapshot(tx, snapshot_id)?;
            let current_blocks = load_page_blocks_in_conn(tx, &page_id)?;
            if let Some((requested, versions)) = preview {
                if requested != page_id || load_page_meta_in_conn(tx, &page_id)?.is_deleted {
                    return Err(AppError::NotFound("快照不属于当前页面或页面已删除".into()));
                }
                if current_blocks.len() != versions.len()
                    || current_blocks.iter().any(|b| versions.get(&b.id) != Some(&b.hlc))
                {
                    return Err(AppError::BlockConflict);
                }
            }
            create_page_snapshot_in_tx(tx, &page_id, "before_restore")?;
            let revision: Option<String> = tx
                .query_row(
                    "SELECT max(hlc) FROM blocks WHERE page_id=?1",
                    [&page_id],
                    |r| r.get(0),
                )
                .map_err(map_sql_err)?;
            if let Some(hlc) = revision {
                hlc_clock.observe(&hlc);
            }
            let keep_ids: HashSet<String> = snapshot_blocks.iter().map(|b| b.id.clone()).collect();

            let now = now_ms();

            // Soft-delete current blocks that are not in the restored snapshot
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
                if existing.as_ref().is_some_and(|old| old.page_id != page_id) {
                    return Err(AppError::BlockConflict);
                }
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
