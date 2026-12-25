use serde::{Deserialize, Serialize};
use specta::Type;

pub const DEFAULT_MCP_PORT: u16 = 38741;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct McpServerConfig {
    pub enabled: bool,
    pub port: u16,
    pub auth_token: String,
    pub read_only: bool,
    /// Empty list means all currently unlocked workspaces are accessible;
    /// non-empty restricts MCP access strictly to listed workspace IDs.
    pub allowed_workspace_ids: Vec<String>,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_MCP_PORT,
            auth_token: String::new(),
            read_only: false,
            allowed_workspace_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct McpServerStatus {
    pub running: bool,
    pub endpoint_url: String,
    pub config: McpServerConfig,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UpdateMcpConfigInput {
    pub enabled: bool,
    pub port: u16,
    pub read_only: bool,
    pub allowed_workspace_ids: Vec<String>,
    pub regenerate_token: Option<bool>,
}
