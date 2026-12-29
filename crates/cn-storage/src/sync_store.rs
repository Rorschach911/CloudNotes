use rusqlite::{params, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use cn_core::{
    now_ms, AppError, AppResult, BlockRecord, HlcClock, HlcTimestamp, PageMeta,
    SyncConflictInfo,
};
use cn_search::{
    delete_fts_entry, upsert_fts_entry, ENTITY_ATTACHMENT_NAME, ENTITY_BLOCK, ENTITY_PAGE_TITLE,
};

use crate::blocks::{load_block_by_id, rebuild_block_links};
use crate::db::{insert_sync_op, map_sql_err, VaultDb};
use crate::snapshots::create_page_snapshot_in_tx;

/// Row representation of `sync_ops` (DESIGN-02 §2.4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncOpRecord {
    pub op_id: String,
    pub hlc: String,
    pub device_id: String,
    pub entity_type: String,
    pub entity_id: String,
    pub op_type: String,
    pub base_hlc: Option<String>,
    pub payload_json: String,
    pub is_pushed: bool,
    pub created_at: i64,
}

/// Row representation of `sync_cursors` (DESIGN-02 §2.4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncCursorRecord {
    pub remote_device_id: String,
    pub last_pack_seq: i64,
    pub last_pack_hlc: String,
    pub updated_at: i64,
}

/// Outcome of applying a single remote sync operation.
#[derive(Debug, Clone)]
pub struct ApplyRemoteOpOutcome {
    pub applied: bool,
    pub conflict: Option<SyncConflictInfo>,
    pub affected_page_id: Option<String>,
}

