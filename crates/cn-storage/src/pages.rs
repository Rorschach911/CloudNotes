use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use cn_core::{
    new_id, now_ms, AppError, AppResult, BlockRecord, CreatePageInput, FolderItemsResponse,
    HlcClock, MovePageInput, NodeType, PageMeta, PageNode, PageProps, UpdatePageMetaInput,
};
use cn_search::{delete_fts_entry, delete_fts_for_page, upsert_fts_entry, ENTITY_BLOCK, ENTITY_PAGE_TITLE};

use crate::attachments::load_page_attachments_in_conn;
use crate::blocks::{load_page_blocks_in_conn, rebuild_block_links};
use crate::db::{insert_sync_op, map_sql_err, VaultDb};
use crate::fractional::key_between;

pub(crate) fn load_page_meta_in_conn(conn: &Connection, page_id: &str) -> AppResult<PageMeta> {
    conn.query_row(
        r#"
        SELECT
            id, parent_id, order_key, node_type, title, icon, cover_json,
            page_props_json, is_favorite, is_template, is_node_locked,
            node_lock_meta_json, is_deleted, deleted_at, created_at, updated_at, hlc
        FROM pages
        WHERE id = ?1
        "#,
        params![page_id],
        row_to_page_meta,
    )
    .optional()
    .map_err(map_sql_err)?
    .ok_or_else(|| AppError::NotFound(format!("page '{page_id}' not found")))
}

fn row_to_page_meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<PageMeta> {
    let node_type_str: String = row.get(3)?;
    let props_raw: String = row.get(7)?;
    let page_props: PageProps = serde_json::from_str(&props_raw).unwrap_or_default();

    Ok(PageMeta {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        order_key: row.get(2)?,
        node_type: NodeType::from_db(&node_type_str),
        title: row.get(4)?,
        icon: row.get(5)?,
        cover_json: row.get(6)?,
        page_props,
        is_favorite: row.get::<_, i64>(8)? != 0,
        is_template: row.get::<_, i64>(9)? != 0,
        is_node_locked: row.get::<_, i64>(10)? != 0,
        node_lock_meta_json: row.get(11)?,
        is_deleted: row.get::<_, i64>(12)? != 0,
        deleted_at: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
        hlc: row.get(16)?,
    })
}

