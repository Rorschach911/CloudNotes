use crate::state::AppCoreService;
use cn_core::{AppResult, BuiltInTemplate, PageMeta, WorkbenchPreferences, WorkspaceOverview};
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub fn workspace_overview(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<WorkspaceOverview> {
    core.workspace_overview(&workspace_id)
}

#[tauri::command]
pub fn record_page_visit(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
) -> AppResult<()> {
    core.record_page_visit(&workspace_id, &page_id)
}

#[tauri::command]
pub fn update_workbench_preferences(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    prefs: WorkbenchPreferences,
) -> AppResult<()> {
    core.update_workbench_preferences(&workspace_id, &prefs)
}

#[tauri::command]
pub fn create_template_note(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    template: BuiltInTemplate,
    date: String,
    automatic: bool,
) -> AppResult<Option<PageMeta>> {
    core.create_template_note(&workspace_id, template, &date, automatic)
}