impl VaultDb {
    /// Query unpushed `sync_ops` ordered by HLC ascending.
    pub fn get_unpushed_ops(&self, limit: Option<u32>) -> AppResult<Vec<SyncOpRecord>> {
        self.with_conn(|conn| {
            let sql = match limit {
                Some(l) => format!(
                    r#"
                    SELECT op_id, hlc, device_id, entity_type, entity_id,
                           op_type, base_hlc, payload_json, is_pushed, created_at
                    FROM sync_ops
                    WHERE is_pushed = 0
                    ORDER BY hlc ASC
                    LIMIT {l}
                    "#
                ),
                None => r#"
                    SELECT op_id, hlc, device_id, entity_type, entity_id,
                           op_type, base_hlc, payload_json, is_pushed, created_at
                    FROM sync_ops
                    WHERE is_pushed = 0
                    ORDER BY hlc ASC
                    "#
                .to_string(),
            };

            let mut stmt = conn.prepare(&sql).map_err(map_sql_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(SyncOpRecord {
                        op_id: r.get(0)?,
                        hlc: r.get(1)?,
                        device_id: r.get(2)?,
                        entity_type: r.get(3)?,
                        entity_id: r.get(4)?,
                        op_type: r.get(5)?,
                        base_hlc: r.get(6)?,
                        payload_json: r.get(7)?,
                        is_pushed: r.get::<_, i64>(8)? != 0,
                        created_at: r.get(9)?,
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

    /// Count pending unpushed sync operations.
    pub fn count_unpushed_ops(&self) -> AppResult<u64> {
        self.with_conn(|conn| {
            let cnt: i64 = conn
                .query_row(
                    "SELECT count(*) FROM sync_ops WHERE is_pushed = 0",
                    [],
                    |r| r.get(0),
                )
                .map_err(map_sql_err)?;
            Ok(cnt.max(0) as u64)
        })
    }

    /// Mark a batch of `op_id`s as pushed (`is_pushed = 1`) in a single transaction.
    pub fn mark_ops_pushed(&self, op_ids: &[String]) -> AppResult<u64> {
        if op_ids.is_empty() {
            return Ok(0);
        }
        self.with_tx(|tx| {
            let mut stmt = tx
                .prepare("UPDATE sync_ops SET is_pushed = 1 WHERE op_id = ?1")
                .map_err(map_sql_err)?;
            let mut updated = 0u64;
            for id in op_ids {
                updated += stmt.execute(params![id]).map_err(map_sql_err)? as u64;
            }
            Ok(updated)
        })
    }

    /// Read sync cursor for a remote device.
    pub fn get_sync_cursor(&self, remote_device_id: &str) -> AppResult<Option<SyncCursorRecord>> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT remote_device_id, last_pack_seq, last_pack_hlc, updated_at FROM sync_cursors WHERE remote_device_id = ?1",
                params![remote_device_id],
                |r| {
                    Ok(SyncCursorRecord {
                        remote_device_id: r.get(0)?,
                        last_pack_seq: r.get(1)?,
                        last_pack_hlc: r.get(2)?,
                        updated_at: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(map_sql_err)
        })
    }

    /// List all known remote device cursors.
    pub fn list_sync_cursors(&self) -> AppResult<Vec<SyncCursorRecord>> {
        self.with_conn(Self::sync_cursors_in_conn)
    }

    pub fn sync_cursors_in_conn(conn: &rusqlite::Connection) -> AppResult<Vec<SyncCursorRecord>> {
        let mut stmt = conn
            .prepare(
                "SELECT remote_device_id, last_pack_seq, last_pack_hlc, updated_at FROM sync_cursors ORDER BY remote_device_id ASC",
            )
            .map_err(map_sql_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SyncCursorRecord {
                    remote_device_id: r.get(0)?,
                    last_pack_seq: r.get(1)?,
                    last_pack_hlc: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            })
            .map_err(map_sql_err)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(map_sql_err)?);
        }
        Ok(out)
    }

    /// Upsert a remote device's sync cursor.
    pub fn upsert_sync_cursor(
        &self,
        remote_device_id: &str,
        last_pack_seq: i64,
        last_pack_hlc: &str,
    ) -> AppResult<()> {
        self.with_tx(|tx| {
            upsert_sync_cursor_in_tx(tx, remote_device_id, last_pack_seq, last_pack_hlc)
        })
    }

    /// Apply a single remote sync op transactionally (with HLC causality merge, FTS5/backlinks
    /// maintenance, and DESIGN-02 §5.4 conflict detection + zero-loss conflict copy retention).
    pub fn apply_remote_op(
        &self,
        op: &SyncOpRecord,
        hlc_clock: &HlcClock,
    ) -> AppResult<ApplyRemoteOpOutcome> {
        self.with_tx(|tx| apply_remote_op_in_tx(tx, op, hlc_clock))
    }

    /// The live callouts are authoritative, including conflicts pulled by
    /// background sync and unresolved copies surviving multiple sync cycles.
    pub fn list_sync_conflicts(&self) -> AppResult<Vec<SyncConflictInfo>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT b.id,b.page_id,b.props_json,b.created_at FROM blocks b
                 JOIN pages p ON p.id=b.page_id WHERE b.block_type='callout'
                 AND b.is_deleted=0 AND p.is_deleted=0 AND instr(b.props_json,'conflictOf')>0
                 ORDER BY b.created_at DESC, b.id"
            ).map_err(map_sql_err)?;
            let mut rows = stmt.query([]).map_err(map_sql_err)?;
            let mut result = Vec::new();
            while let Some(row) = rows.next().map_err(map_sql_err)? {
                let json: String = row.get(2).map_err(map_sql_err)?;
                let Ok(props) = serde_json::from_str::<Value>(&json) else { continue };
                let Some(id) = props["conflictOf"].as_str() else { continue };
                result.push(SyncConflictInfo {
                    page_id: row.get(1).map_err(map_sql_err)?,
                    block_id: id.to_string(),
                    conflict_block_id: row.get(0).map_err(map_sql_err)?,
                    source_device_id: props["sourceDeviceId"].as_str().unwrap_or_default().to_owned(),
                    detected_at: row.get(3).map_err(map_sql_err)?,
                    summary: "并发编辑副本".into(),
                });
            }
            Ok(result)
        })
    }

