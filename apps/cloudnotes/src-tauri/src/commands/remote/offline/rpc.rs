//! Small allowlist over a single ready replica. Account/security, cross-vault
//! actions, permanent deletion and arbitrary file paths are never accepted here.
use super::{files, Cache, Space};
use cn_core::{AppError, AppResult, SearchQuery};
use cn_service::AppCoreService;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

fn invalid() -> AppError {
    AppError::InvalidInput("离线请求参数不正确。".into())
}

fn decode<T: DeserializeOwned>(value: &Value) -> AppResult<T> {
    T::deserialize(value).map_err(|_| invalid())
}

pub(super) fn dispatch(cache: &Cache, cmd: &str, args: Value) -> AppResult<Value> {
    if !args.is_object() {
        return Err(invalid());
    }
    if cmd == "list_workspaces" {
        return Ok(json!(cache.vault.lock().details.workspaces));
    }
    if cmd == "search_workspace" {
        let query: SearchQuery = decode(&args["query"])?;
        let details = &cache.vault.lock().details;
        let targets = query.workspace_ids.as_ref().filter(|ids| !ids.is_empty());
        let mut hits = vec![];
        for id in &details.ready {
            if targets.map_or_else(
                || {
                    details
                        .security
                        .active_workspace_id
                        .as_ref()
                        .is_some_and(|active| active != id)
                },
                |ids| !ids.contains(id),
            ) {
                continue;
            }
            if let Some(space) = cache.spaces.read().get(id) {
                hits.extend(space.db.search(&query, &Default::default())?);
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        hits.truncate(query.limit.unwrap_or(30).clamp(1, 200) as usize);
        return Ok(json!(hits));
    }
    let input_id = args["input"]["workspace_id"].as_str();
    let top_id = args["workspaceId"].as_str();
    if top_id.is_some() && input_id.is_some() && top_id != input_id {
        return Err(invalid());
    }
    let ws = top_id
        .or(input_id)
        .map(str::to_owned)
        .or_else(|| {
            (cmd == "quick_capture_append")
                .then(|| {
                    cache
                        .vault
                        .lock()
                        .details
                        .security
                        .active_workspace_id
                        .clone()
                })
                .flatten()
        })
        .ok_or_else(invalid)?;
    let space = cache.ready(&ws)?;
    if cmd == "switch_workspace" {
        let mut vault = cache.vault.lock();
        let summary = vault
            .details
            .workspaces
            .iter()
            .find(|w| w.id == ws)
            .ok_or_else(invalid)?
            .clone();
        vault.details.security.active_workspace_id = Some(ws);
        super::vault::mask_private(&mut vault.details.workspaces);
        vault.save()?;
        return Ok(json!(summary));
    }
    content(&space, cmd, args)
}

fn content(space: &Space, cmd: &str, args: Value) -> AppResult<Value> {
    let db = &space.db;
    let clock = &*space.clock;
    let field = |k: &str| args[k].as_str().ok_or_else(invalid);
    let page = || field("pageId");
    let database = || field("databaseId");
    let input = &args["input"];
    Ok(match cmd {
        "get_page_tree" => json!(db.get_page_tree()?),
        "list_trash" => json!(db.list_trash()?),
        "create_page" => json!(db.create_page(&decode(input)?, clock)?),
        "move_page" => json!(db.move_page(&decode(input)?, clock)?),
        "update_page_meta" => {
            let update: cn_core::UpdatePageMetaInput = decode(input)?;
            if update.is_node_locked.is_some() || update.node_lock_meta_json.is_some() {
                return Err(AppError::InvalidInput("请联网后修改页面保护设置。".into()));
            }
            json!(db.update_page_meta(&update, clock)?)
        }
        "trash_page" => json!(db.trash_page(page()?, clock)?),
        "restore_page" => json!(db.restore_page(page()?, clock)?),
        "get_folder_items" => json!(db.get_folder_items(field("folderId")?)?),
        "workspace_overview" => json!(db.workspace_overview()?),
        "record_page_visit" => json!(db.record_page_visit(page()?, clock)?),
        "update_workbench_preferences" => {
            json!(db.update_workbench_preferences(&decode(&args["prefs"])?, clock)?)
        }
        "create_template_note" => json!(db.create_template_note(
            decode(&args["template"])?,
            field("date")?,
            decode(&args["automatic"])?,
            clock
        )?),
        "get_page_blocks" => json!(db.get_page_blocks(page()?)?),
        "apply_checked_block_mutations" => {
            json!(db.apply_checked_block_mutations(&decode(input)?, clock)?)
        }
        "apply_block_mutations" => {
            let request: cn_core::ApplyBlockMutationsInput = decode(input)?;
            json!(db.apply_checked_block_mutations(&request.into(), clock)?)
        }
        "quick_capture_append" => {
            let request: cn_core::QuickCaptureInput = decode(input)?;
            if request.text.trim().is_empty() {
                return Err(invalid());
            }
            let (page, block) =
                AppCoreService::append_capture(db, clock, request.target, request.text.trim())?;
            json!({"queued_blind":false,"page_id":page,"block_id":block})
        }
        "draft_cache_key" => json!(db.draft_cache_key()?),
        "get_page_draft" => json!(db.get_page_draft(page()?, field("clientId")?)?),
        "save_page_draft" => {
            json!(db.save_page_draft(page()?, field("clientId")?, &decode(&args["draft"])?)?)
        }
        "delete_page_draft" => {
            json!(db.delete_page_draft(page()?, field("clientId")?, field("id")?)?)
        }
        "get_snapshot_blocks" => json!(db.get_snapshot_blocks(page()?, field("snapshotId")?)?),
        "create_snapshot_copy" => json!(db.copy_snapshot(page()?, field("snapshotId")?, clock)?),
        "get_backlinks" => {
            json!(db.get_backlinks(field("targetPageId")?, args["targetBlockId"].as_str())?)
        }
        "get_block_preview" => json!(db.get_block_preview(field("targetBlockId")?)?),
        "list_sync_conflicts" => json!(db.list_sync_conflicts()?),
        "list_page_snapshots" => json!(db.list_page_snapshots(page()?)?),
        "create_page_snapshot" => {
            json!(db.queue_replica_snapshot(page()?, args["reason"].as_str().unwrap_or("manual"))?)
        }
        "restore_page_snapshot" => json!(db.restore_checked_page_snapshot(
            page()?,
            field("snapshotId")?,
            &decode(&args["expectedHlcs"])?,
            clock
        )?),
        "ingest_attachment_bytes" => files::ingest(space, args)?,
        "list_page_attachments" => json!(db.list_page_attachments(page()?)?),
        "get_attachment" => json!(db.get_attachment(field("attachmentId")?)?),
        "delete_attachment" => json!(db.delete_attachment(field("attachmentId")?, clock)?),
        "library_index" => json!(db.library_index()?),
        "update_canvas_position" => {
            let (x, y): (u32, u32) = (decode(&args["x"])?, decode(&args["y"])?);
            let meta = db.get_page_meta(page()?)?;
            if meta.is_deleted || meta.is_node_locked || x > 100_000 || y > 100_000 {
                return Err(invalid());
            }
            db.set_kv(
                &format!("canvas.{}", meta.id),
                &serde_json::to_string(&(x, y))?,
                clock,
            )?;
            Value::Null
        }
        "search_history" => json!(db.search_history(args["term"].as_str())?),
        "list_tags" => json!(db.list_tags()?),
        "delete_tag" => json!(db.delete_tag(field("tagId")?, clock)?),
        "upsert_tag" => {
            json!(db.upsert_tag(args["id"].as_str(), field("name")?, field("color")?, clock)?)
        }
        "list_page_tags" => json!(db.list_page_tags()?),
        "change_page_tag" => json!(db.change_page_tag(
            page()?,
            field("tagId")?,
            decode(&args["assigned"])?,
            clock
        )?),
        "set_page_tags" => {
            json!(db.set_page_tags(page()?, &decode::<Vec<String>>(&args["tagIds"])?, clock)?)
        }
        "list_databases" => json!(db.list_databases()?),
        "get_database" => json!(db.get_database(database()?)?),
        "get_database_by_page_id" => json!(db.get_database_by_page_id(page()?)?),
        "get_row_database_context" => json!(db.get_row_database_context(page()?)?),
        "create_database" => json!(db.create_database(&decode(input)?, clock)?),
        "update_database" => json!(db.update_database(&decode(input)?, clock)?),
        "create_database_field" => json!(db.create_database_field(&decode(input)?, clock)?),
        "update_database_field" => json!(db.update_database_field(&decode(input)?, clock)?),
        "delete_database_field" => {
            json!(db.delete_database_field(database()?, field("fieldId")?, clock)?)
        }
        "create_database_view" => json!(db.create_database_view(&decode(input)?, clock)?),
        "update_database_view" => json!(db.update_database_view(&decode(input)?, clock)?),
        "delete_database_view" => {
            json!(db.delete_database_view(database()?, field("viewId")?, clock)?)
        }
        "create_database_row" => json!(db.create_database_row(&decode(input)?, clock)?),
        "update_database_row" => json!(db.update_database_row(&decode(input)?, clock)?),
        "delete_database_row" => {
            json!(db.delete_database_row(database()?, field("rowId")?, clock)?)
        }
        _ => return Err(AppError::InvalidInput("此操作需要联网。".into())),
    })
}
