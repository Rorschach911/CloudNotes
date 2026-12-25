//! Explicit allowlist for the browser transport. The HTTP layer authenticates the
//! session before dispatch. Core commands still enforce vault and workspace locks.
//! Never forward arbitrary IPC calls, host paths, networking or native OS actions.

mod files;
#[cfg(test)]
mod tests;

pub use files::blob;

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

fn check_new_password(password: &str) -> AppResult<()> {
    if password.chars().count() < 8 || password.trim().is_empty() {
        return Err(AppError::InvalidInput("主密码至少需要 8 个字符".into()));
    }
    Ok(())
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
            if request.pin_code.is_some() || request.enable_biometric {
                return Err(unsupported());
            }
            check_new_password(&request.master_password)?;
            request.enable_keychain = false;
            encode(core.init_master_security(request)?)
        }
        "lock_client" => {
            params!(args; deep: bool);
            // There is no quick unlock on the Web. Always release the vault keys.
            let _ = deep;
            encode(core.lock_client(true, "manual").1)
        }
        "unlock_with_password" => {
            params!(args; master_password: String);
            encode(core.unlock_with_password(&master_password)?)
        }
        "unlock_with_recovery_kit" => {
            let request: UnlockRecoveryInput = input(args)?;
            if request.new_pin.is_some() {
                return Err(unsupported());
            }
            check_new_password(&request.new_master_password)?;
            // Never reset credentials without verifying the recovery kit against
            // an existing shared vault. Fail closed on incomplete data volumes.
            require_vault_metas(core)?;
            encode(core.unlock_with_recovery_kit(request)?)
        }
        "update_security_policy" => {
            let mut request: UpdateSecurityPolicyInput = input(args)?;
            if request.new_pin.is_some()
                || request.policy.pin_enabled
                || request.policy.biometric_enabled
            {
                return Err(unsupported());
            }
            request.policy.keychain_enabled = false;
            request.policy.blind_quick_capture_when_locked = false;
            request.policy.immediate_deep_lock = true;
            encode(core.update_security_policy(request)?)
        }
        "rotate_master_password" => {
            let request: RotateMasterPasswordInput = input(args)?;
            check_new_password(&request.new_master_password)?;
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
            if request
                .independent_password
                .as_ref()
                .is_some_and(|p| p.trim().chars().count() < 6)
            {
                return Err(AppError::InvalidInput("独立密码至少需要 6 个字符".into()));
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
        "get_page_blocks" => {
            params!(args; workspace_id: String, page_id: String);
            encode(core.get_page_blocks(&workspace_id, &page_id)?)
        }
        "apply_block_mutations" => encode(core.apply_block_mutations(input(args)?)?),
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
            params!(args; workspace_id: String, snapshot_id: String);
            encode(core.restore_page_snapshot(&workspace_id, &snapshot_id)?)
        }
        "ingest_attachment_bytes" => files::upload(core, input(args)?),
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
