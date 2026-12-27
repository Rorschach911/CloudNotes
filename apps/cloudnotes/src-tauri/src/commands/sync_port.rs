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
    clear_sync_config, load_local_sync_state, load_sync_config,
    save_sync_config, SyncEngine,
};
use tauri::{AppHandle, Emitter, State};

use crate::state::AppCoreService;

#[tauri::command]
pub async fn join_cloud_workspace(
    core: State<'_, Arc<AppCoreService>>,
    input: SyncConfigInput,
    password: String,
) -> AppResult<SyncReport> {
    let password = zeroize::Zeroizing::new(password);
    core.join_cloud_workspace(&input, &password).await
}

/// Fill the on-demand cache before exporting a complete personal archive.
/// Every file is authenticated before being published. Retrying is incremental.
#[tauri::command]
pub async fn download_workspace_files(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
) -> AppResult<u64> {
    use cn_security::SecurityGuard;
    let (db, keys, dir) = core.get_or_open_db(&workspace_id)?;
    let cfg = load_sync_config(&db, &keys)?
        .ok_or_else(|| AppError::InvalidInput("请先配置云端同步".into()))?;
    let engine = SyncEngine::from_config(&cfg, &dir, core.hlc_clock().device_id(), keys)?;
    let mut downloaded = 0;
    for id in db.referenced_blob_ids()? {
        core.security().require_workspace_unlocked(&workspace_id)?;
        if !cn_storage::blob_file_path(&dir, &id)?.is_file() {
            engine.fetch_blob_on_demand(&id).await?;
            downloaded += 1;
        }
    }
    core.security().require_workspace_unlocked(&workspace_id)?;
    Ok(downloaded)
}

#[tauri::command]
pub fn sync_devices(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    rename: Option<(String, String)>,
) -> AppResult<Vec<cn_sync::config::SyncDevice>> {
    let (db, _, _) = core.get_or_open_db(&workspace_id)?;
    cn_sync::config::sync_devices(&db, core.hlc_clock().device_id(), rename)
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
        conflicts: db.list_sync_conflicts()?,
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
    run_configured_sync(&app, &core, workspace_id).await
}

pub(crate) async fn run_configured_sync(
    app: &AppHandle, core: &AppCoreService, workspace_id: String,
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
            message: format!("正在连接 {:?}", cfg.provider),
        },
    );

    let result = async {
        let engine = SyncEngine::from_config(&cfg, &ws_dir, core.hlc_clock().device_id(), keys)?;
        engine.push_and_pull(&db, core.hlc_clock()).await
    }.await;
    match result {
        Ok(report) => {
            let final_state = if report.conflicts.is_empty() {
                SyncStateKind::Idle
            } else {
                SyncStateKind::ConflictDetected
            };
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
    let conflicts = db.list_sync_conflicts()?;

    let current = core.sync_states().read().get(&workspace_id).copied();
    let state = match current {
        Some(s @ (SyncStateKind::Pushing | SyncStateKind::Pulling)) => s,
        _ if provider != SyncProviderKind::None &&
            (local_state.last_error.is_some() || current == Some(SyncStateKind::Error)) => SyncStateKind::Error,
        _ if !conflicts.is_empty() => SyncStateKind::ConflictDetected,
        _ => SyncStateKind::Idle,
    };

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

// For Android content URIs and iOS scoped URLs, stage a complete encrypted
// archive before opening the selected provider's output stream.
fn write_archive<T>(
    app: AppHandle,
    core: &AppCoreService,
    output: &str,
    filename: &str,
    write: impl FnOnce(&std::path::Path) -> AppResult<T>,
) -> AppResult<T> {
    use tauri_plugin_fs::{FilePath, FsExt, OpenOptions};
    let path = output.parse::<FilePath>()
        .map_err(|_| AppError::InvalidInput("请选择输出文件".into()))?;
    match &path {
        FilePath::Path(path) => return write(path),
        FilePath::Url(url) if !matches!(url.scheme(), "file" | "content") =>
            return Err(AppError::InvalidInput("请选择本地文件".into())),
        _ => {}
    }
    let staged = tempfile::tempdir_in(core.data_dir())?;
    let archive = staged.path().join(filename);
    let result = write(&archive)?;
    let mut source = std::fs::File::open(archive)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    let saved = app.fs().open(path.clone(), options).and_then(|mut destination| {
        std::io::copy(&mut source, &mut destination)?;
        std::io::Write::flush(&mut destination)
    });
    #[cfg(target_os = "ios")]
    let _ = app.fs().stop_accessing_security_scoped_resource(path);
    saved.map_err(|_| AppError::IoError("写入归档失败，请检查权限和剩余空间".into()))?;
    Ok(result)
}

#[tauri::command]
pub async fn export_vault_backup(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: ExportVaultBackupInput,
) -> AppResult<ExportResult> {
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || {
        let mut result = write_archive(app, &core, &input.output_file_path, "copy.cnote-vault", |target| {
            core.export_verified_backup(&input.workspace_id, target, u64::MAX)
        })?;
        result.output_path = input.output_file_path;
        Ok(result)
    }).await.map_err(|_| AppError::IoError("导出备份中断".into()))?
}

#[tauri::command]
pub async fn export_transfer(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    output: String,
) -> AppResult<String> {
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || write_archive(
        app, &core, &output, "copy.cnote-transfer", |path| core.export_transfer(&workspace_id, path),
    ))
        .await.map_err(|_| AppError::IoError("迁移包生成中断".into()))?
}

