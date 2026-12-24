use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::Value;

use cn_core::{
    new_id, now_ms, AppError, AppResult, ApplyBlockMutationsResult, BacklinkItem, BlockMutation,
    BlockPreview, BlockRecord, HlcClock, LinkType, PageBlocksResponse,
};
use cn_search::{delete_fts_entry, upsert_fts_entry, ENTITY_BLOCK};

use crate::db::{insert_sync_op, map_sql_err, VaultDb};
use crate::pages::load_page_meta_in_conn;

pub(crate) fn row_to_block_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<BlockRecord> {
    Ok(BlockRecord {
        id: row.get(0)?,
        page_id: row.get(1)?,
        parent_id: row.get(2)?,
        order_key: row.get(3)?,
        block_type: row.get(4)?,
        props_json: row.get(5)?,
        content_json: row.get(6)?,
        plain_text: row.get(7)?,
        is_deleted: row.get::<_, i64>(8)? != 0,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        hlc: row.get(11)?,
    })
}

pub(crate) fn load_page_blocks_in_conn(
    conn: &Connection,
    page_id: &str,
) -> AppResult<Vec<BlockRecord>> {
    let mut stmt = conn
        .prepare(
            r#"
            SELECT
                id, page_id, parent_id, order_key, block_type,
                props_json, content_json, plain_text, is_deleted,
                created_at, updated_at, hlc
            FROM blocks
            WHERE page_id = ?1 AND is_deleted = 0
            ORDER BY parent_id NULLS FIRST, order_key ASC
            "#,
        )
        .map_err(map_sql_err)?;
    let rows = stmt
        .query_map(params![page_id], row_to_block_record)
        .map_err(map_sql_err)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(map_sql_err)?);
    }
    Ok(out)
}