    /// Atomically apply all ops from a remote delta pack and advance that remote device's cursor.
    pub fn apply_remote_batch(
        &self,
        remote_device_id: &str,
        pack_seq: i64,
        pack_hlc: &str,
        ops: &[SyncOpRecord],
        hlc_clock: &HlcClock,
    ) -> AppResult<Vec<ApplyRemoteOpOutcome>> {
        self.with_tx(|tx| {
            let last_seq: i64 = tx.query_row(
                "SELECT last_pack_seq FROM sync_cursors WHERE remote_device_id=?1",
                params![remote_device_id], |r| r.get(0),
            ).optional().map_err(map_sql_err)?.unwrap_or(0);
            if pack_seq <= last_seq { return Ok(Vec::new()); }
            if last_seq.checked_add(1) != Some(pack_seq) {
                return Err(AppError::SyncTransportError("同步包序号不连续".into()));
            }
            let mut outcomes = Vec::with_capacity(ops.len());
            for op in ops {
                outcomes.push(apply_remote_op_in_tx(tx, op, hlc_clock)?);
            }
            upsert_sync_cursor_in_tx(tx, remote_device_id, pack_seq, pack_hlc)?;
            Ok(outcomes)
        })
    }

    /// A snapshot can contain dependent records from multiple devices. Never
    /// publish a half-restored table or advance any cursor if one record fails.
    pub fn apply_remote_snapshot(
        &self,
        ops: &[SyncOpRecord],
        cursors: &[SyncCursorRecord],
        device_id: &str,
        clock: &HlcClock,
    ) -> AppResult<u64> {
        self.with_tx(|tx| {
            let mut applied = 0;
            for op in ops {
                if apply_remote_op_in_tx(tx, op, clock)?.applied {
                    applied += 1;
                }
            }
            for cursor in cursors {
                if cursor.remote_device_id != device_id {
                    upsert_sync_cursor_in_tx(
                        tx, &cursor.remote_device_id, cursor.last_pack_seq, &cursor.last_pack_hlc,
                    )?;
                }
            }
            Ok(applied)
        })
    }
}

fn upsert_sync_cursor_in_tx(
    tx: &Transaction<'_>,
    remote_device_id: &str,
    last_pack_seq: i64,
    last_pack_hlc: &str,
) -> AppResult<()> {
    let now = now_ms();
    tx.execute(
        r#"
        INSERT INTO sync_cursors (remote_device_id, last_pack_seq, last_pack_hlc, updated_at)
        VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(remote_device_id) DO UPDATE SET
            last_pack_seq = excluded.last_pack_seq,
            last_pack_hlc = excluded.last_pack_hlc,
            updated_at = excluded.updated_at
        WHERE excluded.last_pack_seq >= sync_cursors.last_pack_seq
        "#,
        params![remote_device_id, last_pack_seq, last_pack_hlc, now],
    )
    .map_err(map_sql_err)?;
    Ok(())
}

pub(crate) fn apply_remote_op_in_tx(
    tx: &Transaction<'_>,
    op: &SyncOpRecord,
    hlc_clock: &HlcClock,
) -> AppResult<ApplyRemoteOpOutcome> {
    // Advance local HLC clock to preserve causal ordering
    hlc_clock.observe(&op.hlc);

    match op.entity_type.as_str() {
        "page" => apply_remote_page_op(tx, op),
        "database" | "database_field" | "database_view" | "database_row" => crate::databases::sync::apply(tx, op),
        "block" => apply_remote_block_op(tx, op, hlc_clock),
        "attachment" => apply_remote_attachment_op(tx, op),
        "tag" => apply_remote_tag_op(tx, op),
        "kv" => apply_remote_kv_op(tx, op),
        other => Err(AppError::InvalidInput(format!(
            "unsupported remote sync entity_type: '{other}'"
        ))),
    }
}

