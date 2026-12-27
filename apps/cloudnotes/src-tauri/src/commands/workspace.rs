use std::sync::Arc;

use cn_core::{
    AppResult, CreateWorkspaceInput, MovePageCrossWorkspaceInput, PageMeta, PageTreeChangedEvent,
    UpdateWorkspaceInput, WorkspaceSummary, WorkspaceSwitchedEvent, EVENT_PAGE_TREE_CHANGED,
    EVENT_WORKSPACE_SWITCHED,
};
use tauri::{AppHandle, Emitter, State};

use crate::desktop_native::sync_window_privacy;
use crate::state::AppCoreService;

#[tauri::command]
pub fn list_workspaces(core: State<'_, Arc<AppCoreService>>) -> AppResult<Vec<WorkspaceSummary>> {
    core.list_workspaces()
}

#[tauri::command]
pub fn create_workspace(
    core: State<'_, Arc<AppCoreService>>,
    input: CreateWorkspaceInput,
) -> AppResult<WorkspaceSummary> {
    core.create_workspace(input)
}

#[tauri::command]
pub fn update_workspace(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: UpdateWorkspaceInput,
) -> AppResult<WorkspaceSummary> {
    let summary = core.update_workspace(input)?;
    sync_window_privacy(&app, &core);
    Ok(summary)
}

#[tauri::command]
pub fn switch_workspace(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<WorkspaceSummary> {
    let summary = core.switch_workspace(&workspace_id)?;
    sync_window_privacy(&app, &core);
    let _ = app.emit(
        EVENT_WORKSPACE_SWITCHED,
        WorkspaceSwitchedEvent {
            workspace_id: summary.id.clone(),
        },
    );
    Ok(summary)
}

#[tauri::command]
pub fn unlock_independent_workspace(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    password: String,
) -> AppResult<WorkspaceSummary> {
    core.unlock_independent_workspace(&workspace_id, &password)
}

#[tauri::command]
pub fn private_access_history(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    clear: bool,
) -> AppResult<Vec<(i64, Option<String>)>> {
    core.private_access_history(&workspace_id, clear)
}

#[tauri::command]
pub async fn move_page_cross_workspace(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: MovePageCrossWorkspaceInput,
) -> AppResult<PageMeta> {
    let src_ws = input.source_workspace_id.clone();
    let dst_ws = input.target_workspace_id.clone();
    let src_pid = input.page_id.clone();
    let moved = !input.copy_only;
    let core = Arc::clone(&core);
    let created = tauri::async_runtime::spawn_blocking(move || core.move_page_cross_workspace(input))
        .await.map_err(|_| cn_core::AppError::IoError("跨空间复制中断，请核对目标空间".into()))??;
    if moved {
        let _ = app.emit(
            EVENT_PAGE_TREE_CHANGED,
            PageTreeChangedEvent {
                workspace_id: src_ws,
                affected_page_ids: vec![src_pid],
            },
        );
    }
    let _ = app.emit(
        EVENT_PAGE_TREE_CHANGED,
        PageTreeChangedEvent {
            workspace_id: dst_ws,
            affected_page_ids: vec![created.id.clone()],
        },
    );
    Ok(created)
}
