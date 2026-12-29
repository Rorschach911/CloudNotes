use super::*;
use crate::databases::sync::Part;
use std::collections::HashMap;

pub(super) const TABLES: &[(&str, &str, &str)] = &[
    ("page", "pages", "id"),
    ("block", "blocks", "id"),
    ("attachment", "attachments", "id"),
    ("tag", "tags", "id"),
    ("kv", "workspace_kv", "key"),
    ("database", "databases", "id"),
    ("database_field", "database_fields", "id"),
    ("database_view", "database_views", "id"),
    ("database_row", "database_rows", "id"),
];

pub(super) fn table(kind: &str) -> AppResult<(&'static str, &'static str)> {
    TABLES
        .iter()
        .find(|(k, _, _)| *k == kind)
        .map(|(_, t, k)| (*t, *k))
        .ok_or_else(invalid)
}

// All identifiers below are constants. Keep only the last notification for
// each entity. This covers ordinary RPC, snapshot restores and physical
// deletes, including operations that have no surviving sync_ops payload.
pub(super) fn initialize(tx: &Transaction<'_>) -> AppResult<String> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS replica_origin(epoch TEXT PRIMARY KEY, dirty INTEGER NOT NULL)",
    )
    .sql()?;
    let state: Option<(String, bool)> = tx
        .query_row("SELECT epoch,dirty FROM replica_origin", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .sql()?;
    let (epoch, first) = match state {
        Some((id, false)) => return Ok(id),
        Some((id, true)) => (id, false),
        None => (new_id(), true),
    };
    if first {
        tx.execute_batch("CREATE TABLE replica_seen(op_id TEXT PRIMARY KEY,digest BLOB NOT NULL);
            CREATE TABLE replica_recovery(source TEXT PRIMARY KEY,page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE);
            CREATE TABLE replica_feed(seq INTEGER PRIMARY KEY,kind TEXT NOT NULL,
                id TEXT NOT NULL);
            CREATE INDEX replica_entity ON replica_feed(kind,id);
            CREATE TRIGGER replica_compact AFTER INSERT ON replica_feed BEGIN
                DELETE FROM replica_feed WHERE kind=NEW.kind AND id=NEW.id AND seq<NEW.seq;
            END;
            CREATE TRIGGER replica_visibility AFTER UPDATE OF is_node_locked,node_lock_meta_json,parent_id ON pages
            WHEN NEW.is_node_locked<>OLD.is_node_locked OR NEW.node_lock_meta_json IS NOT OLD.node_lock_meta_json
                OR (NEW.parent_id IS NOT OLD.parent_id AND EXISTS(SELECT 1 FROM pages WHERE is_node_locked=1 OR node_lock_meta_json IS NOT NULL))
            BEGIN UPDATE replica_origin SET dirty=1; END;").sql()?;
        tx.execute("INSERT INTO replica_origin VALUES(?1,0)", [&epoch])
            .sql()?;
    }
    for &(kind, table, key) in TABLES {
        let include = |prefix: &str| {
            if kind != "kv" {
                "1".to_string()
            } else {
                format!(
                    "({prefix}key IN ('workspace.profile','workbench.preferences.v1')
                    OR {prefix}key GLOB 'canvas.?*' OR {prefix}key GLOB 'page_tags:?*')"
                )
            }
        };
        if first {
            for (action, row) in [("INSERT", "NEW"), ("DELETE", "OLD"), ("UPDATE", "NEW")] {
                let condition = include(&format!("{row}."));
                tx.execute_batch(&format!(
                    "CREATE TRIGGER replica_{table}_{action} AFTER {action} ON {table} WHEN {condition}
                     BEGIN
                       INSERT INTO replica_feed(kind,id) VALUES('{kind}',{row}.{key});
                     END;"
                )).sql()?;
            }
        }
        // Revisit descendants when a lock boundary changes, including when it
        // is removed. Keep prior tombstones for devices that have been away.
        let condition = include("");
        tx.execute_batch(&format!(
            "INSERT OR REPLACE INTO replica_feed(kind,id) SELECT '{kind}',{key} FROM {table} WHERE {condition};"
        )).sql()?;
    }
    tx.execute("UPDATE replica_origin SET dirty=0", []).sql()?;
    Ok(epoch)
}

