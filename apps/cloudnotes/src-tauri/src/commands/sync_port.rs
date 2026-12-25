//! Dedicated IPC handlers for Cloud Sync (`cn-sync`) and Import/Export (`cn-port`).
//!
//! All 8 commands enforce `SecurityGuard` and workspace unlock via `AppCoreService::get_or_open_db`,
//! persist encrypted sync configuration inside SQLCipher `workspace_kv` via `cn_sync::save_sync_config`,
//! emit `sync:progress` and `page:tree_changed` events, and delegate directly to `cn-sync` and `cn-port`.

use std::sync::Arc;

use cn_core::{
    AppError, AppResult, ExportMarkdownInput, ExportPageInput, ExportResult,
    ExportVaultBackupInput, ImportInput, ImportResult, PageTreeChangedEvent, SyncConfigInput,
    SyncProgressEvent, SyncProviderKind, SyncReport, SyncStateKind, SyncStatus,
    EVENT_PAGE_TREE_CHANGED, EVENT_SYNC_PROGRESS,
};
use cn_storage::CnCryptoBlobCipher;
use cn_sync::{
    clear_sync_config, load_local_sync_state, load_sync_config, save_local_sync_state,
    save_sync_config, SyncEngine,
};
use tauri::{AppHandle, Emitter, State};

use crate::state::AppCoreService;

const KV_SYNC_LAST_CONFLICTS: &str = "sync.last_conflicts.local";