fn row_to_page_node(row: &rusqlite::Row<'_>) -> rusqlite::Result<PageNode> {
    let node_type_str: String = row.get(3)?;
    Ok(PageNode {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        order_key: row.get(2)?,
        node_type: NodeType::from_db(&node_type_str),
        title: row.get(4)?,
        icon: row.get(5)?,
        is_favorite: row.get::<_, i64>(6)? != 0,
        is_template: row.get::<_, i64>(7)? != 0,
        is_node_locked: row.get::<_, i64>(8)? != 0,
        is_deleted: row.get::<_, i64>(9)? != 0,
        deleted_at: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

pub(crate) fn query_last_sibling_order_key(
    conn: &Connection,
    parent_id: Option<&str>,
) -> AppResult<Option<String>> {
    match parent_id {
        Some(pid) => conn
            .query_row(
                "SELECT order_key FROM pages WHERE parent_id = ?1 AND is_deleted = 0 ORDER BY order_key DESC LIMIT 1",
                params![pid],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sql_err),
        None => conn
            .query_row(
                "SELECT order_key FROM pages WHERE parent_id IS NULL AND is_deleted = 0 ORDER BY order_key DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sql_err),
    }
}

fn query_next_sibling_order_key(
    conn: &Connection,
    parent_id: Option<&str>,
    after_order_key: &str,
) -> AppResult<Option<String>> {
    match parent_id {
        Some(pid) => conn
            .query_row(
                "SELECT order_key FROM pages WHERE parent_id = ?1 AND is_deleted = 0 AND order_key > ?2 ORDER BY order_key ASC LIMIT 1",
                params![pid, after_order_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sql_err),
        None => conn
            .query_row(
                "SELECT order_key FROM pages WHERE parent_id IS NULL AND is_deleted = 0 AND order_key > ?1 ORDER BY order_key ASC LIMIT 1",
                params![after_order_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sql_err),
    }
}

/// Collect `root_id` and all descendant page IDs via recursive CTE.
fn collect_subtree_ids(
    conn: &Connection,
    root_id: &str,
    deleted_filter: Option<bool>,
) -> AppResult<Vec<String>> {
    let sql = match deleted_filter {
        Some(false) => {
            r#"
            WITH RECURSIVE tree(id) AS (
                SELECT id FROM pages WHERE id = ?1
                UNION ALL
                SELECT p.id FROM pages p INNER JOIN tree t ON p.parent_id = t.id WHERE p.is_deleted = 0
            )
            SELECT id FROM tree
            "#
        }
        Some(true) => {
            r#"
            WITH RECURSIVE tree(id) AS (
                SELECT id FROM pages WHERE id = ?1
                UNION ALL
                SELECT p.id FROM pages p INNER JOIN tree t ON p.parent_id = t.id WHERE p.is_deleted = 1
            )
            SELECT id FROM tree
            "#
        }
        None => {
            r#"
            WITH RECURSIVE tree(id) AS (
                SELECT id FROM pages WHERE id = ?1
                UNION ALL
                SELECT p.id FROM pages p INNER JOIN tree t ON p.parent_id = t.id
            )
            SELECT id FROM tree
            "#
        }
    };

    let mut stmt = conn.prepare(sql).map_err(map_sql_err)?;
    let rows = stmt
        .query_map(params![root_id], |r| r.get::<_, String>(0))
        .map_err(map_sql_err)?;
    let mut ids = Vec::new();
    for r in rows {
        ids.push(r.map_err(map_sql_err)?);
    }
    Ok(ids)
}

impl VaultDb {
    /// Return all active (non-deleted) page/folder nodes ordered by `(parent_id, order_key)`.
    pub fn get_page_tree(&self) -> AppResult<Vec<PageNode>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT
                        id, parent_id, order_key, node_type, title, icon,
                        is_favorite, is_template, is_node_locked, is_deleted, deleted_at, created_at, updated_at
                    FROM pages
                    WHERE is_deleted = 0
                    ORDER BY parent_id NULLS FIRST, order_key ASC
                    "#,
                )
                .map_err(map_sql_err)?;
            let rows = stmt.query_map([], row_to_page_node).map_err(map_sql_err)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(map_sql_err)?);
            }
            Ok(out)
        })
    }

    /// Load complete metadata for a single page.
    pub fn get_page_meta(&self, page_id: &str) -> AppResult<PageMeta> {
        self.with_conn(|conn| load_page_meta_in_conn(conn, page_id))
    }

    /// Create a new document or folder page, optionally cloning blocks from a template page.
    pub fn create_page(&self, input: &CreatePageInput, hlc_clock: &HlcClock) -> AppResult<PageMeta> {
        self.with_tx(|tx| Self::create_page_in_tx(tx, input, hlc_clock))
    }

    pub(crate) fn create_page_in_tx(
        tx: &Transaction<'_>,
        input: &CreatePageInput,
        hlc_clock: &HlcClock,
    ) -> AppResult<PageMeta> {
        if let Some(ref pid) = input.parent_id {
            let parent = load_page_meta_in_conn(tx, pid)?;
            if parent.is_deleted {
                return Err(AppError::InvalidInput(format!(
                    "cannot create page under deleted parent '{pid}'"
                )));
            }
        }

        let order_key = if let Some(ref after_id) = input.after_page_id {
            let prev_key: Option<String> = tx
                .query_row(
                    "SELECT order_key FROM pages WHERE id = ?1 AND is_deleted = 0",
                    params![after_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sql_err)?;
            match prev_key {
                Some(pk) => {
                    let next_key =
                        query_next_sibling_order_key(tx, input.parent_id.as_deref(), &pk)?;
                    key_between(Some(&pk), next_key.as_deref(), hlc_clock.device_id())
                }
                None => {
                    let last = query_last_sibling_order_key(tx, input.parent_id.as_deref())?;
                    key_between(last.as_deref(), None, hlc_clock.device_id())
                }
            }
        } else {
            let last = query_last_sibling_order_key(tx, input.parent_id.as_deref())?;
            key_between(last.as_deref(), None, hlc_clock.device_id())
        };

        let id = new_id();
        let now = now_ms();
        let hlc = hlc_clock.tick();
        let page_props = PageProps::default();
        let page_props_json = serde_json::to_string(&page_props)?;
        let is_template = input.is_template.unwrap_or(false);

        tx.execute(
            r#"
            INSERT INTO pages (
                id, parent_id, order_key, node_type, title, icon, cover_json,
                page_props_json, is_favorite, is_template, is_node_locked,
                node_lock_meta_json, is_deleted, deleted_at, created_at, updated_at, hlc
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, 0, ?8, 0, NULL, 0, NULL, ?9, ?9, ?10)
            "#,
            params![
                id,
                input.parent_id,
                order_key,
                input.node_type.as_str(),
                input.title,
                input.icon,
                page_props_json,
                i64::from(is_template),
                now,
                hlc,
            ],
        )
        .map_err(map_sql_err)?;

        upsert_fts_entry(tx, &id, &id, ENTITY_PAGE_TITLE, &input.title)?;

        let meta = load_page_meta_in_conn(tx, &id)?;
        let payload_json = serde_json::to_string(&meta)?;
        insert_sync_op(
            tx,
            &hlc,
            hlc_clock.device_id(),
            "page",
            &id,
            "upsert",
            None,
            &payload_json,
            now,
        )?;

        // Clone template blocks if template_id is provided
        if let Some(ref template_id) = input.template_id {
            clone_template_blocks(tx, template_id, &id, hlc_clock, now)?;
        }

        Ok(meta)
    }

    /// Move/reparent a page using Base62 fractional indexing.
    pub fn move_page(&self, input: &MovePageInput, hlc_clock: &HlcClock) -> AppResult<PageMeta> {
        self.with_tx(|tx| {
            let existing = load_page_meta_in_conn(tx, &input.page_id)?;
            if existing.is_deleted {
                return Err(AppError::InvalidInput("cannot move a deleted page".into()));
            }

            if let Some(ref new_pid) = input.new_parent_id {
                if new_pid == &input.page_id {
                    return Err(AppError::InvalidInput(
                        "cannot move page under itself".into(),
                    ));
                }
                let parent = load_page_meta_in_conn(tx, new_pid)?;
                if parent.is_deleted {
                    return Err(AppError::InvalidInput(
                        "cannot move page under a deleted parent".into(),
                    ));
                }
                let descendants = collect_subtree_ids(tx, &input.page_id, None)?;
                if descendants.iter().any(|d| d == new_pid) {
                    return Err(AppError::InvalidInput(
                        "cannot move page under its own descendant".into(),
                    ));
                }
            }

            let new_order_key = key_between(
                input.prev_order_key.as_deref(),
                input.next_order_key.as_deref(),
                hlc_clock.device_id(),
            );
            let now = now_ms();
            let hlc = hlc_clock.tick();

            tx.execute(
                "UPDATE pages SET parent_id = ?1, order_key = ?2, updated_at = ?3, hlc = ?4 WHERE id = ?5",
                params![input.new_parent_id, new_order_key, now, hlc, input.page_id],
            )
            .map_err(map_sql_err)?;

            let updated = load_page_meta_in_conn(tx, &input.page_id)?;
            let payload_json = serde_json::to_string(&updated)?;
            insert_sync_op(
                tx,
                &hlc,
                hlc_clock.device_id(),
                "page",
                &input.page_id,
                "upsert",
                Some(&existing.hlc),
                &payload_json,
                now,
            )?;

            Ok(updated)
        })
    }

    /// Update page metadata (title, icon, cover, props, favorite, template, node lock),
    /// keeping `fts_index` and `sync_ops` in sync atomically.
    pub fn update_page_meta(
        &self,
        input: &UpdatePageMetaInput,
        hlc_clock: &HlcClock,
    ) -> AppResult<PageMeta> {
        self.with_tx(|tx| {
            let existing = load_page_meta_in_conn(tx, &input.page_id)?;
            let title = input.title.clone().unwrap_or_else(|| existing.title.clone());
            let icon = match &input.icon {
                Some(v) => v.clone(),
                None => existing.icon.clone(),
            };
            let cover_json = match &input.cover_json {
                Some(v) => v.clone(),
                None => existing.cover_json.clone(),
            };
            let page_props = input
                .page_props
                .clone()
                .unwrap_or_else(|| existing.page_props.clone());
            let page_props_json = serde_json::to_string(&page_props)?;
            let is_favorite = input.is_favorite.unwrap_or(existing.is_favorite);
            let is_template = input.is_template.unwrap_or(existing.is_template);
            let is_node_locked = input.is_node_locked.unwrap_or(existing.is_node_locked);
            let node_lock_meta_json = match &input.node_lock_meta_json {
                Some(v) => v.clone(),
                None => existing.node_lock_meta_json.clone(),
            };

            let now = now_ms();
            let hlc = hlc_clock.tick();

            tx.execute(
                r#"
                UPDATE pages
                SET title = ?1,
                    icon = ?2,
                    cover_json = ?3,
                    page_props_json = ?4,
                    is_favorite = ?5,
                    is_template = ?6,
                    is_node_locked = ?7,
                    node_lock_meta_json = ?8,
                    updated_at = ?9,
                    hlc = ?10
                WHERE id = ?11
                "#,
                params![
                    title,
                    icon,
                    cover_json,
                    page_props_json,
                    i64::from(is_favorite),
                    i64::from(is_template),
                    i64::from(is_node_locked),
                    node_lock_meta_json,
                    now,
                    hlc,
                    input.page_id,
                ],
            )
            .map_err(map_sql_err)?;

            if input.title.is_some() {
                upsert_fts_entry(tx, &input.page_id, &input.page_id, ENTITY_PAGE_TITLE, &title)?;
            }

            let updated = load_page_meta_in_conn(tx, &input.page_id)?;
            let payload_json = serde_json::to_string(&updated)?;
            insert_sync_op(
                tx,
                &hlc,
                hlc_clock.device_id(),
                "page",
                &input.page_id,
                "upsert",
                Some(&existing.hlc),
                &payload_json,
                now,
            )?;

            Ok(updated)
        })
    }

    /// Soft-delete a page and cascade soft-delete to all of its active descendants.
    pub fn trash_page(&self, page_id: &str, hlc_clock: &HlcClock) -> AppResult<Vec<String>> {
        self.with_tx(|tx| Self::trash_page_in_tx(tx, page_id, hlc_clock))
    }

    pub(crate) fn trash_page_in_tx(
        tx: &Transaction<'_>,
        page_id: &str,
        hlc_clock: &HlcClock,
    ) -> AppResult<Vec<String>> {
        let _ = load_page_meta_in_conn(tx, page_id)?;
        let ids = collect_subtree_ids(tx, page_id, Some(false))?;
        let now = now_ms();

        for id in &ids {
            let meta = load_page_meta_in_conn(tx, id)?;
            if meta.is_deleted {
                continue;
            }
            let hlc = hlc_clock.tick();
            tx.execute(
                "UPDATE pages SET is_deleted = 1, deleted_at = ?1, updated_at = ?1, hlc = ?2 WHERE id = ?3",
                params![now, hlc, id],
            )
            .map_err(map_sql_err)?;

            let tombstone = serde_json::json!({
                "id": id,
                "is_deleted": true,
                "deleted_at": now,
                "updated_at": now,
                "hlc": hlc,
            });
            crate::databases::sync::set_page_deleted(
                tx, id, true, now, &hlc, hlc_clock.device_id(),
            )?;
            insert_sync_op(
                tx,
                &hlc,
                hlc_clock.device_id(),
                "page",
                id,
                "delete",
                Some(&meta.hlc),
                &tombstone.to_string(),
                now,
            )?;
        }

        Ok(ids)
    }

    /// Restore a trashed page (and its trashed descendants).
    /// If the page's parent is deleted or missing, reparents the restored page to root (`parent_id = NULL`).
    pub fn restore_page(&self, page_id: &str, hlc_clock: &HlcClock) -> AppResult<Vec<String>> {
        self.with_tx(|tx| {
            let root = load_page_meta_in_conn(tx, page_id)?;
            let ids = collect_subtree_ids(tx, page_id, Some(true))?;
            let now = now_ms();

            // Check if root's parent is missing or still deleted
            let reparent_to_root = match &root.parent_id {
                Some(pid) => {
                    let parent_active: Option<i64> = tx
                        .query_row(
                            "SELECT is_deleted FROM pages WHERE id = ?1",
                            params![pid],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(map_sql_err)?;
                    !matches!(parent_active, Some(0))
                }
                None => false,
            };

            for id in &ids {
                let meta = load_page_meta_in_conn(tx, id)?;
                let hlc = hlc_clock.tick();

                if id == page_id && reparent_to_root {
                    let last = query_last_sibling_order_key(tx, None)?;
                    let new_order = key_between(last.as_deref(), None, hlc_clock.device_id());
                    tx.execute(
                        "UPDATE pages SET parent_id = NULL, order_key = ?1, is_deleted = 0, deleted_at = NULL, updated_at = ?2, hlc = ?3 WHERE id = ?4",
                        params![new_order, now, hlc, id],
                    )
                    .map_err(map_sql_err)?;
                } else {
                    tx.execute(
                        "UPDATE pages SET is_deleted = 0, deleted_at = NULL, updated_at = ?1, hlc = ?2 WHERE id = ?3",
                        params![now, hlc, id],
                    )
                    .map_err(map_sql_err)?;
                }

                let updated = load_page_meta_in_conn(tx, id)?;
                crate::databases::sync::set_page_deleted(
                    tx, id, false, now, &hlc, hlc_clock.device_id(),
                )?;
                upsert_fts_entry(tx, id, id, ENTITY_PAGE_TITLE, &updated.title)?;
                let payload_json = serde_json::to_string(&updated)?;
                insert_sync_op(
                    tx,
                    &hlc,
                    hlc_clock.device_id(),
                    "page",
                    id,
                    "upsert",
                    Some(&meta.hlc),
                    &payload_json,
                    now,
                )?;
            }

            Ok(ids)
        })
    }

    /// List all soft-deleted pages currently in trash, newest-deleted first.
    pub fn list_trash(&self) -> AppResult<Vec<PageNode>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT
                        id, parent_id, order_key, node_type, title, icon,
                        is_favorite, is_template, is_node_locked, is_deleted, deleted_at, created_at, updated_at
                    FROM pages
                    WHERE is_deleted = 1
                    ORDER BY deleted_at DESC, updated_at DESC
                    "#,
                )
                .map_err(map_sql_err)?;
            let rows = stmt.query_map([], row_to_page_node).map_err(map_sql_err)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(map_sql_err)?);
            }
            Ok(out)
        })
    }

    /// Physically delete trashed pages (either the given IDs + their descendants, or all trashed pages
    /// when `page_ids` is `None`), returning orphaned `blob_id`s that are no longer referenced by any
    /// remaining attachment row so the caller can shred their `.cnblob` files from disk.
    pub fn purge_trash(
        &self,
        page_ids: Option<&[String]>,
        hlc_clock: &HlcClock,
    ) -> AppResult<Vec<String>> {
        self.purge_selected(page_ids, None, hlc_clock)
    }

    /// Expiry is per page. A newer descendant must get its own full 30 days.
    pub fn purge_expired_trash(&self, hlc_clock: &HlcClock) -> AppResult<Vec<String>> {
        let cutoff = now_ms() - 30 * 86_400_000;
        self.purge_selected(None, Some(cutoff), hlc_clock)
    }

    fn purge_selected(
        &self,
        page_ids: Option<&[String]>,
        cutoff: Option<i64>,
        hlc_clock: &HlcClock,
    ) -> AppResult<Vec<String>> {
        self.with_tx(|tx| {
            let mut target_ids: HashSet<String> = HashSet::new();
            match page_ids {
                Some(ids) => {
                    for id in ids {
                        let sub = collect_subtree_ids(tx, id, None)?;
                        for sid in sub {
                            let is_del: Option<i64> = tx
                                .query_row(
                                    "SELECT is_deleted FROM pages WHERE id = ?1",
                                    params![sid],
                                    |r| r.get(0),
                                )
                                .optional()
                                .map_err(map_sql_err)?;
                            if is_del == Some(1) {
                                target_ids.insert(sid);
                            }
                        }
                    }
                }
                None => {
                    let mut stmt = tx
                        .prepare("SELECT id FROM pages WHERE is_deleted = 1
                                  AND (?1 IS NULL OR deleted_at <= ?1)")
                        .map_err(map_sql_err)?;
                    let rows = stmt
                        .query_map([cutoff], |r| r.get::<_, String>(0))
                        .map_err(map_sql_err)?;
                    for r in rows {
                        target_ids.insert(r.map_err(map_sql_err)?);
                    }
                }
            }

            if target_ids.is_empty() {
                return Ok(Vec::new());
            }

            let mut candidate_blobs: HashSet<String> = HashSet::new();
            let now = now_ms();

            for pid in &target_ids {
                // Collect candidate blob_ids and thumb_blob_ids from attachments on this page
                {
                    let mut stmt = tx
                        .prepare("SELECT blob_id, thumb_blob_id FROM attachments WHERE page_id = ?1")
                        .map_err(map_sql_err)?;
                    let rows = stmt
                        .query_map(params![pid], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                        })
                        .map_err(map_sql_err)?;
                    for row in rows {
                        let (blob_id, thumb_id) = row.map_err(map_sql_err)?;
                        candidate_blobs.insert(blob_id);
                        if let Some(tb) = thumb_id {
                            candidate_blobs.insert(tb);
                        }
                    }
                }

                // Delete dependent records before deleting page row (foreign_keys = ON)
                delete_fts_for_page(tx, pid)?;
                tx.execute(
                    "DELETE FROM block_links WHERE source_page_id = ?1 OR target_page_id = ?1",
                    params![pid],
                )
                .map_err(map_sql_err)?;
                tx.execute("DELETE FROM page_tags WHERE page_id = ?1", params![pid])
                    .map_err(map_sql_err)?;
                tx.execute("DELETE FROM workspace_kv WHERE key = 'page_tags:' || ?1", [pid])
                    .map_err(map_sql_err)?;
                tx.execute("DELETE FROM database_rows WHERE page_id = ?1", [pid])
                    .map_err(map_sql_err)?;
                tx.execute("DELETE FROM page_snapshots WHERE page_id = ?1", params![pid])
                    .map_err(map_sql_err)?;
                tx.execute("DELETE FROM attachments WHERE page_id = ?1", params![pid])
                    .map_err(map_sql_err)?;
                tx.execute("DELETE FROM blocks WHERE page_id = ?1", params![pid])
                    .map_err(map_sql_err)?;

                // A zero timestamp marks an incoming permanent deletion.
                let (deleted_at, previous): (Option<i64>, String) = tx.query_row(
                    "SELECT deleted_at, hlc FROM pages WHERE id=?1", [pid],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                ).map_err(map_sql_err)?;
                if deleted_at == Some(0) {
                    continue;
                }
                hlc_clock.observe(&previous);
                let hlc = hlc_clock.tick();
                let tombstone = serde_json::json!({
                    "id": pid,
                    "purged": true,
                    "is_deleted": true,
                    "hlc": hlc,
                });
                insert_sync_op(
                    tx,
                    &hlc,
                    hlc_clock.device_id(),
                    "page",
                    pid,
                    "delete",
                    None,
                    &tombstone.to_string(),
                    now,
                )?;
            }

            // Finally delete the page rows themselves
            for pid in &target_ids {
                delete_fts_entry(tx, pid, ENTITY_PAGE_TITLE)?;
                tx.execute("DELETE FROM pages WHERE id = ?1", params![pid])
                    .map_err(map_sql_err)?;
            }

            // Determine which candidate blobs are truly orphaned (unreferenced by remaining attachments)
            let mut orphaned = Vec::new();
            for blob_id in candidate_blobs {
                let ref_count: i64 = tx
                    .query_row(
                        "SELECT count(*) FROM attachments WHERE blob_id = ?1 OR thumb_blob_id = ?1",
                        params![blob_id],
                        |r| r.get(0),
                    )
                    .map_err(map_sql_err)?;
                if ref_count == 0 {
                    orphaned.push(blob_id);
                }
            }
            orphaned.sort();

            Ok(orphaned)
        })
    }

    /// Return FlowUs-style folder children: active subpages and directly attached encrypted files.
    pub fn get_folder_items(&self, folder_id: &str) -> AppResult<FolderItemsResponse> {
        let workspace_id = self.workspace_id().to_string();
        self.with_conn(|conn| {
            let _ = load_page_meta_in_conn(conn, folder_id)?;

            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT
                        id, parent_id, order_key, node_type, title, icon,
                        is_favorite, is_template, is_node_locked, is_deleted, deleted_at, created_at, updated_at
                    FROM pages
                    WHERE parent_id = ?1 AND is_deleted = 0
                    ORDER BY order_key ASC
                    "#,
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![folder_id], row_to_page_node)
                .map_err(map_sql_err)?;
            let mut subpages = Vec::new();
            for r in rows {
                subpages.push(r.map_err(map_sql_err)?);
            }

            let attachments = load_page_attachments_in_conn(conn, &workspace_id, folder_id)?;

            Ok(FolderItemsResponse {
                folder_id: folder_id.to_string(),
                subpages,
                attachments,
            })
        })
    }
}

