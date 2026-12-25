use std::sync::Arc;

use cn_core::{
    AppResult, CreateDatabaseFieldInput, CreateDatabaseInput, CreateDatabaseRowInput,
    CreateDatabaseViewInput, DatabaseFieldDef, DatabaseFullData, DatabaseMeta, DatabaseRowItem,
    DatabaseViewDef, PageTreeChangedEvent, RowDatabaseContext, UpdateDatabaseFieldInput,
    UpdateDatabaseInput, UpdateDatabaseRowInput, UpdateDatabaseViewInput, EVENT_PAGE_TREE_CHANGED,
};
use tauri::{AppHandle, Emitter, State};

use crate::state::AppCoreService;

#[tauri::command]
pub fn list_databases(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<Vec<DatabaseMeta>> {
    core.list_databases(&workspace_id)
}

#[tauri::command]
pub fn get_database(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    database_id: String,
) -> AppResult<DatabaseFullData> {
    core.get_database(&workspace_id, &database_id)
}

#[tauri::command]
pub fn get_database_by_page_id(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
) -> AppResult<Option<DatabaseFullData>> {
    core.get_database_by_page_id(&workspace_id, &page_id)
}

#[tauri::command]
pub fn get_row_database_context(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
) -> AppResult<Option<RowDatabaseContext>> {
    core.get_row_database_context(&workspace_id, &page_id)
}

#[tauri::command]
pub fn create_database(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: CreateDatabaseInput,
) -> AppResult<DatabaseFullData> {
    let ws = input.workspace_id.clone();
    let full = core.create_database(input)?;
    if let Some(pid) = &full.database.page_id {
        let _ = app.emit(
            EVENT_PAGE_TREE_CHANGED,
            PageTreeChangedEvent {
                workspace_id: ws,
                affected_page_ids: vec![pid.clone()],
            },
        );
    }
    Ok(full)
}

#[tauri::command]
pub fn update_database(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: UpdateDatabaseInput,
) -> AppResult<DatabaseMeta> {
    let ws = input.workspace_id.clone();
    let meta = core.update_database(input)?;
    if let Some(pid) = &meta.page_id {
        let _ = app.emit(
            EVENT_PAGE_TREE_CHANGED,
            PageTreeChangedEvent {
                workspace_id: ws,
                affected_page_ids: vec![pid.clone()],
            },
        );
    }
    Ok(meta)
}

#[tauri::command]
pub fn create_database_field(
    core: State<'_, Arc<AppCoreService>>,
    input: CreateDatabaseFieldInput,
) -> AppResult<DatabaseFieldDef> {
    core.create_database_field(input)
}

#[tauri::command]
pub fn update_database_field(
    core: State<'_, Arc<AppCoreService>>,
    input: UpdateDatabaseFieldInput,
) -> AppResult<DatabaseFieldDef> {
    core.update_database_field(input)
}

#[tauri::command]
pub fn delete_database_field(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    database_id: String,
    field_id: String,
) -> AppResult<()> {
    core.delete_database_field(&workspace_id, &database_id, &field_id)
}

#[tauri::command]
pub fn create_database_view(
    core: State<'_, Arc<AppCoreService>>,
    input: CreateDatabaseViewInput,
) -> AppResult<DatabaseViewDef> {
    core.create_database_view(input)
}

#[tauri::command]
pub fn update_database_view(
    core: State<'_, Arc<AppCoreService>>,
    input: UpdateDatabaseViewInput,
) -> AppResult<DatabaseViewDef> {
    core.update_database_view(input)
}

#[tauri::command]
pub fn delete_database_view(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    database_id: String,
    view_id: String,
) -> AppResult<()> {
    core.delete_database_view(&workspace_id, &database_id, &view_id)
}

#[tauri::command]
pub fn create_database_row(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: CreateDatabaseRowInput,
) -> AppResult<DatabaseRowItem> {
    let ws = input.workspace_id.clone();
    let row = core.create_database_row(input)?;
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id: ws,
            affected_page_ids: vec![row.page_id.clone()],
        },
    );
    Ok(row)
}

#[tauri::command]
pub fn update_database_row(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: UpdateDatabaseRowInput,
) -> AppResult<DatabaseRowItem> {
    let ws = input.workspace_id.clone();
    let row = core.update_database_row(input)?;
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id: ws,
            affected_page_ids: vec![row.page_id.clone()],
        },
    );
    Ok(row)
}

#[tauri::command]
pub fn delete_database_row(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    database_id: String,
    row_id: String,
) -> AppResult<()> {
    core.delete_database_row(&workspace_id, &database_id, &row_id)?;
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id,
            affected_page_ids: vec![row_id],
        },
    );
    Ok(())
}
