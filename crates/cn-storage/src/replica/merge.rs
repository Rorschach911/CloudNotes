use super::*;
use crate::pages::load_page_meta_in_conn;
use cn_core::{BlockRecord, PageMeta};

fn require(ok: bool) -> AppResult<()> {
    if ok {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn field<'a>(v: &'a Value, key: &str) -> AppResult<&'a str> {
    v[key].as_str().ok_or_else(invalid)
}

fn owner(tx: &Transaction<'_>, table: &str, column: &str, id: &str) -> AppResult<Option<String>> {
    tx.prepare_cached(&format!("SELECT {column} FROM {table} WHERE id=?1"))
        .sql()?
        .query_row([id], |r| r.get(0))
        .optional()
        .sql()
        .map(Option::flatten)
}

fn require_page(tx: &Transaction<'_>, id: &str) -> AppResult<()> {
    require(valid_id(id))?;
    if !page_visible(tx, id)? {
        return Err(AppError::InvalidInput(
            "文档已锁定或不可访问，待同步的修改仍保留在此设备。".into(),
        ));
    }
    Ok(())
}

fn reject_cycle(tx: &Transaction<'_>, table: &str, id: &str, parent: &str) -> AppResult<()> {
    let cycle: bool = tx
        .prepare_cached(&format!(
            "WITH RECURSIVE ancestors(id) AS (
        SELECT ?1 UNION SELECT t.parent_id FROM {table} t JOIN ancestors ON t.id=ancestors.id
    ) SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=?2)"
        ))
        .sql()?
        .query_row(params![parent, id], |r| r.get(0))
        .sql()?;
    require(!cycle)
}

fn validate_kv(tx: &Transaction<'_>, op: &SyncOpRecord, payload: &Value) -> AppResult<()> {
    let key = &op.entity_id;
    require(public_key(key) && op.op_type == "upsert")?;
    if let Some(page) = kv_page(key) {
        require_page(tx, page)?;
    }
    if key.starts_with("page_tags:") {
        require(payload["page_id"].as_str() == kv_page(key))?;
        for tag in payload["tag_ids"].as_array().ok_or_else(invalid)? {
            require(tag.as_str().is_some_and(valid_id))?;
        }
        return Ok(());
    }
    require(payload["key"] == *key)?;
    let raw = field(payload, "value_json")?;
    match key.as_str() {
        "workspace.profile" => {
            let _: crate::WorkspaceProfile = serde_json::from_str(raw)?;
        }
        "workbench.preferences.v1" => {
            let _: cn_core::WorkbenchPreferences = serde_json::from_str(raw)?;
        }
        _ => {
            let (x, y): (u32, u32) = serde_json::from_str(raw)?;
            require(x <= 100_000 && y <= 100_000)?;
        }
    }
    Ok(())
}