fn clone_template_blocks(
    tx: &Transaction<'_>,
    template_id: &str,
    target_page_id: &str,
    hlc_clock: &HlcClock,
    now: i64,
) -> AppResult<()> {
    let source_blocks = load_page_blocks_in_conn(tx, template_id)?;
    clone_blocks(tx, source_blocks, target_page_id, hlc_clock, now)
}

pub(crate) fn clone_blocks(
    tx: &Transaction<'_>,
    source_blocks: Vec<BlockRecord>,
    target_page_id: &str,
    hlc_clock: &HlcClock,
    now: i64,
) -> AppResult<()> {
    if source_blocks.is_empty() {
        return Ok(());
    }

    let mut id_map: HashMap<String, String> = HashMap::with_capacity(source_blocks.len());
    for b in &source_blocks {
        id_map.insert(b.id.clone(), new_id());
    }

    for b in source_blocks {
        let new_block_id = id_map[&b.id].clone();
        let new_parent_id = b.parent_id.as_ref().and_then(|pid| id_map.get(pid).cloned());
        let hlc = hlc_clock.tick();

        tx.execute(
            r#"
            INSERT INTO blocks (
                id, page_id, parent_id, order_key, block_type,
                props_json, content_json, plain_text, is_deleted,
                created_at, updated_at, hlc
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?9, ?10)
            "#,
            params![
                new_block_id,
                target_page_id,
                new_parent_id,
                b.order_key,
                b.block_type,
                b.props_json,
                b.content_json,
                b.plain_text,
                now,
                hlc,
            ],
        )
        .map_err(map_sql_err)?;

        upsert_fts_entry(tx, &new_block_id, target_page_id, ENTITY_BLOCK, &b.plain_text)?;
        rebuild_block_links(
            tx,
            target_page_id,
            &new_block_id,
            &b.block_type,
            &b.props_json,
            &b.content_json,
            now,
        )?;

        let cloned = BlockRecord {
            id: new_block_id.clone(),
            page_id: target_page_id.to_string(),
            parent_id: new_parent_id,
            order_key: b.order_key,
            block_type: b.block_type,
            props_json: b.props_json,
            content_json: b.content_json,
            plain_text: b.plain_text,
            is_deleted: false,
            created_at: now,
            updated_at: now,
            hlc: hlc.clone(),
        };
        let payload_json = serde_json::to_string(&cloned)?;
        insert_sync_op(
            tx,
            &hlc,
            hlc_clock.device_id(),
            "block",
            &new_block_id,
            "upsert",
            None,
            &payload_json,
            now,
        )?;
    }

    Ok(())
}
