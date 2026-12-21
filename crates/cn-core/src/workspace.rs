use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{SyncProviderKind, SyncStateKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum KeyMode {
    SharedMaster,
    IndependentPassword,
}

impl Default for KeyMode {
    fn default() -> Self {
        Self::SharedMaster
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WorkspaceSummary {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub accent_color: String,
    pub local_path: String,
    pub key_mode: KeyMode,
    pub is_locked: bool,
    pub is_encrypted: bool,
    pub sync_provider: SyncProviderKind,
    pub sync_state: SyncStateKind,
    pub disk_usage_bytes: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateWorkspaceInput {
    pub name: String,
    pub icon: Option<String>,
    pub accent_color: Option<String>,
    pub custom_path: Option<String>,
    pub independent_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UpdateWorkspaceInput {
    pub workspace_id: String,
    pub name: Option<String>,
    pub icon: Option<String>,
    pub accent_color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MovePageCrossWorkspaceInput {
    pub source_workspace_id: String,
    pub target_workspace_id: String,
    pub page_id: String,
    pub target_parent_id: Option<String>,
    pub copy_only: bool,
}