fn validate_database(tx: &Transaction<'_>, op: &SyncOpRecord, v: &Value) -> AppResult<()> {
    let id = &op.entity_id;
    let (table, _) = feed::table(&op.entity_type)?;
    if op.entity_type == "database" {
        let page = v["page_id"].as_str();
        if let Some(page) = page {
            require_page(tx, page)?;
        }
        if owner(tx, table, "hlc", id)?.is_some() {
            require(owner(tx, table, "page_id", id)?.as_deref() == page)?;
        }
        require(
            v["next_auto_id"]
                .as_i64()
                .is_some_and(|n| (0..i64::MAX).contains(&n)),
        )?;
        return Ok(());
    }
    let db = field(v, "database_id")?;
    require(valid_id(db) && owner(tx, "databases", "hlc", db)?.is_some())?;
    if let Some(page) = owner(tx, "databases", "page_id", db)? {
        require_page(tx, &page)?;
    }
    if let Some(current) = owner(tx, table, "database_id", id)? {
        require(current == db)?;
    }
    if op.entity_type == "database_row" {
        let page = field(v, "page_id")?;
        require_page(tx, page)?;
        require(
            v["auto_id"]
                .as_i64()
                .is_some_and(|n| (0..i64::MAX).contains(&n)),
        )?;
        let clocks = field(v, "cell_hlcs")?;
        let values = field(v, "values_json")?;
        let _: serde_json::Map<String, Value> = serde_json::from_str(values)?;
        crate::databases::validate_cell_versions(clocks)?;
    } else if op.entity_type == "database_field" {
        let was_primary: Option<bool> = tx
            .query_row(
                "SELECT is_primary FROM database_fields WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .sql()?;
        if let Some(primary) = was_primary {
            require(v["is_primary"] == primary)?;
        }
    }
    Ok(())
}

fn warning(
    tx: &Transaction<'_>,
    clock: &HlcClock,
    op: &SyncOpRecord,
    page: &str,
    message: &str,
) -> AppResult<()> {
    let hlc = clock.tick();
    let now = now_ms();
    let block = BlockRecord {
        id: new_id(),
        page_id: page.to_string(),
        parent_id: None,
        order_key: "V".into(),
        block_type: "callout".into(),
        plain_text: message.into(),
        props_json: json!({"variant":"warning","icon":"⚠️","conflictOf":op.entity_id,
            "sourceDeviceId":op.device_id,"sourceHlc":op.hlc})
        .to_string(),
        content_json: json!([{"type":"text","text":message}]).to_string(),
        created_at: now,
        updated_at: now,
        is_deleted: false,
        hlc: hlc.clone(),
    };
    let alert = SyncOpRecord {
        entity_id: block.id.clone(),
        entity_type: "block".into(),
        device_id: clock.device_id().into(),
        hlc,
        op_type: "upsert".into(),
        base_hlc: None,
        payload_json: serde_json::to_string(&block)?,
        op_id: new_id(),
        is_pushed: true,
        created_at: now,
    };
    apply_remote_op_in_tx(tx, &alert, clock)?;
    Ok(())
}

// The winning server record must be returned even when an incoming change
// loses and therefore does not cause a write trigger of its own.
fn refresh(tx: &Transaction<'_>, op: &SyncOpRecord) -> AppResult<()> {
    tx.execute(
        "INSERT OR REPLACE INTO replica_feed(kind,id) VALUES(?1,?2)",
        params![op.entity_type, op.entity_id],
    )
    .sql()?;
    Ok(())
}

// A purged page is not the same as a hidden page or an invalid reference.
// Recover ONLY unsent changes under a fresh document ID. The original page,
// history and unmodified blocks must remain permanently deleted.
fn purged(tx: &Transaction<'_>, page: &str) -> AppResult<bool> {
    tx.prepare_cached(
        "SELECT NOT EXISTS(SELECT 1 FROM pages WHERE id=?1)
        AND EXISTS(SELECT 1 FROM replica_feed WHERE kind='page' AND id=?1)",
    )
    .sql()?
    .query_row([page], |r| r.get(0))
    .sql()
}

fn recovery(
    tx: &Transaction<'_>,
    clock: &HlcClock,
    op: &SyncOpRecord,
    source: &str,
) -> AppResult<String> {
    let prior: Option<String> = tx
        .query_row(
            "SELECT r.page_id FROM replica_recovery r JOIN pages p ON p.id=r.page_id
         WHERE r.source=?1 AND p.is_deleted=0",
            [source],
            |r| r.get(0),
        )
        .optional()
        .sql()?;
    if let Some(page) = prior {
        require_page(tx, &page)?;
        return Ok(page);
    }
    let page = VaultDb::create_page_in_tx(
        tx,
        &cn_core::CreatePageInput {
            workspace_id: String::new(),
            parent_id: None,
            after_page_id: None,
            node_type: cn_core::NodeType::Document,
            title: "离线编辑恢复副本".into(),
            icon: Some("⚠️".into()),
            template_id: None,
            is_template: None,
        },
        clock,
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO replica_recovery VALUES(?1,?2)",
        params![source, page.id],
    )
    .sql()?;
    warning(
        tx,
        clock,
        op,
        &page.id,
        "原始文档已被永久删除，这里仅保留尚未同步的修改。",
    )?;
    Ok(page.id)
}

pub(super) fn upload(
    tx: &Transaction<'_>,
    incoming: &SyncOpRecord,
    after: i64,
    head: i64,
    clock: &HlcClock,
) -> AppResult<usize> {
    let mut op = incoming.clone();
    let id = &op.entity_id;
    let stamp = HlcTimestamp::parse(&op.hlc).ok_or_else(invalid)?;
    require(
        valid_id(id)
            && valid_id(&op.op_id)
            && matches!(op.op_type.as_str(), "upsert" | "delete")
            && stamp.physical_ms <= (now_ms() + 86_400_000) as u64
            && HlcTimestamp::new(stamp.physical_ms, stamp.counter, &op.device_id).to_wire()
                == op.hlc
            && stamp.device_id == op.device_id,
    )?;
    let mut data: Value = serde_json::from_str(&op.payload_json)?;
    let deleting = op.op_type == "delete";
    let kind = op.entity_type.as_str();
    require(
        data.is_object() && data.get("purged").is_none() && (kind == "kv" || data["id"] == *id),
    )?;
    if let Some(version) = data.get("hlc") {
        require(version == &op.hlc)?;
    }
    let mut conflicts = 0;
    let mut restore_row = None;
    match kind {
        "page" => {
            let existing = match load_page_meta_in_conn(tx, id) {
                Ok(page) => {
                    require_page(tx, id)?;
                    Some(page)
                }
                Err(AppError::NotFound(_)) => None,
                Err(e) => return Err(e),
            };
            if deleting {
                let Some(local) = existing else {
                    refresh(tx, &op)?;
                    return Ok(0);
                };
                if local.is_deleted {
                    refresh(tx, &op)?;
                    return Ok(0);
                }
                // Metadata HLC does not change on a block edit. Check the
                // server feed at the start of this exchange as well.
                let edited: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM replica_feed f JOIN blocks b ON b.id=f.id
                       WHERE f.kind='block' AND b.page_id=?1 AND f.seq>?2 AND f.seq<=?3
                         AND b.is_deleted=0 AND substr(b.hlc,19)<>?4)",
                        params![id, after, head, op.device_id],
                        |r| r.get(0),
                    )
                    .sql()?;
                if edited || op.base_hlc.as_ref() != Some(&local.hlc) {
                    crate::databases::sync::set_page_deleted(
                        tx,
                        id,
                        false,
                        now_ms(),
                        &clock.tick(),
                        clock.device_id(),
                    )?;
                    warning(
                        tx,
                        clock,
                        &op,
                        id,
                        "另一台设备已编辑此文档，已取消并发删除。",
                    )?;
                    refresh(tx, &op)?;
                    return Ok(1);
                }
                // Start retention on the server. A client clock must never
                // shorten the user's thirty-day recovery window.
                op.payload_json = json!({"id":id,"deleted_at":now_ms()}).to_string();
            } else {
                let remote: PageMeta = serde_json::from_value(data)?;
                require(
                    !remote.is_node_locked
                        && remote.node_lock_meta_json.is_none()
                        && !remote.is_deleted
                        && remote.deleted_at.is_none()
                        && !remote.order_key.is_empty(),
                )?;
                if existing.is_none() && purged(tx, id)? {
                    require(op.base_hlc.is_some())?;
                    let page = recovery(tx, clock, &op, id)?;
                    warning(
                        tx,
                        clock,
                        &op,
                        &page,
                        &format!("离线修改的标题为「{}」", remote.title),
                    )?;
                    return Ok(1);
                }
                if let Some(parent) = &remote.parent_id {
                    if purged(tx, parent)? {
                        let mut moved = remote.clone();
                        moved.parent_id = None;
                        op.payload_json = serde_json::to_string(&moved)?;
                    } else {
                        require_page(tx, parent)?;
                        reject_cycle(tx, "pages", id, parent)?;
                    }
                }
                if let Some(local) = existing {
                    require(local.node_type == remote.node_type)?;
                    if !local.is_deleted
                        && op.base_hlc.as_ref() != Some(&local.hlc)
                        && local.title != remote.title
                    {
                        let other = if op.hlc > local.hlc {
                            local.title
                        } else {
                            remote.title
                        };
                        warning(
                            tx,
                            clock,
                            &op,
                            id,
                            &format!("并发编辑的另一标题为「{other}」"),
                        )?;
                        conflicts += 1;
                    }
                } else {
                    require(op.base_hlc.is_none())?;
                }
            }
        }
        "block" | "attachment" => {
            let source = field(&data, "page_id")?;
            if purged(tx, source)? {
                if deleting {
                    return Ok(0);
                }
                let target = recovery(tx, clock, &op, source)?;
                data["page_id"] = json!(target);
                if kind == "block" {
                    data["parent_id"] = Value::Null;
                }
                op.payload_json = data.to_string();
                conflicts += 1;
            }
            let page = field(&data, "page_id")?;
            require_page(tx, page)?;
            let (table, _) = feed::table(kind)?;
            if let Some(prior) = owner(tx, table, "page_id", id)? {
                require(prior == page)?;
            }
            if !deleting {
                let meta = load_page_meta_in_conn(tx, page)?;
                if meta.is_deleted {
                    // Retain a live edited page and expose the concurrent
                    // deletion. A deleted ancestor must not hide the edit.
                    tx.execute(
                        "UPDATE pages SET is_deleted=0,deleted_at=NULL,parent_id=NULL,
                       updated_at=?2,hlc=?3 WHERE id=?1",
                        params![page, now_ms(), clock.tick()],
                    )
                    .sql()?;
                    crate::databases::sync::set_page_deleted(
                        tx,
                        page,
                        false,
                        now_ms(),
                        &clock.tick(),
                        clock.device_id(),
                    )?;
                    warning(
                        tx,
                        clock,
                        &op,
                        page,
                        "其他设备已将文档移入回收站，现已恢复以保留离线编辑。",
                    )?;
                    conflicts += 1;
                }
            }
            if kind == "block" {
                if !deleting {
                    let block: BlockRecord = serde_json::from_value(data.clone())?;
                    require(
                        !block.is_deleted
                            && !block.order_key.is_empty()
                            && !block.block_type.is_empty(),
                    )?;
                    if let Some(parent) = &block.parent_id {
                        reject_cycle(tx, "blocks", id, parent)?;
                        if let Some(parent_page) = owner(tx, "blocks", "page_id", parent)? {
                            require(parent_page == page)?;
                        }
                    }
                }
                crate::snapshots::auto_snapshot_if_due(tx, page, now_ms())?;
                if let Some(local) = crate::blocks::load_block_by_id(tx, id)? {
                    if local.is_deleted != deleting && op.base_hlc.as_ref() != Some(&local.hlc) {
                        warning(
                            tx,
                            clock,
                            &op,
                            page,
                            "此段落在不同设备上被编辑和删除，已保留编辑内容。",
                        )?;
                        conflicts += 1;
                    }
                }
            } else if !deleting {
                crate::validate_blob_id(field(&data, "blob_id")?)?;
                if let Some(thumb) = data["thumb_blob_id"].as_str() {
                    crate::validate_blob_id(thumb)?;
                }
                if let Some(block) = data["block_id"].as_str() {
                    if let Some(owner) = owner(tx, "blocks", "page_id", block)? {
                        require(owner == page)?;
                    }
                }
            }
        }
        "tag" => {
            if !deleting {
                let name = field(&data, "name")?;
                require(!name.trim().is_empty())?;
                let duplicate: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM tags WHERE name=?1 AND id<>?2)",
                        params![name, id],
                        |r| r.get(0),
                    )
                    .sql()?;
                if duplicate {
                    data["name"] = json!(format!("{name} ({id})"));
                    op.payload_json = data.to_string();
                }
            }
        }
        "kv" => {
            if let Some(page) = kv_page(id) {
                if purged(tx, page)? {
                    return Ok(0);
                }
            }
            validate_kv(tx, &op, &data)?;
        }
        "database" | "database_field" | "database_view" | "database_row" => {
            let host = if kind == "database" {
                None
            } else {
                owner(tx, "databases", "page_id", field(&data, "database_id")?)?
            };
            for page in [data["page_id"].as_str(), host.as_deref()]
                .into_iter()
                .flatten()
            {
                if purged(tx, page)? {
                    if deleting {
                        return Ok(0);
                    }
                    let target = recovery(tx, clock, &op, page)?;
                    let value = data["values_json"].as_str().unwrap_or(&op.payload_json);
                    warning(
                        tx,
                        clock,
                        &op,
                        &target,
                        &format!("已删除多维表的离线编辑：{value}"),
                    )?;
                    return Ok(1);
                }
            }
            validate_database(tx, &op, &data)?;
            if kind == "database_row" {
                let prior: Option<(String, bool, String)> = tx
                    .query_row(
                        "SELECT hlc,is_deleted,page_id FROM database_rows WHERE id=?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .sql()?;
                if let Some((hlc, deleted, page)) = prior {
                    // Merge cells normally, then make the record and its page visible
                    // together if an unobserved edit raced a soft delete.
                    if deleted != deleting && op.base_hlc.as_ref() != Some(&hlc) {
                        restore_row = Some(page);
                    }
                }
            }
        }
        _ => return Err(invalid()),
    }
    let result = apply_remote_op_in_tx(tx, &op, clock)?;
    if let Some(page) = restore_row {
        let hlc = clock.tick();
        tx.execute(
            "UPDATE database_rows SET is_deleted=0,hlc=?1 WHERE id=?2",
            params![hlc, id],
        )
        .sql()?;
        tx.execute(
            "UPDATE pages SET is_deleted=0,deleted_at=NULL,hlc=?1 WHERE id=?2",
            params![hlc, page],
        )
        .sql()?;
        warning(
            tx,
            clock,
            &op,
            &page,
            "多维表记录被同时编辑和删除，已保留编辑后的记录。",
        )?;
        conflicts += 1;
    }
    if !result.applied || result.conflict.is_some() {
        refresh(tx, &op)?;
    }
    Ok(conflicts + usize::from(result.conflict.is_some()))
}