fn apply_remote_page_op(
    tx: &Transaction<'_>,
    op: &SyncOpRecord,
) -> AppResult<ApplyRemoteOpOutcome> {
    let existing: Option<(String, bool)> = tx
        .query_row(
            "SELECT hlc, is_deleted FROM pages WHERE id = ?1",
            params![op.entity_id],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .optional()
        .map_err(map_sql_err)?;

    if op.op_type == "delete" {
        if let Some((local_hlc, _)) = existing {
            // An older delete must not reset a newer trash deadline or undo a restore.
            if local_hlc > op.hlc {
                return Ok(ApplyRemoteOpOutcome {
                    applied: false,
                    conflict: None,
                    affected_page_id: None,
                });
            }
            let payload: Value = serde_json::from_str(&op.payload_json)?;
            let deleted_at = if payload["purged"] == true {
                // Expire immediately. The sweep after the pull also handles shared
                // attachment files and must not send this tombstone back.
                tx.execute("DELETE FROM page_snapshots WHERE page_id=?1", [&op.entity_id])
                    .map_err(map_sql_err)?;
                0
            } else {
                payload.get("deleted_at").and_then(Value::as_i64).unwrap_or_else(now_ms)
            };
            tx.execute(
                "UPDATE pages SET is_deleted = 1, deleted_at = ?1, updated_at = ?1, hlc = ?2 WHERE id = ?3",
                params![deleted_at, op.hlc, op.entity_id],
            )
            .map_err(map_sql_err)?;
            return Ok(ApplyRemoteOpOutcome {
                applied: true,
                conflict: None,
                affected_page_id: Some(op.entity_id.clone()),
            });
        }
        return Ok(ApplyRemoteOpOutcome {
            applied: false,
            conflict: None,
            affected_page_id: None,
        });
    }

    // Upsert page
    let remote: PageMeta = serde_json::from_str(&op.payload_json)?;
    if let Some((local_hlc, local_deleted)) = existing {
        // Edit-Wins over delete; otherwise LWW by HLC
        if !local_deleted && local_hlc >= op.hlc {
            return Ok(ApplyRemoteOpOutcome {
                applied: false,
                conflict: None,
                affected_page_id: None,
            });
        }
    }

    let props_json = serde_json::to_string(&remote.page_props)?;
    tx.execute(
        r#"
        INSERT INTO pages (
            id, parent_id, order_key, node_type, title, icon, cover_json,
            page_props_json, is_favorite, is_template, is_node_locked,
            node_lock_meta_json, is_deleted, deleted_at, created_at, updated_at, hlc
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
        ON CONFLICT(id) DO UPDATE SET
            parent_id = excluded.parent_id,
            order_key = excluded.order_key,
            node_type = excluded.node_type,
            title = excluded.title,
            icon = excluded.icon,
            cover_json = excluded.cover_json,
            page_props_json = excluded.page_props_json,
            is_favorite = excluded.is_favorite,
            is_template = excluded.is_template,
            is_node_locked = excluded.is_node_locked,
            node_lock_meta_json = excluded.node_lock_meta_json,
            is_deleted = excluded.is_deleted,
            deleted_at = excluded.deleted_at,
            updated_at = max(pages.updated_at, excluded.updated_at),
            hlc = excluded.hlc
        "#,
        params![
            remote.id,
            remote.parent_id,
            remote.order_key,
            remote.node_type.as_str(),
            remote.title,
            remote.icon,
            remote.cover_json,
            props_json,
            i64::from(remote.is_favorite),
            i64::from(remote.is_template),
            i64::from(remote.is_node_locked),
            remote.node_lock_meta_json,
            i64::from(remote.is_deleted),
            remote.deleted_at,
            remote.created_at,
            remote.updated_at,
            op.hlc,
        ],
    )
    .map_err(map_sql_err)?;

    upsert_fts_entry(tx, &remote.id, &remote.id, ENTITY_PAGE_TITLE, &remote.title)?;

    Ok(ApplyRemoteOpOutcome {
        applied: true,
        conflict: None,
        affected_page_id: Some(remote.id),
    })
}

fn apply_remote_block_op(
    tx: &Transaction<'_>,
    op: &SyncOpRecord,
    hlc_clock: &HlcClock,
) -> AppResult<ApplyRemoteOpOutcome> {
    let local = load_block_by_id(tx, &op.entity_id)?;
    let now = now_ms();

    if op.op_type == "delete" {
        let Some(local_block) = local else {
            return Ok(ApplyRemoteOpOutcome {
                applied: false,
                conflict: None,
                affected_page_id: None,
            });
        };
        // Edit-Wins over delete (DESIGN-02 §5.4 Scenario C)
        let concurrent_edit = !local_block.is_deleted
            && (local_block.hlc > op.hlc
                || op.base_hlc.as_deref() != Some(local_block.hlc.as_str()));
        if concurrent_edit {
            return Ok(ApplyRemoteOpOutcome {
                applied: false,
                conflict: None,
                affected_page_id: None,
            });
        }

        let modified = serde_json::from_str::<Value>(&op.payload_json)?
            .get("updated_at")
            .and_then(Value::as_i64)
            .unwrap_or(op.created_at);
        tx.execute(
            "UPDATE blocks SET is_deleted = 1, updated_at = ?1, hlc = ?2 WHERE id = ?3",
            params![modified, op.hlc, op.entity_id],
        )
        .map_err(map_sql_err)?;
        touch_synced_page(tx, &local_block.page_id, modified)?;
        delete_fts_entry(tx, &op.entity_id, ENTITY_BLOCK)?;
        tx.execute(
            "DELETE FROM block_links WHERE source_block_id = ?1",
            params![op.entity_id],
        )
        .map_err(map_sql_err)?;

        return Ok(ApplyRemoteOpOutcome {
            applied: true,
            conflict: None,
            affected_page_id: Some(local_block.page_id),
        });
    }

    // Remote UpsertBlock
    let remote: BlockRecord = serde_json::from_str(&op.payload_json)?;

    // Check for concurrent same-block content conflict (DESIGN-02 §5.4 Scenario B)
    let mut conflict_info: Option<SyncConflictInfo> = None;

    if let Some(local_block) = local {
        // A second peer can discover the same conflict after its copy has
        // already been resolved. Do not resurrect that original warning.
        if local_block.is_deleted && remote.id.starts_with("conflict-")
            && op.base_hlc.is_none() && local_block.hlc >= op.hlc {
            return Ok(ApplyRemoteOpOutcome { applied: false, conflict: None, affected_page_id: None });
        }
        let local_dev = HlcTimestamp::parse(&local_block.hlc)
            .map(|h| h.device_id)
            .unwrap_or_default();
        let base_matches = op.base_hlc.as_deref() == Some(local_block.hlc.as_str());
        let content_differs = !local_block.is_deleted
            && (local_block.plain_text != remote.plain_text
                || local_block.content_json != remote.content_json
                || local_block.block_type != remote.block_type
                || local_block.props_json != remote.props_json);

        let is_conflict = !base_matches && local_dev != op.device_id && content_differs;

        if is_conflict {
            // 1. Preserve a conflict backup snapshot before modifying
            create_page_snapshot_in_tx(tx, &remote.page_id, "conflict_backup")?;

            // 2. Deterministic winner by HLC lexicographical order
            let remote_wins = op.hlc > local_block.hlc;
            let (winner, loser, loser_device) = if remote_wins {
                (&remote, &local_block, local_dev.as_str())
            } else {
                (&local_block, &remote, op.device_id.as_str())
            };

            if remote_wins {
                write_block_row(tx, winner, &op.hlc, now)?;
            }

            // Different observers can meet different winners or have different
            // next siblings. Derive the warning solely from the displaced version.
            use sha2::{Digest, Sha256};
            let identity = serde_json::to_vec(&(&loser.id, &loser.hlc))?;
            let conflict_block_id = format!("conflict-{:x}", Sha256::digest(identity));
            if load_block_by_id(tx, &conflict_block_id)?.is_some() {
                return Ok(ApplyRemoteOpOutcome {
                    applied: remote_wins, conflict: None, affected_page_id: Some(winner.page_id.clone()),
                });
            }
            let conflict_hlc = loser.hlc.clone();
            let conflict_order = format!("{}V{}V", loser.order_key, &conflict_block_id[9..17]);
            let mut source = loser.clone();
            let timestamp = HlcTimestamp::parse(&loser.hlc);
            let loser_device = timestamp.as_ref().map(|t| t.device_id.as_str()).unwrap_or(loser_device);
            source.updated_at = timestamp.as_ref().map(|t| t.physical_ms as i64).unwrap_or(0);
            source.created_at = source.updated_at;
            let summary = format!("Conflict copy from device {loser_device}");
            let conflict_plain = format!("⚠️ {summary}: {}", loser.plain_text);
            let conflict_props = serde_json::json!({
                "variant": "warning",
                "icon": "⚠️",
                "conflictOf": winner.id,
                "sourceDeviceId": loser_device,
                "sourceHlc": loser.hlc,
                "sourceBlock": source,
            })
            .to_string();
            let conflict_content = serde_json::json!([
                { "type": "text", "text": conflict_plain }
            ])
            .to_string();

            let conflict_block = BlockRecord {
                id: conflict_block_id.clone(),
                page_id: winner.page_id.clone(),
                parent_id: loser.parent_id.clone(),
                order_key: conflict_order,
                block_type: "callout".to_string(),
                props_json: conflict_props,
                content_json: conflict_content,
                plain_text: conflict_plain,
                is_deleted: false,
                created_at: now,
                updated_at: now,
                hlc: conflict_hlc.clone(),
            };
            write_block_row(tx, &conflict_block, &conflict_hlc, now)?;

            let payload_json = serde_json::to_string(&conflict_block)?;
            insert_sync_op(
                tx,
                &conflict_hlc,
                hlc_clock.device_id(),
                "block",
                &conflict_block_id,
                "upsert",
                None,
                &payload_json,
                now,
            )?;

            conflict_info = Some(SyncConflictInfo {
                page_id: winner.page_id.clone(),
                block_id: winner.id.clone(),
                conflict_block_id,
                source_device_id: loser_device.to_string(),
                detected_at: now,
                summary,
            });

            return Ok(ApplyRemoteOpOutcome {
                applied: true,
                conflict: conflict_info,
                affected_page_id: Some(winner.page_id.clone()),
            });
        }

        // Non-conflicting update: apply only if remote HLC is newer (or local was deleted -> Edit-Wins)
        if !local_block.is_deleted && local_block.hlc >= op.hlc {
            return Ok(ApplyRemoteOpOutcome {
                applied: false,
                conflict: None,
                affected_page_id: None,
            });
        }
    }

    write_block_row(tx, &remote, &op.hlc, now)?;

    Ok(ApplyRemoteOpOutcome {
        applied: true,
        conflict: conflict_info,
        affected_page_id: Some(remote.page_id),
    })
}

// A block edit has its own sync operation. Preserve the page's metadata HLC
// and only advance the displayed modification time, even for out-of-order packs.
fn touch_synced_page(tx: &Transaction<'_>, page_id: &str, modified: i64) -> AppResult<()> {
    tx.execute(
        "UPDATE pages SET updated_at = ?1 WHERE id = ?2 AND updated_at < ?1",
        params![modified, page_id],
    )
    .map_err(map_sql_err)?;
    Ok(())
}

fn write_block_row(
    tx: &Transaction<'_>,
    block: &BlockRecord,
    hlc: &str,
    now: i64,
) -> AppResult<()> {
    tx.execute(
        r#"
        INSERT INTO blocks (
            id, page_id, parent_id, order_key, block_type,
            props_json, content_json, plain_text, is_deleted,
            created_at, updated_at, hlc
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
        ON CONFLICT(id) DO UPDATE SET
            page_id = excluded.page_id,
            parent_id = excluded.parent_id,
            order_key = excluded.order_key,
            block_type = excluded.block_type,
            props_json = excluded.props_json,
            content_json = excluded.content_json,
            plain_text = excluded.plain_text,
            is_deleted = excluded.is_deleted,
            updated_at = excluded.updated_at,
            hlc = excluded.hlc
        "#,
        params![
            block.id,
            block.page_id,
            block.parent_id,
            block.order_key,
            block.block_type,
            block.props_json,
            block.content_json,
            block.plain_text,
            i64::from(block.is_deleted),
            block.created_at,
            block.updated_at,
            hlc,
        ],
    )
    .map_err(map_sql_err)?;

    touch_synced_page(tx, &block.page_id, block.updated_at)?;
    if block.is_deleted {
        delete_fts_entry(tx, &block.id, ENTITY_BLOCK)?;
        tx.execute(
            "DELETE FROM block_links WHERE source_block_id = ?1",
            params![block.id],
        )
        .map_err(map_sql_err)?;
    } else {
        upsert_fts_entry(tx, &block.id, &block.page_id, ENTITY_BLOCK, &block.plain_text)?;
        rebuild_block_links(
            tx,
            &block.page_id,
            &block.id,
            &block.block_type,
            &block.props_json,
            &block.content_json,
            now,
        )?;
    }
    Ok(())
}

fn apply_remote_attachment_op(
    tx: &Transaction<'_>,
    op: &SyncOpRecord,
) -> AppResult<ApplyRemoteOpOutcome> {
    let existing_hlc: Option<String> = tx
        .query_row(
            "SELECT hlc FROM attachments WHERE id = ?1",
            params![op.entity_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_sql_err)?;

    if let Some(ref local_hlc) = existing_hlc {
        if local_hlc.as_str() >= op.hlc.as_str() {
            return Ok(ApplyRemoteOpOutcome {
                applied: false,
                conflict: None,
                affected_page_id: None,
            });
        }
    }

    let payload: Value = serde_json::from_str(&op.payload_json)?;
    if op.op_type == "delete" {
        tx.execute(
            "UPDATE attachments SET is_deleted = 1, hlc = ?1 WHERE id = ?2",
            params![op.hlc, op.entity_id],
        )
        .map_err(map_sql_err)?;
        delete_fts_entry(tx, &op.entity_id, ENTITY_ATTACHMENT_NAME)?;
        return Ok(ApplyRemoteOpOutcome {
            applied: true,
            conflict: None,
            affected_page_id: payload
                .get("page_id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
        });
    }

    let page_id = payload
        .get("page_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::InvalidInput("remote attachment missing page_id".into()))?;
    let block_id = payload.get("block_id").and_then(|v| v.as_str());
    let blob_id = payload
        .get("blob_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::InvalidInput("remote attachment missing blob_id".into()))?;
    let thumb_blob_id = payload.get("thumb_blob_id").and_then(|v| v.as_str());
    let original_name = payload
        .get("original_name")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mime_type = payload
        .get("mime_type")
        .and_then(|v| v.as_str())
        .unwrap_or("application/octet-stream");
    let size_bytes = payload
        .get("size_bytes")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let sha256_plain = payload
        .get("sha256_plain")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let meta_json = payload
        .get("meta_json")
        .and_then(|v| v.as_str())
        .unwrap_or("{}");
    let created_at = payload
        .get("created_at")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(now_ms);

    tx.execute(
        r#"
        INSERT INTO attachments (
            id, page_id, block_id, blob_id, thumb_blob_id,
            original_name, mime_type, size_bytes, sha256_plain,
            meta_json, is_deleted, created_at, hlc
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12)
        ON CONFLICT(id) DO UPDATE SET
            page_id = excluded.page_id,
            block_id = excluded.block_id,
            blob_id = excluded.blob_id,
            thumb_blob_id = excluded.thumb_blob_id,
            original_name = excluded.original_name,
            mime_type = excluded.mime_type,
            size_bytes = excluded.size_bytes,
            sha256_plain = excluded.sha256_plain,
            meta_json = excluded.meta_json,
            is_deleted = 0,
            hlc = excluded.hlc
        "#,
        params![
            op.entity_id,
            page_id,
            block_id,
            blob_id,
            thumb_blob_id,
            original_name,
            mime_type,
            size_bytes,
            sha256_plain,
            meta_json,
            created_at,
            op.hlc,
        ],
    )
    .map_err(map_sql_err)?;

    upsert_fts_entry(tx, &op.entity_id, page_id, ENTITY_ATTACHMENT_NAME, original_name)?;

    Ok(ApplyRemoteOpOutcome {
        applied: true,
        conflict: None,
        affected_page_id: Some(page_id.to_string()),
    })
}

fn apply_remote_tag_op(
    tx: &Transaction<'_>,
    op: &SyncOpRecord,
) -> AppResult<ApplyRemoteOpOutcome> {
    let existing_hlc: Option<String> = tx
        .query_row(
            "SELECT hlc FROM tags WHERE id = ?1",
            params![op.entity_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_sql_err)?;

    if let Some(ref local_hlc) = existing_hlc {
        if local_hlc.as_str() >= op.hlc.as_str() {
            return Ok(ApplyRemoteOpOutcome {
                applied: false,
                conflict: None,
                affected_page_id: None,
            });
        }
    }

    if op.op_type == "delete" {
        tx.execute("DELETE FROM page_tags WHERE tag_id = ?1", params![op.entity_id])
            .map_err(map_sql_err)?;
        tx.execute("DELETE FROM tags WHERE id = ?1", params![op.entity_id])
            .map_err(map_sql_err)?;
        return Ok(ApplyRemoteOpOutcome {
            applied: true,
            conflict: None,
            affected_page_id: None,
        });
    }

    let payload: Value = serde_json::from_str(&op.payload_json)?;
    let name = payload
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::InvalidInput("remote tag missing name".into()))?;
    let color = payload
        .get("color")
        .and_then(|v| v.as_str())
        .unwrap_or("gray");
    let created_at = payload
        .get("created_at")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(now_ms);

    tx.execute(
        r#"
        INSERT INTO tags (id, name, color, created_at, hlc)
        VALUES (?1, ?2, ?3, ?4, ?5)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            color = excluded.color,
            hlc = excluded.hlc
        "#,
        params![op.entity_id, name, color, created_at, op.hlc],
    )
    .map_err(map_sql_err)?;

    Ok(ApplyRemoteOpOutcome {
        applied: true,
        conflict: None,
        affected_page_id: None,
    })
}

fn apply_remote_kv_op(
    tx: &Transaction<'_>,
    op: &SyncOpRecord,
) -> AppResult<ApplyRemoteOpOutcome> {
    if op.entity_id.starts_with("local.") || op.entity_id.ends_with(".local") || op.hlc == "local" {
        return Ok(ApplyRemoteOpOutcome {
            applied: false, conflict: None, affected_page_id: None,
        });
    }
    let existing_hlc: Option<String> = tx
        .query_row(
            "SELECT hlc FROM workspace_kv WHERE key = ?1",
            params![op.entity_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_sql_err)?;

    if let Some(ref local_hlc) = existing_hlc {
        if local_hlc.as_str() >= op.hlc.as_str() {
            return Ok(ApplyRemoteOpOutcome {
                applied: false,
                conflict: None,
                affected_page_id: None,
            });
        }
    }

    let payload: Value = serde_json::from_str(&op.payload_json)?;
    let now = now_ms();

    // Handle synchronized page_tags updates encoded via kv key `page_tags:<page_id>`
    let tagged_page = op.entity_id.strip_prefix("page_tags:");
    if let Some(page_id) = tagged_page {
        if let Some(tag_ids) = payload.get("tag_ids").and_then(|v| v.as_array()) {
            tx.execute("DELETE FROM page_tags WHERE page_id = ?1", params![page_id])
                .map_err(map_sql_err)?;
            for tid in tag_ids.iter().filter_map(|v| v.as_str()) {
                tx.execute(
                    "INSERT OR IGNORE INTO page_tags (page_id, tag_id, created_at) VALUES (?1, ?2, ?3)",
                    params![page_id, tid, now],
                )
                .map_err(map_sql_err)?;
            }
        }
    }

    let value_json = payload
        .get("value_json")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| op.payload_json.clone());
    let updated_at = payload
        .get("updated_at")
        .and_then(|v| v.as_i64())
        .unwrap_or(now);

    tx.execute(
        r#"
        INSERT INTO workspace_kv (key, value_json, updated_at, hlc)
        VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(key) DO UPDATE SET
            value_json = excluded.value_json,
            updated_at = excluded.updated_at,
            hlc = excluded.hlc
        "#,
        params![op.entity_id, value_json, updated_at, op.hlc],
    )
    .map_err(map_sql_err)?;

    Ok(ApplyRemoteOpOutcome {
        applied: true,
        conflict: None,
        affected_page_id: tagged_page.map(str::to_owned),
    })
}
