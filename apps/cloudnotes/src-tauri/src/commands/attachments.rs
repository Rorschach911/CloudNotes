use std::sync::Arc;

use cn_core::{
    AppError, AppResult, AttachmentMeta, IngestAttachmentBytesInput, IngestAttachmentPathInput,
};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::state::AppCoreService;

#[tauri::command]
pub fn ingest_attachment_path(
    core: State<'_, Arc<AppCoreService>>,
    input: IngestAttachmentPathInput,
) -> AppResult<AttachmentMeta> {
    core.ingest_attachment_path(input)
}

#[tauri::command]
pub fn ingest_attachment_bytes(
    core: State<'_, Arc<AppCoreService>>,
    input: IngestAttachmentBytesInput,
) -> AppResult<AttachmentMeta> {
    core.ingest_attachment_bytes(input)
}

#[tauri::command]
pub async fn open_attachment_external(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    attachment_id: String,
) -> AppResult<String> {
    crate::protocol::ensure_attachment_cached(&core, &workspace_id, &attachment_id).await?;
    let temp_path = core.prepare_attachment_external(&workspace_id, &attachment_id)?;
    let path_str = temp_path.to_string_lossy().to_string();
    app.opener()
        .open_path(&path_str, None::<&str>)
        .map_err(|e| AppError::IoError(format!("failed to open external application: {e}")))?;
    Ok(path_str)
}
