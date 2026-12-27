use std::sync::Arc;

use cn_core::{
    AppResult, ApplyBlockMutationsInput, ApplyBlockMutationsResult, BacklinkItem, BlockPreview,
    PageBlocksResponse, PageBlocksSyncedEvent, PageSnapshotMeta, EVENT_PAGE_BLOCKS_SYNCED,
};
use tauri::{AppHandle, Emitter, State};

use crate::state::AppCoreService;

#[tauri::command]
pub fn get_page_blocks(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
) -> AppResult<PageBlocksResponse> {
    core.get_page_blocks(&workspace_id, &page_id)
}

#[tauri::command]
pub fn apply_block_mutations(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: ApplyBlockMutationsInput,
) -> AppResult<ApplyBlockMutationsResult> {
    apply_checked_block_mutations(app, core, input.into())
}

#[tauri::command]
pub fn apply_checked_block_mutations(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: cn_core::CheckedBlockMutationsInput,
) -> AppResult<ApplyBlockMutationsResult> {
    let ws = input.workspace_id.clone();
    let result = core.apply_checked_block_mutations(input)?;
    if result.applied_count > 0 {
        let _ = app.emit(
            EVENT_PAGE_BLOCKS_SYNCED,
            PageBlocksSyncedEvent {
                workspace_id: ws,
                page_id: result.page_id.clone(),
                hlc: result.latest_hlc.clone(),
                updated_block_ids: result.updated_block_ids.clone(),
                source: "local_edit".to_string(),
            },
        );
    }
    Ok(result)
}

#[tauri::command]
pub fn get_page_draft(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
    client_id: String,
) -> AppResult<Option<cn_core::PageDraft>> {
    core.get_page_draft(&workspace_id, &page_id, &client_id)
}

#[tauri::command]
pub fn save_page_draft(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
    client_id: String,
    draft: cn_core::PageDraft,
) -> AppResult<()> {
    core.save_page_draft(&workspace_id, &page_id, &client_id, &draft)
}

#[tauri::command]
pub fn delete_page_draft(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
    client_id: String,
    id: String,
) -> AppResult<()> {
    core.delete_page_draft(&workspace_id, &page_id, &client_id, &id)
}

#[tauri::command]
pub fn create_snapshot_copy(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
    snapshot_id: String,
) -> AppResult<cn_core::PageMeta> {
    core.create_snapshot_copy(&workspace_id, &page_id, &snapshot_id)
}

#[tauri::command]
pub fn get_snapshot_blocks(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
    snapshot_id: String,
) -> AppResult<Vec<cn_core::BlockRecord>> {
    core.get_snapshot_blocks(&workspace_id, &page_id, &snapshot_id)
}

#[tauri::command]
pub fn get_backlinks(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    target_page_id: String,
    target_block_id: Option<String>,
) -> AppResult<Vec<BacklinkItem>> {
    core.get_backlinks(&workspace_id, &target_page_id, target_block_id.as_deref())
}

#[tauri::command]
pub fn get_block_preview(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    target_block_id: String,
) -> AppResult<BlockPreview> {
    core.get_block_preview(&workspace_id, &target_block_id)
}

#[tauri::command]
pub fn list_page_snapshots(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
) -> AppResult<Vec<PageSnapshotMeta>> {
    core.list_page_snapshots(&workspace_id, &page_id)
}

#[tauri::command]
pub fn create_page_snapshot(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
    reason: Option<String>,
) -> AppResult<PageSnapshotMeta> {
    core.create_page_snapshot(&workspace_id, &page_id, reason.as_deref())
}

#[tauri::command]
pub fn restore_page_snapshot(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    page_id: String,
    snapshot_id: String,
    expected_hlcs: std::collections::BTreeMap<String, String>,
) -> AppResult<PageBlocksResponse> {
    let resp = core.restore_page_snapshot(&workspace_id, &page_id, &snapshot_id, &expected_hlcs)?;
    let _ = app.emit(
        EVENT_PAGE_BLOCKS_SYNCED,
        PageBlocksSyncedEvent {
            workspace_id,
            page_id: resp.page.id.clone(),
            hlc: resp.hlc.clone(),
            updated_block_ids: resp.blocks.iter().map(|b| b.id.clone()).collect(),
            source: "snapshot_restore".to_string(),
        },
    );
    Ok(resp)
}