#[tauri::command]
pub async fn local_backup(
    core: State<'_, Arc<AppCoreService>>,
    workspace_id: String,
    schedule: Option<(u32, u32)>,
    create: bool,
) -> AppResult<cn_core::LocalBackupStatus> {
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || match (schedule, create) {
        (None, false) => core.local_backup_status(&workspace_id),
        (None, true) => core.run_local_backup(&workspace_id, true),
        (Some((hours, keep)), false) => core.set_local_backup_schedule(&workspace_id, hours, keep as usize),
        _ => Err(AppError::InvalidInput("无效的备份操作".into())),
    }).await.map_err(|_| AppError::IoError("备份任务意外中断".into()))?
}

#[tauri::command]
pub async fn restore_vault_backup(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    backup_path: String,
    password: String,
    join_sync: bool,
) -> AppResult<(String, u32)> {
    use cn_security::SecurityGuard;
    use tauri_plugin_fs::{FilePath, FsExt, OpenOptions};
    let password = zeroize::Zeroizing::new(password);
    core.security().require_unlocked()?;
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || {
        let path = backup_path.parse::<FilePath>()
            .map_err(|_| AppError::InvalidInput("请选择本地加密归档".into()))?;
        if let FilePath::Path(path) = path {
            return core.restore_vault_backup(&path, &password, join_sync);
        }
        if matches!(&path, FilePath::Url(url) if !matches!(url.scheme(), "file" | "content")) {
            return Err(AppError::InvalidInput("请选择本地备份文件".into()));
        }
        // Android content URIs and iOS security-scoped files can be non-seekable.
        let staged = tempfile::NamedTempFile::new_in(core.data_dir())?;
        let mut options = OpenOptions::new();
        options.read(true);
        let copied = app.fs().open(path.clone(), options)
            .and_then(|mut source| std::io::copy(&mut source, &mut staged.as_file()));
        #[cfg(target_os = "ios")]
        let _ = app.fs().stop_accessing_security_scoped_resource(path);
        copied.map_err(|_| AppError::IoError("无法读取归档，请检查权限和剩余空间".into()))?;
        core.restore_vault_backup(staged.path(), &password, join_sync)
    })
    .await
    .map_err(|_| AppError::IoError("恢复任务意外中断".into()))?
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
