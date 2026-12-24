use std::sync::Arc;

use cn_core::{
    AppResult, CreatePageInput, FolderItemsResponse, MovePageInput, PageMeta, PageNode,
    PageTreeChangedEvent, UpdatePageMetaInput, EVENT_PAGE_TREE_CHANGED,
};
use tauri::{AppHandle, Emitter, State};

use crate::state::AppCoreService;

#[tauri::command]
pub fn get_page_tree(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<Vec<PageNode>> {
    core.get_page_tree(&workspace_id)
}

#[tauri::command]
pub fn list_trash(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<Vec<PageNode>> {
    core.list_trash(&workspace_id)
}

#[tauri::command]
pub fn create_page(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: CreatePageInput,
) -> AppResult<PageMeta> {
    let ws = input.workspace_id.clone();
    let meta = core.create_page(input)?;
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id: ws,
            affected_page_ids: vec![meta.id.clone()],
        },
    );
    Ok(meta)
}

#[tauri::command]
pub fn move_page(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: MovePageInput,
) -> AppResult<PageMeta> {
    let ws = input.workspace_id.clone();
    let meta = core.move_page(input)?;
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id: ws,
            affected_page_ids: vec![meta.id.clone()],
        },
    );
    Ok(meta)
}

#[tauri::command]
pub fn update_page_meta(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: UpdatePageMetaInput,
) -> AppResult<PageMeta> {
    let ws = input.workspace_id.clone();
    let meta = core.update_page_meta(input)?;
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id: ws,
            affected_page_ids: vec![meta.id.clone()],
        },
    );
    Ok(meta)
}

#[tauri::command]
pub fn trash_page(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
) -> AppResult<Vec<String>> {
    let ids = core.trash_page(&workspace_id, &page_id)?;
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id,
            affected_page_ids: ids.clone(),
        },
    );
    Ok(ids)
}

#[tauri::command]
pub fn restore_page(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
) -> AppResult<Vec<String>> {
    let ids = core.restore_page(&workspace_id, &page_id)?;
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id,
            affected_page_ids: ids.clone(),
        },
    );
    Ok(ids)
}

#[tauri::command]
pub fn purge_trash(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_ids: Option<Vec<String>>,
) -> AppResult<u32> {
    let affected = page_ids.clone().unwrap_or_default();
    let count = core.purge_trash(&workspace_id, page_ids)?;
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id,
            affected_page_ids: affected,
        },
    );
    Ok(count)
}

#[tauri::command]
pub fn get_folder_items(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    folder_id: String,
) -> AppResult<FolderItemsResponse> {
    core.get_folder_items(&workspace_id, &folder_id)
}