fn read(
    tx: &Transaction<'_>,
    workspace: &str,
    kind: &str,
    id: &str,
    device: &str,
) -> AppResult<Option<SyncOpRecord>> {
    let (table, key) = table(kind)?;
    let stamp: Option<String> = tx
        .prepare_cached(&format!("SELECT hlc FROM {table} WHERE {key}=?1"))
        .sql()?
        .query_row([id], |r| r.get(0))
        .optional()
        .sql()?;
    let mut op = SyncOpRecord {
        op_id: new_id(),
        hlc: stamp.clone().unwrap_or_default(),
        device_id: device.into(),
        entity_type: kind.into(),
        entity_id: id.into(),
        op_type: "upsert".into(),
        base_hlc: None,
        payload_json: String::new(),
        is_pushed: true,
        created_at: now_ms(),
    };
    if stamp.is_none() || (kind == "page" && !page_visible(tx, id)?) {
        // No payload, revision or parent information about a protected page.
        op.hlc.clear();
        op.op_type = "purge".into();
        op.payload_json = "{}".into();
        return Ok(Some(op));
    }
    let payload = match kind {
        "page" => serde_json::to_value(crate::pages::load_page_meta_in_conn(tx, id)?)?,
        "block" => {
            let block = crate::blocks::load_block_by_id(tx, id)?.ok_or_else(invalid)?;
            if block.is_deleted {
                op.op_type = "delete".into();
                json!({"id":id, "page_id":block.page_id, "updated_at":block.updated_at})
            } else {
                serde_json::to_value(block)?
            }
        }
        "attachment" => {
            let mut stmt = tx.prepare_cached(
                "SELECT id,page_id,block_id,blob_id,thumb_blob_id,original_name,mime_type,size_bytes,
                        sha256_plain,meta_json,created_at,is_deleted FROM attachments WHERE id=?1"
            ).sql()?;
            let (meta, deleted) = stmt
                .query_row([id], |r| {
                    Ok((
                        crate::attachments::row_to_attachment_meta(workspace, r)?,
                        r.get::<_, bool>(11)?,
                    ))
                })
                .sql()?;
            if deleted {
                op.op_type = "delete".into();
                json!({"id":id,"page_id":meta.page_id})
            } else {
                serde_json::to_value(meta)?
            }
        }
        "tag" => {
            let mut stmt = tx
                .prepare_cached("SELECT name,color,created_at FROM tags WHERE id=?1")
                .sql()?;
            stmt.query_row([id], |r| {
                Ok(json!({
                    "id":id,
                    "name":r.get::<_,String>(0)?,
                    "color":r.get::<_,String>(1)?,
                    "created_at":r.get::<_,i64>(2)?
                }))
            })
            .sql()?
        }
        "kv" => {
            if !public_key(id) {
                return Ok(None);
            }
            let (raw, updated): (String, i64) = tx
                .prepare_cached("SELECT value_json,updated_at FROM workspace_kv WHERE key=?1")
                .sql()?
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .sql()?;
            if let Some(page) = id.strip_prefix("page_tags:") {
                let stored: Value = serde_json::from_str(&raw)?;
                json!({"page_id":page, "tag_ids":stored["tag_ids"],"updated_at":updated,"hlc":op.hlc})
            } else {
                let value = match id {
                    "workspace.profile" => serde_json::to_string(&serde_json::from_str::<
                        crate::WorkspaceProfile,
                    >(&raw)?)?,
                    "workbench.preferences.v1" => {
                        serde_json::to_string(&serde_json::from_str::<
                            cn_core::WorkbenchPreferences,
                        >(&raw)?)?
                    }
                    _ => serde_json::to_string(&serde_json::from_str::<(u32, u32)>(&raw)?)?,
                };
                json!({"key":id,"value_json":value,"updated_at":updated})
            }
        }
        _ => {
            let part = match kind {
                "database" => Part::Database,
                "database_field" => Part::Field,
                "database_view" => Part::View,
                "database_row" => Part::Item,
                _ => return Err(invalid()),
            };
            let mut stmt = tx
                .prepare_cached(&format!("{} WHERE id=?1", part.select()))
                .sql()?;
            let mut rows = stmt.query([id]).sql()?;
            return Ok(Some(
                part.encode(rows.next().sql()?.ok_or_else(invalid)?, device)?,
            ));
        }
    };
    op.payload_json = serde_json::to_string(&payload)?;
    Ok(Some(op))
}

struct Batch<'a> {
    workspace: &'a str,
    device: &'a str,
    included: HashMap<(String, String), bool>,
    ops: Vec<SyncOpRecord>,
    bytes: usize,
}

impl Batch<'_> {
    // A parent may have moved ahead of its child in the feed while paging.
    // Include it once in the same transaction so foreign keys always hold.
    fn append(&mut self, tx: &Transaction<'_>, kind: &str, id: &str) -> AppResult<bool> {
        let key = (kind.to_owned(), id.to_owned());
        if let Some(visible) = self.included.get(&key) {
            return Ok(*visible);
        }
        let Some(op) = read(tx, self.workspace, kind, id, self.device)? else {
            return Ok(false);
        };
        let visible = op.op_type != "purge";
        if visible {
            let value: Value = serde_json::from_str(&op.payload_json)?;
            let page = match kind {
                "kv" => kv_page(id),
                "block" | "attachment" | "database" | "database_row" => value["page_id"].as_str(),
                _ => None,
            };
            if let Some(page) = page {
                if !self.append(tx, "page", page)? {
                    return Ok(false);
                }
            }
            if matches!(kind, "database_field" | "database_view" | "database_row") {
                let db = value["database_id"].as_str().ok_or_else(invalid)?;
                if !self.append(tx, "database", db)? {
                    return Ok(false);
                }
            }
        }
        self.included.insert(key, visible);
        self.bytes += op.payload_json.len();
        self.ops.push(op);
        Ok(visible)
    }
}

