use std::sync::Arc;

use cn_core::{AppError, AppResult, McpServerStatus, UpdateMcpConfigInput};
use cn_mcp::{generate_mcp_auth_token, McpServerHandle};
use cn_security::SecurityGuard;
use tauri::State;

use crate::state::AppCoreService;

#[tauri::command]
pub fn get_mcp_status(
    core: State<'_, Arc<AppCoreService>>,
    mcp: State<'_, Arc<McpServerHandle>>,
) -> AppResult<McpServerStatus> {
    core.security().require_unlocked()?;
    Ok(mcp.status())
}

#[tauri::command]
pub async fn update_mcp_config(
    core: State<'_, Arc<AppCoreService>>,
    mcp: State<'_, Arc<McpServerHandle>>,
    input: UpdateMcpConfigInput,
) -> AppResult<McpServerStatus> {
    core.security().require_unlocked()?;
    let mut next = mcp.status().config;
    if input.port < 1024 {
        return Err(AppError::InvalidInput(
            "MCP port must be between 1024 and 65535".to_string(),
        ));
    }
    next.enabled = input.enabled;
    next.port = input.port;
    next.read_only = input.read_only;
    next.allowed_workspace_ids = input.allowed_workspace_ids;
    let status = mcp.apply_config(next.clone()).await?;
    core.save_mcp_config(&status.config)?;
    Ok(status)
}

#[tauri::command]
pub async fn regenerate_mcp_token(
    core: State<'_, Arc<AppCoreService>>,
    mcp: State<'_, Arc<McpServerHandle>>,
) -> AppResult<McpServerStatus> {
    core.security().require_unlocked()?;
    let mut next = mcp.status().config;
    next.auth_token = generate_mcp_auth_token();
    let status = mcp.apply_config(next).await?;
    core.save_mcp_config(&status.config)?;
    Ok(status)
}
