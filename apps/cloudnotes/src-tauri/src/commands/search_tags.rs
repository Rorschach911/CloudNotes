use std::sync::Arc;

use cn_core::{
    AppResult, PageBlocksSyncedEvent, PageTreeChangedEvent, QuickCaptureInput, QuickCaptureResult,
    SearchHit, SearchQuery, TagItem, EVENT_PAGE_BLOCKS_SYNCED, EVENT_PAGE_TREE_CHANGED,
};
use tauri::{AppHandle, Emitter, State};

use crate::state::AppCoreService;

#[tauri::command]
pub fn update_canvas_position(
    core: State<'_, Arc<AppCoreService>>, workspace_id: String, page_id: String, x: u32, y: u32,
) -> AppResult<()> {
    core.update_canvas_position(&workspace_id, &page_id, x, y)
}

#[tauri::command]
pub fn library_index(
    core: State<'_, Arc<AppCoreService>>, workspace_id: String,
) -> AppResult<cn_core::LibraryIndex> {
    core.library_index(&workspace_id)
}

#[tauri::command]
pub fn search_history(
    core: State<'_, Arc<AppCoreService>>, workspace_id: String, term: Option<String>,
) -> AppResult<Vec<String>> {
    core.search_history(&workspace_id, term.as_deref())
}

#[tauri::command]
pub fn delete_tag(
    core: State<'_, Arc<AppCoreService>>, workspace_id: String, tag_id: String,
) -> AppResult<()> {
    core.delete_tag(&workspace_id, &tag_id)
}

#[tauri::command]
pub fn search_workspace(
    core: State<'_, Arc<AppCoreService>>,
    query: SearchQuery,
) -> AppResult<Vec<SearchHit>> {
    core.search_workspace(query)
}

#[tauri::command]
pub fn list_tags(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<Vec<TagItem>> {
    core.list_tags(&workspace_id)
}

#[tauri::command]
pub fn upsert_tag(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    id: Option<String>,
    name: String,
    color: String,
) -> AppResult<TagItem> {
    core.upsert_tag(&workspace_id, id.as_deref(), &name, &color)
}

#[tauri::command]
pub fn list_page_tags(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<std::collections::BTreeMap<String, Vec<TagItem>>> {
    core.list_page_tags(&workspace_id)
}

#[tauri::command]
pub fn change_page_tag(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
    tag_id: String,
    assigned: bool,
) -> AppResult<Vec<TagItem>> {
    core.change_page_tag(&workspace_id, &page_id, &tag_id, assigned)
}

#[tauri::command]
pub fn set_page_tags(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
    tag_ids: Vec<String>,
) -> AppResult<Vec<TagItem>> {
    core.set_page_tags(&workspace_id, &page_id, &tag_ids)
}

#[tauri::command]
pub fn quick_capture_append(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: QuickCaptureInput,
) -> AppResult<QuickCaptureResult> {
    let ws_hint = input
        .workspace_id
        .clone()
        .or_else(|| core.get_security_status().active_workspace_id);
    let result = core.quick_capture_append(input)?;

    if !result.queued_blind {
        if let (Some(ws), Some(pid)) = (ws_hint, result.page_id.clone()) {
            let _ = app.emit(
                EVENT_PAGE_TREE_CHANGED,
                PageTreeChangedEvent {
                    workspace_id: ws.clone(),
                    affected_page_ids: vec![pid.clone()],
                },
            );
            let _ = app.emit(
                EVENT_PAGE_BLOCKS_SYNCED,
                PageBlocksSyncedEvent {
                    workspace_id: ws,
                    page_id: pid,
                    hlc: core.hlc_clock().tick(),
                    updated_block_ids: result.block_id.iter().cloned().collect(),
                    source: "quick_capture".to_string(),
                },
            );
        }
    }

    Ok(result)
}