pub(super) fn pull(
    tx: &Transaction<'_>,
    workspace: &str,
    after: i64,
    device: &str,
) -> AppResult<(Vec<SyncOpRecord>, i64, bool)> {
    let mut batch = Batch {
        workspace,
        device,
        included: HashMap::new(),
        ops: Vec::new(),
        bytes: 0,
    };
    let mut stmt = tx
        .prepare("SELECT seq,kind,id FROM replica_feed WHERE seq>?1 ORDER BY seq LIMIT ?2")
        .sql()?;
    let mut rows = stmt.query(params![after, BATCH + 1]).sql()?;
    let mut next = after;
    let mut count = 0;
    while let Some(row) = rows.next().sql()? {
        if count >= BATCH || batch.bytes >= TARGET_BYTES {
            return Ok((batch.ops, next, true));
        }
        let kind: String = row.get(1).sql()?;
        let id: String = row.get(2).sql()?;
        batch.append(tx, &kind, &id)?;
        next = row.get(0).sql()?;
        count += 1;
    }
    Ok((batch.ops, next, false))
}

pub(super) fn accept(
    tx: &Transaction<'_>,
    incoming: &SyncOpRecord,
    clock: &HlcClock,
) -> AppResult<()> {
    let mut op = incoming.clone();
    let kind = &op.entity_type;
    let id = &op.entity_id;
    let (table, key) = table(kind)?;
    if kind == "kv" && !public_key(id) {
        return Err(invalid());
    }
    if op.op_type == "purge" {
        match kind.as_str() {
            "page" => {
                cn_search::delete_fts_for_page(tx, id)?;
                tx.execute(
                    "DELETE FROM block_links WHERE source_page_id=?1 OR target_page_id=?1",
                    [id],
                )
                .sql()?;
                tx.execute(
                    "DELETE FROM workspace_kv WHERE key IN ('page_tags:'||?1,'canvas.'||?1)",
                    [id],
                )
                .sql()?;
                for child in [
                    "blocks",
                    "attachments",
                    "page_tags",
                    "page_snapshots",
                    "database_rows",
                ] {
                    tx.execute(&format!("DELETE FROM {child} WHERE page_id=?1"), [id])
                        .sql()?;
                }
                for child in ["database_rows", "database_fields", "database_views"] {
                    tx.execute(&format!("DELETE FROM {child} WHERE database_id IN (SELECT id FROM databases WHERE page_id=?1)"),[id]).sql()?;
                }
                tx.execute("DELETE FROM databases WHERE page_id=?1", [id])
                    .sql()?;
            }
            "database" => {
                for child in ["database_rows", "database_fields", "database_views"] {
                    tx.execute(&format!("DELETE FROM {child} WHERE database_id=?1"), [id])
                        .sql()?;
                }
            }
            "tag" => {
                tx.execute("DELETE FROM page_tags WHERE tag_id=?1", [id])
                    .sql()?;
            }
            "block" => {
                cn_search::delete_fts_entry(tx, id, cn_search::ENTITY_BLOCK)?;
                tx.execute("DELETE FROM block_links WHERE source_block_id=?1", [id])
                    .sql()?;
            }
            "attachment" => cn_search::delete_fts_entry(tx, id, cn_search::ENTITY_ATTACHMENT_NAME)?,
            _ => {}
        }
        tx.execute(&format!("DELETE FROM {table} WHERE {key}=?1"), [id])
            .sql()?;
        return Ok(());
    }
    if kind == "tag" {
        // Peers may independently create two tags with the same name. The
        // server disambiguates them; free the unique slot even if the final
        // name for the other tag arrives in a subsequent batch.
        let value: Value = serde_json::from_str(&op.payload_json)?;
        let name = value["name"].as_str().ok_or_else(invalid)?;
        tx.execute(
            "UPDATE tags SET name=name || ' (' || ?1 || ')' WHERE name=?2 AND id<>?3",
            params![new_id(), name, id],
        )
        .sql()?;
    }
    // The server has already merged this version. Don't independently choose
    // another winner or create another conflict copy on the receiving peer.
    tx.prepare_cached(&format!("UPDATE {table} SET hlc='' WHERE {key}=?1"))
        .sql()?
        .execute([id])
        .sql()?;
    op.base_hlc = Some(String::new());
    apply_remote_op_in_tx(tx, &op, clock)?;
    Ok(())
}
