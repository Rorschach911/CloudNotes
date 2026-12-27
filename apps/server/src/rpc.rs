//! Explicit allowlist for the browser transport. The HTTP layer authenticates the
//! session before dispatch. Core commands still enforce vault and workspace locks.
//! Never forward arbitrary IPC calls, host paths, networking or native OS actions.

mod files;
#[cfg(test)]
mod tests;

pub use files::{blob, import_transfer};

use cn_core::{
    AppError, AppResult, CreateWorkspaceInput, InitMasterSecurityInput, KeyMode, LockMode,
    LockState, RotateMasterPasswordInput, SearchQuery, UnlockRecoveryInput,
    UpdateSecurityPolicyInput, WorkspaceSummary,
};
use cn_service::AppCoreService;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

fn decode<T: DeserializeOwned>(value: Value) -> AppResult<T> {
    // Deserializer messages can contain input values, including credentials.
    serde_json::from_value(value).map_err(|_| AppError::InvalidInput("请求参数不正确".into()))
}

fn encode(value: impl Serialize) -> AppResult<Value> {
    Ok(serde_json::to_value(value)?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input<T> {
    input: T,
}

fn input<T: DeserializeOwned>(args: Value) -> AppResult<T> {
    Ok(decode::<Input<T>>(args)?.input)
}

// The outer arguments match Tauri's camelCase convention. Nested DTOs use
// the same snake_case representation as the native application.
macro_rules! params {
    ($args:expr; $($field:ident: $ty:ty),* $(,)?) => {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Params { $($field: $ty),* }
        let Params { $($field),* } = decode($args)?;
    };
}

fn unsupported() -> AppError {
    AppError::InvalidInput("网页版不支持该操作".into())
}

fn summary(mut workspace: WorkspaceSummary) -> WorkspaceSummary {
    workspace.local_path.clear();
    workspace
}

pub fn dispatch(core: &AppCoreService, cmd: &str, args: Value) -> AppResult<Value> {
    if !args.is_object() {
        return Err(AppError::InvalidInput("需要 JSON 对象".into()));
    }
    match cmd {
        "get_security_status" => {
            params!(args;);
            encode(core.get_security_status())
        }
        "init_master_security" => {
            let mut request: InitMasterSecurityInput = input(args)?;
            if core.get_security_status().initialized {
                return Err(AppError::InvalidInput("已完成初始化".into()));
            }
            if request.enable_biometric {
                return Err(unsupported());
            }
            cn_core::validate_password(&request.master_password)?;
            request.enable_keychain = false;
            encode(core.init_master_security(request)?)
        }
        "lock_client" => {
            params!(args; deep: bool);
            encode(core.lock_client(deep, "manual").1)
        }
        "unlock_with_pin" => {
            params!(args; pin:String);
            if core.get_security_status().lock_state != LockState::QuickLocked {
                return Err(AppError::InvalidInput("请使用主密码解锁。".into()));
            }
            encode(core.unlock_with_pin(&pin)?)
        }
        "unlock_with_password" => {
            params!(args; master_password: String);
            encode(core.unlock_with_password(&master_password)?)
        }
        "unlock_with_recovery_kit" => {
            let request: UnlockRecoveryInput = input(args)?;
            cn_core::validate_password(&request.new_master_password)?;
            // Never reset credentials without verifying the recovery kit against
            // an existing shared vault. Fail closed on incomplete data volumes.
            require_vault_metas(core)?;
            encode(core.unlock_with_recovery_kit(request)?)
        }
        "update_security_policy" => {
            let mut request: UpdateSecurityPolicyInput = input(args)?;
            if request.policy.biometric_enabled {
                return Err(unsupported());
            }
            request.policy.keychain_enabled = false;
            request.policy.blind_quick_capture_when_locked = false;
            request.policy.pin_format = cn_core::PinFormat::Digits6;
            encode(core.update_security_policy(request)?)
        }
        "rotate_master_password" => {
            let request: RotateMasterPasswordInput = input(args)?;
            cn_core::validate_password(&request.new_master_password)?;
            require_vault_metas(core)?;
            encode(core.rotate_master_password(request)?)
        }
        "quick_capture_append" => {
            if core.get_security_status().lock_state != LockState::Unlocked {
                return Err(AppError::ClientLocked {
                    mode: LockMode::Deep,
                });
            }
            encode(core.quick_capture_append(input(args)?)?)
        }
        "list_workspaces" => {
            params!(args;);
            encode(
                core.list_workspaces()?
                    .into_iter()
                    .map(summary)
                    .collect::<Vec<_>>(),
            )
        }
        "create_workspace" => {
            let request: CreateWorkspaceInput = input(args)?;
            if request.custom_path.is_some() {
                return Err(unsupported());
            }
            if let Some(password) = &request.independent_password {
                cn_core::validate_password(password)?;
            }
            encode(summary(core.create_workspace(request)?))
        }
        "update_workspace" => encode(summary(core.update_workspace(input(args)?)?)),
        "switch_workspace" => {
            params!(args; workspace_id: String);
            encode(summary(core.switch_workspace(&workspace_id)?))
        }
        "unlock_independent_workspace" => {
            params!(args; workspace_id: String, password: String);
            encode(summary(
                core.unlock_independent_workspace(&workspace_id, &password)?,
            ))
        }
        "move_page_cross_workspace" => encode(core.move_page_cross_workspace(input(args)?)?),
        "private_access_history" => {
            params!(args; workspace_id: String, clear: bool);
            encode(core.private_access_history(&workspace_id, clear)?)
        }

        "create_page" => encode(core.create_page(input(args)?)?),
        "move_page" => encode(core.move_page(input(args)?)?),
        "update_page_meta" => encode(core.update_page_meta(input(args)?)?),
        "get_page_tree" => {
            params!(args; workspace_id: String);
            encode(core.get_page_tree(&workspace_id)?)
        }
        "list_trash" => {
            params!(args; workspace_id: String);
            encode(core.list_trash(&workspace_id)?)
        }
        "trash_page" => {
            params!(args; workspace_id: String, page_id: String);
            encode(core.trash_page(&workspace_id, &page_id)?)
        }
        "restore_page" => {
            params!(args; workspace_id: String, page_id: String);
            encode(core.restore_page(&workspace_id, &page_id)?)
        }
        "purge_trash" => {
            params!(args; workspace_id: String, page_ids: Option<Vec<String>>);
            encode(core.purge_trash(&workspace_id, page_ids)?)
        }
        "get_folder_items" => {
            params!(args; workspace_id: String, folder_id: String);
            encode(core.get_folder_items(&workspace_id, &folder_id)?)
        }
        "workspace_overview" => {
            params!(args; workspace_id: String);
            encode(core.workspace_overview(&workspace_id)?)
        }
        "record_page_visit" => {
            params!(args; workspace_id: String, page_id: String);
            encode(core.record_page_visit(&workspace_id, &page_id)?)
        }
        "update_workbench_preferences" => {
            params!(args; workspace_id: String, prefs: cn_core::WorkbenchPreferences);
            encode(core.update_workbench_preferences(&workspace_id, &prefs)?)
        }
        "create_template_note" => {
            params!(args; workspace_id: String, template: cn_core::BuiltInTemplate, date: String, automatic: bool);
            encode(core.create_template_note(&workspace_id, template, &date, automatic)?)
        }
        "get_page_blocks" => {
            params!(args; workspace_id: String, page_id: String);
            encode(core.get_page_blocks(&workspace_id, &page_id)?)
        }
        "apply_block_mutations" => {
            let request: cn_core::ApplyBlockMutationsInput = input(args)?;
            encode(core.apply_checked_block_mutations(request.into())?)
        }
        "apply_checked_block_mutations" => encode(core.apply_checked_block_mutations(input(args)?)?),
        "draft_cache_key" => {
            params!(args; workspace_id: String);
            encode(core.draft_cache_key(&workspace_id)?)
        }
        "get_page_draft" => {
            params!(args; workspace_id: String, page_id: String, client_id: String);
            encode(core.get_page_draft(&workspace_id, &page_id, &client_id)?)
        }
        "save_page_draft" => {
            params!(args; workspace_id: String, page_id: String, client_id: String, draft: cn_core::PageDraft);
            encode(core.save_page_draft(&workspace_id, &page_id, &client_id, &draft)?)
        }
        "delete_page_draft" => {
            params!(args; workspace_id: String, page_id: String, client_id: String, id: String);
            encode(core.delete_page_draft(&workspace_id, &page_id, &client_id, &id)?)
        }
        "create_snapshot_copy" => {
            params!(args; workspace_id: String, page_id: String, snapshot_id: String);
            encode(core.create_snapshot_copy(&workspace_id, &page_id, &snapshot_id)?)
        }
        "get_snapshot_blocks" => {
            params!(args; workspace_id: String, page_id: String, snapshot_id: String);
            encode(core.get_snapshot_blocks(&workspace_id, &page_id, &snapshot_id)?)
        }
        "get_backlinks" => {
            params!(args; workspace_id: String, target_page_id: String, target_block_id: Option<String>);
            encode(core.get_backlinks(
                &workspace_id,
                &target_page_id,
                target_block_id.as_deref(),
            )?)
        }
        "get_block_preview" => {
            params!(args; workspace_id: String, target_block_id: String);
            encode(core.get_block_preview(&workspace_id, &target_block_id)?)
        }
        "list_page_snapshots" => {
            params!(args; workspace_id: String, page_id: String);
            encode(core.list_page_snapshots(&workspace_id, &page_id)?)
        }
        "create_page_snapshot" => {
            params!(args; workspace_id: String, page_id: String, reason: Option<String>);
            encode(core.create_page_snapshot(&workspace_id, &page_id, reason.as_deref())?)
        }
        "restore_page_snapshot" => {
            params!(args; workspace_id: String, page_id: String, snapshot_id: String,
                expected_hlcs: std::collections::BTreeMap<String, String>);
            encode(core.restore_page_snapshot(&workspace_id, &page_id, &snapshot_id, &expected_hlcs)?)
        }
        "ingest_attachment_bytes" => files::upload(core, input(args)?),
        "update_canvas_position" => {
            params!(args; workspace_id: String, page_id: String, x: u32, y: u32);
            encode(core.update_canvas_position(&workspace_id, &page_id, x, y)?)
        }
        "library_index" => {
            params!(args; workspace_id: String);
            encode(core.library_index(&workspace_id)?)
        }
        "search_history" => {
            params!(args; workspace_id: String, term: Option<String>);
            encode(core.search_history(&workspace_id, term.as_deref())?)
        }
        "delete_tag" => {
            params!(args; workspace_id: String, tag_id: String);
            encode(core.delete_tag(&workspace_id, &tag_id)?)
        }
        "search_workspace" => {
            params!(args; query: SearchQuery);
            encode(core.search_workspace(query)?)
        }
        "list_tags" => {
            params!(args; workspace_id: String);
            encode(core.list_tags(&workspace_id)?)
        }
        "upsert_tag" => {
            params!(args; workspace_id: String, id: Option<String>, name: String, color: String);
            encode(core.upsert_tag(&workspace_id, id.as_deref(), &name, &color)?)
        }
        "list_page_tags" => {
            params!(args; workspace_id: String);
            encode(core.list_page_tags(&workspace_id)?)
        }
        "change_page_tag" => {
            params!(args; workspace_id: String, page_id: String, tag_id: String, assigned: bool);
            encode(core.change_page_tag(&workspace_id, &page_id, &tag_id, assigned)?)
        }
        "set_page_tags" => {
            params!(args; workspace_id: String, page_id: String, tag_ids: Vec<String>);
            encode(core.set_page_tags(&workspace_id, &page_id, &tag_ids)?)
        }

        "export_page_document" => files::page(core, input(args)?),
        "export_markdown" => files::markdown(core, input(args)?),
        "export_vault_backup" => files::backup(core, input(args)?),

        "list_databases" => {
            params!(args; workspace_id: String);
            encode(core.list_databases(&workspace_id)?)
        }
        "get_database" => {
            params!(args; workspace_id: String, database_id: String);
            encode(core.get_database(&workspace_id, &database_id)?)
        }
        "get_database_by_page_id" => {
            params!(args; workspace_id: String, page_id: String);
            encode(core.get_database_by_page_id(&workspace_id, &page_id)?)
        }
        "get_row_database_context" => {
            params!(args; workspace_id: String, page_id: String);
            encode(core.get_row_database_context(&workspace_id, &page_id)?)
        }
        "create_database" => encode(core.create_database(input(args)?)?),
        "update_database" => encode(core.update_database(input(args)?)?),
        "create_database_field" => encode(core.create_database_field(input(args)?)?),
        "update_database_field" => encode(core.update_database_field(input(args)?)?),
        "delete_database_field" => {
            params!(args; workspace_id: String, database_id: String, field_id: String);
            encode(core.delete_database_field(&workspace_id, &database_id, &field_id)?)
        }
        "create_database_view" => encode(core.create_database_view(input(args)?)?),
        "update_database_view" => encode(core.update_database_view(input(args)?)?),
        "delete_database_view" => {
            params!(args; workspace_id: String, database_id: String, view_id: String);
            encode(core.delete_database_view(&workspace_id, &database_id, &view_id)?)
        }
        "create_database_row" => encode(core.create_database_row(input(args)?)?),
        "update_database_row" => encode(core.update_database_row(input(args)?)?),
        "delete_database_row" => {
            params!(args; workspace_id: String, database_id: String, row_id: String);
            encode(core.delete_database_row(&workspace_id, &database_id, &row_id)?)
        }
        _ => Err(unsupported()),
    }
}

fn require_vault_metas(core: &AppCoreService) -> AppResult<()> {
    let metas = core.load_all_vault_metas();
    let registry = core.registry().read();
    if metas.len() != registry.list().len()
        || metas.iter().zip(registry.list()).any(|(meta, entry)| {
            meta.workspace_id != entry.workspace_id || meta.key_mode != entry.key_mode
        })
        || !metas.iter().any(|m| m.key_mode == KeyMode::SharedMaster)
    {
        return Err(AppError::StorageError(
            "工作空间元数据缺失，请检查数据卷".into(),
        ));
    }
    Ok(())
}
