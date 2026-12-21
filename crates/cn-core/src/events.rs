use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{LockState, SyncStateKind};

pub const EVENT_SECURITY_LOCK_CHANGED: &str = "security:lock_changed";
pub const EVENT_PAGE_BLOCKS_SYNCED: &str = "page:blocks_synced";
pub const EVENT_PAGE_TREE_CHANGED: &str = "page:tree_changed";
pub const EVENT_SYNC_PROGRESS: &str = "sync:progress";
pub const EVENT_WORKSPACE_SWITCHED: &str = "workspace:switched";

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SecurityLockChangedEvent {
    pub lock_state: LockState,
    pub reason: String,
    pub lockout_until: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PageBlocksSyncedEvent {
    pub workspace_id: String,
    pub page_id: String,
    pub hlc: String,
    pub updated_block_ids: Vec<String>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PageTreeChangedEvent {
    pub workspace_id: String,
    pub affected_page_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SyncProgressEvent {
    pub workspace_id: String,
    pub state: SyncStateKind,
    pub pushed_ops: u64,
    pub pulled_ops: u64,
    pub uploaded_blobs: u64,
    pub conflicts_count: u32,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WorkspaceSwitchedEvent {
    pub workspace_id: String,
}
