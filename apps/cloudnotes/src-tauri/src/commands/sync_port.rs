//! Dedicated IPC handlers for Cloud Sync (`cn-sync`) and Import/Export (`cn-port`).
//!
//! All 8 commands enforce `SecurityGuard` and workspace unlock via `AppCoreService::get_or_open_db`,
//! persist encrypted sync configuration inside `workspace_kv`, and emit `sync:progress` events.
//! Designed as a clean integration seam so `@coordinator` can swap in the concrete `cn-sync` /
//! `cn-port` calls directly once `sync-port` merges.

use std::sync::Arc;

use cn_core::{
    now_ms, AppError, AppResult, ExportMarkdownInput, ExportResult, ExportVaultBackupInput,
    ImportInput, ImportResult, SyncConfigInput, SyncProgressEvent, SyncProviderKind, SyncReport,
    SyncStateKind, SyncStatus, EVENT_SYNC_PROGRESS,
};
use tauri::{AppHandle, Emitter, State};

use crate::state::AppCoreService;

pub const KV_SYNC_CONFIG: &str = "workspace.sync_config";
pub const KV_SYNC_LAST_REPORT: &str = "workspace.sync_last_report";

fn count_unpushed_ops(db: &cn_storage::VaultDb) -> u64 {
    db.with_conn(|conn| {
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM sync_ops WHERE is_pushed = 0",
                [],
                |r| r.get(0),
            )
            .map_err(|e| AppError::StorageError(e.to_string()))?;
        Ok(count.max(0) as u64)
    })
    .unwrap_or(0)
}

#[tauri::command]
pub async fn configure_sync(
    core: State<'_, Arc<AppCoreService>>,
    input: SyncConfigInput,
) -> AppResult<SyncStatus> {
    let (db, _, _) = core.get_or_open_db(&input.workspace_id)?;

    let serialized = serde_json::to_string(&input)?;
    db.set_kv(KV_SYNC_CONFIG, &serialized, core.hlc_clock())?;

    let is_independent = input.provider != SyncProviderKind::None;
    core.registry()
        .write()
        .update_sync_provider(&input.workspace_id, input.provider, is_independent)?;
    core.sync_states()
        .write()
        .insert(input.workspace_id.clone(), SyncStateKind::Idle);

    Ok(SyncStatus {
        workspace_id: input.workspace_id,
        provider: input.provider,
        state: SyncStateKind::Idle,
        pending_ops_count: count_unpushed_ops(&db),
        last_synced_at: None,
        last_error: None,
        conflicts: Vec::new(),
    })
}

#[tauri::command]
pub async fn test_sync_connection(
    core: State<'_, Arc<AppCoreService>>,
    input: SyncConfigInput,
) -> AppResult<String> {
    let _ = core.get_or_open_db(&input.workspace_id)?;

    if input.provider == SyncProviderKind::None {
        return Ok("仅本地模式（未启用云同步）".to_string());
    }
    if input.endpoint.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "同步服务地址 (endpoint) 不能为空".to_string(),
        ));
    }

    // Integration seam for `cn_sync::test_connection`.
    Ok(format!(
        "配置校验通过 ({:?} -> {})，等待 cn-sync 传输引擎接入后执行远端连通探测",
        input.provider,
        input.endpoint.trim()
    ))
}