pub(crate) fn load_block_by_id(conn: &Connection, block_id: &str) -> AppResult<Option<BlockRecord>> {
    conn.query_row(
        r#"
        SELECT
            id, page_id, parent_id, order_key, block_type,
            props_json, content_json, plain_text, is_deleted,
            created_at, updated_at, hlc
        FROM blocks
        WHERE id = ?1
        "#,
        params![block_id],
        row_to_block_record,
    )
    .optional()
    .map_err(map_sql_err)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ExtractedLink {
    target_page_id: String,
    target_block_id: Option<String>,
    link_type: &'static str,
}

fn get_str_field<'a>(obj: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(v) = obj.get(*k).and_then(|v| v.as_str()) {
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

fn lookup_block_page_id(conn: &Connection, block_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT page_id FROM blocks WHERE id = ?1",
        params![block_id],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn walk_content_links(conn: &Connection, value: &Value, out: &mut HashSet<ExtractedLink>) {
    match value {
        Value::Array(items) => {
            for item in items {
                walk_content_links(conn, item, out);
            }
        }
        Value::Object(map) => {
            if let Some(node_type) = map.get("type").and_then(|v| v.as_str()) {
                let attrs = map.get("attrs").and_then(|v| v.as_object()).unwrap_or(map);
                match node_type {
                    "pageLink" | "page_link" => {
                        if let Some(target_page_id) =
                            get_str_field(attrs, &["pageId", "targetPageId", "page_id", "target_page_id"])
                        {
                            out.insert(ExtractedLink {
                                target_page_id: target_page_id.to_string(),
                                target_block_id: None,
                                link_type: LinkType::PageLink.as_str(),
                            });
                        }
                    }
                    "blockRef" | "block_ref" => {
                        if let Some(target_block_id) = get_str_field(
                            attrs,
                            &["blockId", "targetBlockId", "block_id", "target_block_id"],
                        ) {
                            let target_page_id = get_str_field(
                                attrs,
                                &["pageId", "targetPageId", "page_id", "target_page_id"],
                            )
                            .map(|s| s.to_string())
                            .or_else(|| lookup_block_page_id(conn, target_block_id));
                            if let Some(tpid) = target_page_id {
                                out.insert(ExtractedLink {
                                    target_page_id: tpid,
                                    target_block_id: Some(target_block_id.to_string()),
                                    link_type: LinkType::BlockRef.as_str(),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }

            // Recurse into nested marks, content arrays, table cells, etc.
            for v in map.values() {
                if v.is_object() || v.is_array() {
                    walk_content_links(conn, v, out);
                }
            }
        }
        _ => {}
    }
}

/// Extract `page_link`, `block_ref`, and `synced_block` relationships from a block's
/// `content_json` and `props_json`, replacing its rows in `block_links` atomically.
pub(crate) fn rebuild_block_links(
    tx: &Transaction<'_>,
    page_id: &str,
    block_id: &str,
    block_type: &str,
    props_json: &str,
    content_json: &str,
    now: i64,
) -> AppResult<()> {
    tx.execute(
        "DELETE FROM block_links WHERE source_block_id = ?1",
        params![block_id],
    )
    .map_err(map_sql_err)?;

    let mut links: HashSet<ExtractedLink> = HashSet::new();

    if let Ok(content_val) = serde_json::from_str::<Value>(content_json) {
        walk_content_links(tx, &content_val, &mut links);
    }

    if let Ok(props_val) = serde_json::from_str::<Value>(props_json) {
        if block_type == "synced_block" {
            if let Some(obj) = props_val.as_object() {
                if let Some(src_block_id) =
                    get_str_field(obj, &["sourceBlockId", "source_block_id"])
                {
                    let src_page_id =
                        get_str_field(obj, &["sourcePageId", "source_page_id"])
                            .map(|s| s.to_string())
                            .or_else(|| lookup_block_page_id(tx, src_block_id));
                    if let Some(spid) = src_page_id {
                        links.insert(ExtractedLink {
                            target_page_id: spid,
                            target_block_id: Some(src_block_id.to_string()),
                            link_type: LinkType::SyncedBlock.as_str(),
                        });
                    }
                }
            }
        }
        // Also walk props in case embedded inline links appear in callout/table headers
        walk_content_links(tx, &props_val, &mut links);
    }

    for link in links {
        tx.execute(
            r#"
            INSERT INTO block_links (
                id, source_page_id, source_block_id,
                target_page_id, target_block_id, link_type, created_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            "#,
            params![
                new_id(),
                page_id,
                block_id,
                link.target_page_id,
                link.target_block_id,
                link.link_type,
                now,
            ],
        )
        .map_err(map_sql_err)?;
    }

    Ok(())
}

/// Extract `sourceBlockId` / `source_block_id` if this block is a `synced_block` pointer.
pub(crate) fn extract_synced_source_block_id(block: &BlockRecord) -> Option<String> {
    if block.block_type != "synced_block" {
        return None;
    }
    let val: Value = serde_json::from_str(&block.props_json).ok()?;
    let obj = val.as_object()?;
    get_str_field(obj, &["sourceBlockId", "source_block_id"]).map(|s| s.to_string())
}

impl VaultDb {
    /// Load a page's metadata and all active blocks ordered by `(parent_id, order_key)`.
    pub fn get_page_blocks(&self, page_id: &str) -> AppResult<PageBlocksResponse> {
        self.with_conn(|conn| {
            let page = load_page_meta_in_conn(conn, page_id)?;
            let blocks = load_page_blocks_in_conn(conn, page_id)?;
            let mut latest_hlc = page.hlc.clone();
            for b in &blocks {
                if b.hlc > latest_hlc {
                    latest_hlc = b.hlc.clone();
                }
            }
            Ok(PageBlocksResponse {
                page,
                blocks,
                hlc: latest_hlc,
            })
        })
    }

    /// Core block write transaction (DESIGN-02 §2.2, DESIGN-04 §1.2).
    ///
    /// Executes all mutations in a SINGLE SQLite `IMMEDIATE` transaction, atomically:
    /// 1. Applies `UpsertBlock` / `MoveBlock` / `DeleteBlock` (recording `base_hlc` before update)
    /// 2. Updates encrypted `fts_index` via `cn_search::tokenize_for_fts`
    /// 3. Rebuilds `block_links` (`pageLink`, `blockRef`, `synced_block`)
    /// 4. Appends full entity payloads (or delete tombstones) to `sync_ops`
    pub fn apply_block_mutations(
        &self,
        page_id: &str,
        mutations: &[BlockMutation],
        hlc_clock: &HlcClock,
    ) -> AppResult<ApplyBlockMutationsResult> {
        self.with_tx(|tx| {
            let page = load_page_meta_in_conn(tx, page_id)?;
            let now = now_ms();
            let mut latest_hlc = page.hlc.clone();
            let mut applied_count: u32 = 0;
            let mut updated_block_ids: Vec<String> = Vec::with_capacity(mutations.len());

            for mutation in mutations {
                match mutation {
                    BlockMutation::UpsertBlock {
                        id,
                        parent_id,
                        order_key,
                        block_type,
                        props_json,
                        content_json,
                        plain_text,
                    } => {
                        let existing = load_block_by_id(tx, id)?;
                        let base_hlc = existing.as_ref().map(|b| b.hlc.clone());
                        let created_at = existing.as_ref().map(|b| b.created_at).unwrap_or(now);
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
                                id,
                                page_id,
                                parent_id,
                                order_key,
                                block_type,
                                props_json,
                                content_json,
                                plain_text,
                                created_at,
                                now,
                                hlc,
                            ],
                        )
                        .map_err(map_sql_err)?;

                        upsert_fts_entry(tx, id, page_id, ENTITY_BLOCK, plain_text)?;
                        rebuild_block_links(
                            tx,
                            page_id,
                            id,
                            block_type,
                            props_json,
                            content_json,
                            now,
                        )?;

                        let record = BlockRecord {
                            id: id.clone(),
                            page_id: page_id.to_string(),
                            parent_id: parent_id.clone(),
                            order_key: order_key.clone(),
                            block_type: block_type.clone(),
                            props_json: props_json.clone(),
                            content_json: content_json.clone(),
                            plain_text: plain_text.clone(),
                            is_deleted: false,
                            created_at,
                            updated_at: now,
                            hlc: hlc.clone(),
                        };
                        let payload_json = serde_json::to_string(&record)?;
                        insert_sync_op(
                            tx,
                            &hlc,
                            hlc_clock.device_id(),
                            "block",
                            id,
                            "upsert",
                            base_hlc.as_deref(),
                            &payload_json,
                            now,
                        )?;

                        latest_hlc = hlc;
                        applied_count += 1;
                        updated_block_ids.push(id.clone());
                    }

                    BlockMutation::MoveBlock {
                        id,
                        new_parent_id,
                        new_order_key,
                    } => {
                        let existing = load_block_by_id(tx, id)?.ok_or_else(|| {
                            AppError::NotFound(format!("block '{id}' not found for move"))
                        })?;
                        let hlc = hlc_clock.tick();

                        tx.execute(
                            "UPDATE blocks SET parent_id = ?1, order_key = ?2, updated_at = ?3, hlc = ?4 WHERE id = ?5",
                            params![new_parent_id, new_order_key, now, hlc, id],
                        )
                        .map_err(map_sql_err)?;

                        let mut moved = existing.clone();
                        moved.parent_id = new_parent_id.clone();
                        moved.order_key = new_order_key.clone();
                        moved.updated_at = now;
                        moved.hlc = hlc.clone();

                        let payload_json = serde_json::to_string(&moved)?;
                        insert_sync_op(
                            tx,
                            &hlc,
                            hlc_clock.device_id(),
                            "block",
                            id,
                            "upsert",
                            Some(&existing.hlc),
                            &payload_json,
                            now,
                        )?;

                        latest_hlc = hlc;
                        applied_count += 1;
                        updated_block_ids.push(id.clone());
                    }

                    BlockMutation::DeleteBlock { id } => {
                        let existing = load_block_by_id(tx, id)?;
                        if let Some(existing) = existing {
                            let hlc = hlc_clock.tick();
                            tx.execute(
                                "UPDATE blocks SET is_deleted = 1, updated_at = ?1, hlc = ?2 WHERE id = ?3",
                                params![now, hlc, id],
                            )
                            .map_err(map_sql_err)?;

                            delete_fts_entry(tx, id, ENTITY_BLOCK)?;
                            tx.execute(
                                "DELETE FROM block_links WHERE source_block_id = ?1",
                                params![id],
                            )
                            .map_err(map_sql_err)?;

                            let tombstone = serde_json::json!({
                                "id": id,
                                "page_id": existing.page_id,
                                "is_deleted": true,
                                "updated_at": now,
                                "hlc": hlc,
                            });
                            insert_sync_op(
                                tx,
                                &hlc,
                                hlc_clock.device_id(),
                                "block",
                                id,
                                "delete",
                                Some(&existing.hlc),
                                &tombstone.to_string(),
                                now,
                            )?;

                            latest_hlc = hlc;
                            applied_count += 1;
                            updated_block_ids.push(id.clone());
                        }
                    }
                }
            }

            if applied_count > 0 {
                tx.execute(
                    "UPDATE pages SET updated_at = ?1 WHERE id = ?2",
                    params![now, page_id],
                )
                .map_err(map_sql_err)?;
            }

            Ok(ApplyBlockMutationsResult {
                page_id: page_id.to_string(),
                latest_hlc,
                applied_count,
                updated_block_ids,
            })
        })
    }

    /// Resolve a `synced_block` pointer to its canonical source `BlockRecord` (with cycle guard).
    pub fn resolve_synced_block(&self, block_id: &str) -> AppResult<BlockRecord> {
        self.with_conn(|conn| resolve_synced_block_in_conn(conn, block_id))
    }

    /// Query all active backlinks pointing to a target page or specific target block.
    pub fn get_backlinks(
        &self,
        target_page_id: &str,
        target_block_id: Option<&str>,
    ) -> AppResult<Vec<BacklinkItem>> {
        self.with_conn(|conn| {
            let mut out = Vec::new();
            match target_block_id {
                Some(tbid) => {
                    let mut stmt = conn
                        .prepare(
                            r#"
                            SELECT
                                bl.source_page_id,
                                p.title,
                                p.icon,
                                bl.source_block_id,
                                bl.target_page_id,
                                bl.target_block_id,
                                bl.link_type,
                                b.plain_text,
                                b.updated_at
                            FROM block_links bl
                            INNER JOIN pages p ON p.id = bl.source_page_id AND p.is_deleted = 0
                            INNER JOIN blocks b ON b.id = bl.source_block_id AND b.is_deleted = 0
                            WHERE bl.target_block_id = ?1
                            ORDER BY b.updated_at DESC
                            "#,
                        )
                        .map_err(map_sql_err)?;
                    let rows = stmt
                        .query_map(params![tbid], row_to_backlink)
                        .map_err(map_sql_err)?;
                    for r in rows {
                        out.push(r.map_err(map_sql_err)?);
                    }
                }
                None => {
                    let mut stmt = conn
                        .prepare(
                            r#"
                            SELECT
                                bl.source_page_id,
                                p.title,
                                p.icon,
                                bl.source_block_id,
                                bl.target_page_id,
                                bl.target_block_id,
                                bl.link_type,
                                b.plain_text,
                                b.updated_at
                            FROM block_links bl
                            INNER JOIN pages p ON p.id = bl.source_page_id AND p.is_deleted = 0
                            INNER JOIN blocks b ON b.id = bl.source_block_id AND b.is_deleted = 0
                            WHERE bl.target_page_id = ?1
                            ORDER BY b.updated_at DESC
                            "#,
                        )
                        .map_err(map_sql_err)?;
                    let rows = stmt
                        .query_map(params![target_page_id], row_to_backlink)
                        .map_err(map_sql_err)?;
                    for r in rows {
                        out.push(r.map_err(map_sql_err)?);
                    }
                }
            }
            Ok(out)
        })
    }

    /// Fetch a hover preview for `((` block references (follows `synced_block` redirects automatically).
    pub fn get_block_preview(&self, target_block_id: &str) -> AppResult<BlockPreview> {
        self.with_conn(|conn| {
            let block = resolve_synced_block_in_conn(conn, target_block_id)?;
            if block.is_deleted {
                return Err(AppError::NotFound(format!(
                    "block '{target_block_id}' is deleted"
                )));
            }
            let page = load_page_meta_in_conn(conn, &block.page_id)?;
            if page.is_deleted {
                return Err(AppError::NotFound(format!(
                    "page '{}' is deleted",
                    block.page_id
                )));
            }
            Ok(BlockPreview {
                block_id: block.id,
                page_id: block.page_id,
                page_title: page.title,
                page_icon: page.icon,
                block_type: block.block_type,
                plain_text: block.plain_text,
                content_json: block.content_json,
                props_json: block.props_json,
            })
        })
    }
}

fn resolve_synced_block_in_conn(conn: &Connection, block_id: &str) -> AppResult<BlockRecord> {
    let mut current_id = block_id.to_string();
    let mut visited = HashSet::new();

    for _ in 0..8 {
        if !visited.insert(current_id.clone()) {
            break;
        }
        let block = load_block_by_id(conn, &current_id)?
            .ok_or_else(|| AppError::NotFound(format!("block '{current_id}' not found")))?;
        if let Some(src_id) = extract_synced_source_block_id(&block) {
            if src_id != current_id && load_block_by_id(conn, &src_id)?.is_some() {
                current_id = src_id;
                continue;
            }
        }
        return Ok(block);
    }

    load_block_by_id(conn, &current_id)?
        .ok_or_else(|| AppError::NotFound(format!("block '{block_id}' not found")))
}

fn row_to_backlink(row: &rusqlite::Row<'_>) -> rusqlite::Result<BacklinkItem> {
    let link_type_str: String = row.get(6)?;
    Ok(BacklinkItem {
        source_page_id: row.get(0)?,
        source_page_title: row.get(1)?,
        source_page_icon: row.get(2)?,
        source_block_id: row.get(3)?,
        target_page_id: row.get(4)?,
        target_block_id: row.get(5)?,
        link_type: LinkType::from_db(&link_type_str),
        snippet: row.get(7)?,
        updated_at: row.get(8)?,
    })
}