fn load_last_conflicts(db: &cn_storage::VaultDb) -> Vec<cn_core::SyncConflictInfo> {
    db.get_kv(KV_SYNC_LAST_CONFLICTS)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_last_conflicts(
    db: &cn_storage::VaultDb,
    conflicts: &[cn_core::SyncConflictInfo],
) -> AppResult<()> {
    let json = serde_json::to_string(conflicts)?;
    let now = cn_core::now_ms();
    db.with_tx(|tx| {
        tx.execute(
            r#"
            INSERT INTO workspace_kv (key, value_json, updated_at, hlc)
            VALUES (?1, ?2, ?3, 'local')
            ON CONFLICT(key) DO UPDATE SET
                value_json = excluded.value_json,
                updated_at = excluded.updated_at,
                hlc = excluded.hlc
            "#,
            [KV_SYNC_LAST_CONFLICTS, &json, &now.to_string()],
        )
        .map_err(|e| AppError::StorageError(e.to_string()))?;
        Ok(())
    })
}

#[tauri::command]
pub async fn configure_sync(
    core: State<'_, Arc<AppCoreService>>,
    input: SyncConfigInput,
) -> AppResult<SyncStatus> {
    let (db, keys, _) = core.get_or_open_db(&input.workspace_id)?;

    if input.provider == SyncProviderKind::None {
        clear_sync_config(&db)?;
    } else {
        save_sync_config(&db, &keys, &input)?;
    }

    let is_independent = input.provider != SyncProviderKind::None;
    core.registry()
        .write()
        .update_sync_provider(&input.workspace_id, input.provider, is_independent)?;
    core.sync_states()
        .write()
        .insert(input.workspace_id.clone(), SyncStateKind::Idle);

    let local_state = load_local_sync_state(&db)?;
    Ok(SyncStatus {
        workspace_id: input.workspace_id,
        provider: input.provider,
        state: SyncStateKind::Idle,
        pending_ops_count: db.count_unpushed_ops()?,
        last_synced_at: local_state.last_synced_at,
        last_error: local_state.last_error,
        conflicts: load_last_conflicts(&db),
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
    cn_sync::test_sync_connection(&input).await?;
    Ok(format!(
        "连接成功 ({:?} -> {})",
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
    let (db, keys, ws_dir) = core.get_or_open_db(&workspace_id)?;

    let config = load_sync_config(&db, &keys)?;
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

    let engine = SyncEngine::from_config(&cfg, &ws_dir, core.hlc_clock().device_id(), keys)?;
    match engine.push_and_pull(&db, core.hlc_clock()).await {
        Ok(report) => {
            let final_state = if report.conflicts.is_empty() {
                SyncStateKind::Idle
            } else {
                SyncStateKind::ConflictDetected
            };
            let _ = save_last_conflicts(&db, &report.conflicts);
            core.sync_states()
                .write()
                .insert(workspace_id.clone(), final_state);

            if report.pulled_ops > 0 {
                let _ = app.emit(
                    EVENT_PAGE_TREE_CHANGED,
                    PageTreeChangedEvent {
                        workspace_id: workspace_id.clone(),
                        affected_page_ids: Vec::new(),
                    },
                );
            }

            let _ = app.emit(
                EVENT_SYNC_PROGRESS,
                SyncProgressEvent {
                    workspace_id: workspace_id.clone(),
                    state: final_state,
                    pushed_ops: report.pushed_ops,
                    pulled_ops: report.pulled_ops,
                    uploaded_blobs: report.uploaded_blobs,
                    conflicts_count: report.conflicts.len() as u32,
                    message: if report.conflicts.is_empty() {
                        format!(
                            "同步完成：推送 {} 条变更，拉取 {} 条变更",
                            report.pushed_ops, report.pulled_ops
                        )
                    } else {
                        format!(
                            "同步完成但检测到 {} 处离线并发冲突，已自动保留冲突副本",
                            report.conflicts.len()
                        )
                    },
                },
            );

            Ok(report)
        }
        Err(err) => {
            let mut st = load_local_sync_state(&db).unwrap_or_default();
            st.last_error = Some(err.to_string());
            let _ = save_local_sync_state(&db, &st);
            core.sync_states()
                .write()
                .insert(workspace_id.clone(), SyncStateKind::Error);

            let _ = app.emit(
                EVENT_SYNC_PROGRESS,
                SyncProgressEvent {
                    workspace_id: workspace_id.clone(),
                    state: SyncStateKind::Error,
                    pushed_ops: 0,
                    pulled_ops: 0,
                    uploaded_blobs: 0,
                    conflicts_count: 0,
                    message: format!("同步失败: {err}"),
                },
            );
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn get_sync_status(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<SyncStatus> {
    let (db, keys, _) = core.get_or_open_db(&workspace_id)?;

    let provider = load_sync_config(&db, &keys)?
        .map(|c| c.provider)
        .or_else(|| {
            core.registry()
                .read()
                .get(&workspace_id)
                .map(|e| e.sync_provider)
        })
        .unwrap_or(SyncProviderKind::None);

    let local_state = load_local_sync_state(&db)?;
    let conflicts = load_last_conflicts(&db);

    let state = core
        .sync_states()
        .read()
        .get(&workspace_id)
        .copied()
        .unwrap_or_else(|| {
            if local_state.last_error.is_some() {
                SyncStateKind::Error
            } else if !conflicts.is_empty() {
                SyncStateKind::ConflictDetected
            } else {
                SyncStateKind::Idle
            }
        });

    Ok(SyncStatus {
        workspace_id,
        provider,
        state,
        pending_ops_count: db.count_unpushed_ops()?,
        last_synced_at: local_state.last_synced_at,
        last_error: local_state.last_error,
        conflicts,
    })
}

#[tauri::command]
pub async fn export_markdown(
    core: State<'_, Arc<AppCoreService>>,
    input: ExportMarkdownInput,
) -> AppResult<ExportResult> {
    let (db, keys, ws_dir) = core.get_or_open_db(&input.workspace_id)?;
    if input.output_dir.trim().is_empty() {
        return Err(AppError::InvalidInput("导出目录不能为空".to_string()));
    }
    let cipher = CnCryptoBlobCipher::new(keys);
    cn_port::export_markdown(&db, &ws_dir, &cipher, &input)
}

#[tauri::command]
pub async fn export_page_document(
    core: State<'_, Arc<AppCoreService>>,
    input: ExportPageInput,
) -> AppResult<ExportResult> {
    let (db, keys, ws_dir) = core.get_or_open_db(&input.workspace_id)?;
    if input.output_file_path.trim().is_empty() {
        return Err(AppError::InvalidInput("导出文件路径不能为空".to_string()));
    }
    let cipher = CnCryptoBlobCipher::new(keys);
    cn_port::export_page_document(&db, &ws_dir, &cipher, &input)
}

#[tauri::command]
pub async fn export_vault_backup(
    core: State<'_, Arc<AppCoreService>>,
    input: ExportVaultBackupInput,
) -> AppResult<ExportResult> {
    let (db, _, ws_dir) = core.get_or_open_db(&input.workspace_id)?;
    if input.output_file_path.trim().is_empty() {
        return Err(AppError::InvalidInput("备份文件路径不能为空".to_string()));
    }
    cn_port::export_vault_backup(&db, &ws_dir, &input)
}

#[tauri::command]
pub async fn import_markdown_folder(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: ImportInput,
) -> AppResult<ImportResult> {
    let (db, keys, ws_dir) = core.get_or_open_db(&input.workspace_id)?;
    if input.source_path.trim().is_empty() {
        return Err(AppError::InvalidInput("导入目录路径不能为空".to_string()));
    }
    let cipher = CnCryptoBlobCipher::new(keys);
    let result = cn_port::import_markdown_folder(&db, &ws_dir, &cipher, &input, core.hlc_clock())?;
    if result.pages_imported > 0 {
        let _ = app.emit(
            EVENT_PAGE_TREE_CHANGED,
            PageTreeChangedEvent {
                workspace_id: input.workspace_id,
                affected_page_ids: Vec::new(),
            },
        );
    }
    Ok(result)
}

#[tauri::command]
pub async fn import_notion_zip(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: ImportInput,
) -> AppResult<ImportResult> {
    let (db, keys, ws_dir) = core.get_or_open_db(&input.workspace_id)?;
    if input.source_path.trim().is_empty() {
        return Err(AppError::InvalidInput("Notion ZIP 文件路径不能为空".to_string()));
    }
    let cipher = CnCryptoBlobCipher::new(keys);
    let result = cn_port::import_notion_zip(&db, &ws_dir, &cipher, &input, core.hlc_clock())?;
    if result.pages_imported > 0 {
        let _ = app.emit(
            EVENT_PAGE_TREE_CHANGED,
            PageTreeChangedEvent {
                workspace_id: input.workspace_id,
                affected_page_ids: Vec::new(),
            },
        );
    }
    Ok(result)
}