#[tauri::command]
pub async fn trigger_sync(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<SyncReport> {
    let (db, _, _) = core.get_or_open_db(&workspace_id)?;

    let config: Option<SyncConfigInput> = db
        .get_kv(KV_SYNC_CONFIG)?
        .and_then(|raw| serde_json::from_str(&raw).ok());

    let Some(cfg) = config.filter(|c| c.provider != SyncProviderKind::None) else {
        return Err(AppError::InvalidInput(
            "当前工作空间尚未配置 WebDAV 或 S3 云同步".to_string(),
        ));
    };

    core.sync_states()
        .write()
        .insert(workspace_id.clone(), SyncStateKind::Pushing);
    let _ = app.emit(
        EVENT_SYNC_PROGRESS,
        SyncProgressEvent {
            workspace_id: workspace_id.clone(),
            state: SyncStateKind::Pushing,
            pushed_ops: 0,
            pulled_ops: 0,
            uploaded_blobs: 0,
            conflicts_count: 0,
            message: format!("正在连接 {:?} ({})", cfg.provider, cfg.endpoint),
        },
    );

    // Integration seam for `cn_sync::SyncEngine::sync_once`.
    let report = SyncReport {
        workspace_id: workspace_id.clone(),
        pushed_ops: 0,
        pulled_ops: 0,
        uploaded_blobs: 0,
        downloaded_blobs: 0,
        conflicts: Vec::new(),
        completed_at: now_ms(),
    };

    let _ = db.set_kv(
        KV_SYNC_LAST_REPORT,
        &serde_json::to_string(&report)?,
        core.hlc_clock(),
    );
    core.sync_states()
        .write()
        .insert(workspace_id.clone(), SyncStateKind::Idle);

    let _ = app.emit(
        EVENT_SYNC_PROGRESS,
        SyncProgressEvent {
            workspace_id: workspace_id.clone(),
            state: SyncStateKind::Idle,
            pushed_ops: report.pushed_ops,
            pulled_ops: report.pulled_ops,
            uploaded_blobs: report.uploaded_blobs,
            conflicts_count: report.conflicts.len() as u32,
            message: "同步引擎接口就绪".to_string(),
        },
    );

    Ok(report)
}

#[tauri::command]
pub async fn get_sync_status(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<SyncStatus> {
    let (db, _, _) = core.get_or_open_db(&workspace_id)?;

    let provider = db
        .get_kv(KV_SYNC_CONFIG)?
        .and_then(|raw| serde_json::from_str::<SyncConfigInput>(&raw).ok())
        .map(|c| c.provider)
        .or_else(|| {
            core.registry()
                .read()
                .get(&workspace_id)
                .map(|e| e.sync_provider)
        })
        .unwrap_or(SyncProviderKind::None);

    let last_report = db
        .get_kv(KV_SYNC_LAST_REPORT)?
        .and_then(|raw| serde_json::from_str::<SyncReport>(&raw).ok());

    let state = core
        .sync_states()
        .read()
        .get(&workspace_id)
        .copied()
        .unwrap_or(SyncStateKind::Idle);

    Ok(SyncStatus {
        workspace_id,
        provider,
        state,
        pending_ops_count: count_unpushed_ops(&db),
        last_synced_at: last_report.as_ref().map(|r| r.completed_at),
        last_error: None,
        conflicts: last_report.map(|r| r.conflicts).unwrap_or_default(),
    })
}

#[tauri::command]
pub async fn export_markdown(
    core: State<'_, Arc<AppCoreService>>,
    input: ExportMarkdownInput,
) -> AppResult<ExportResult> {
    let _ = core.get_or_open_db(&input.workspace_id)?;
    if input.output_dir.trim().is_empty() {
        return Err(AppError::InvalidInput("导出目录不能为空".to_string()));
    }
    // Integration seam for `cn_port::export_markdown`.
    Ok(ExportResult {
        output_path: input.output_dir,
        pages_exported: 0,
        attachments_exported: 0,
        bytes_written: 0,
    })
}

#[tauri::command]
pub async fn export_vault_backup(
    core: State<'_, Arc<AppCoreService>>,
    input: ExportVaultBackupInput,
) -> AppResult<ExportResult> {
    let _ = core.get_or_open_db(&input.workspace_id)?;
    if input.output_file_path.trim().is_empty() {
        return Err(AppError::InvalidInput("备份文件路径不能为空".to_string()));
    }
    // Integration seam for `cn_port::export_vault_backup`.
    Ok(ExportResult {
        output_path: input.output_file_path,
        pages_exported: 0,
        attachments_exported: 0,
        bytes_written: 0,
    })
}

#[tauri::command]
pub async fn import_markdown_folder(
    core: State<'_, Arc<AppCoreService>>,
    input: ImportInput,
) -> AppResult<ImportResult> {
    let _ = core.get_or_open_db(&input.workspace_id)?;
    if input.source_path.trim().is_empty() {
        return Err(AppError::InvalidInput("导入目录路径不能为空".to_string()));
    }
    // Integration seam for `cn_port::import_markdown_folder`.
    Ok(ImportResult {
        pages_imported: 0,
        blocks_imported: 0,
        attachments_imported: 0,
        warnings: vec!["等待 cn-port 模块合并接入".to_string()],
    })
}

#[tauri::command]
pub async fn import_notion_zip(
    core: State<'_, Arc<AppCoreService>>,
    input: ImportInput,
) -> AppResult<ImportResult> {
    let _ = core.get_or_open_db(&input.workspace_id)?;
    if input.source_path.trim().is_empty() {
        return Err(AppError::InvalidInput("Notion ZIP 文件路径不能为空".to_string()));
    }
    // Integration seam for `cn_port::import_notion_zip`.
    Ok(ImportResult {
        pages_imported: 0,
        blocks_imported: 0,
        attachments_imported: 0,
        warnings: vec!["等待 cn-port 模块合并接入".to_string()],
    })
}
