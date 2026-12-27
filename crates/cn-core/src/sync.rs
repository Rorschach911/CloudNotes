use async_trait::async_trait;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SyncProviderKind {
    None,
    WebDav,
    S3,
}

impl Default for SyncProviderKind {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SyncStateKind {
    Idle,
    Pushing,
    Pulling,
    ConflictDetected,
    Error,
}

impl Default for SyncStateKind {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SyncConfigInput {
    pub workspace_id: String,
    pub provider: SyncProviderKind,
    pub endpoint: String,
    pub bucket: Option<String>,
    pub region: Option<String>,
    pub prefix: Option<String>,
    pub username: Option<String>,
    pub access_key_id: Option<String>,
    pub password_or_secret: Option<String>,
    pub auto_sync_interval_secs: u64,
    pub wifi_only_attachments: bool,
    pub lazy_attachments: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SyncConflictInfo {
    pub page_id: String,
    pub block_id: String,
    pub conflict_block_id: String,
    pub source_device_id: String,
    pub detected_at: i64,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SyncStatus {
    pub workspace_id: String,
    pub provider: SyncProviderKind,
    pub state: SyncStateKind,
    pub pending_ops_count: u64,
    pub last_synced_at: Option<i64>,
    pub last_error: Option<String>,
    pub conflicts: Vec<SyncConflictInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SyncReport {
    pub workspace_id: String,
    pub pushed_ops: u64,
    pub pulled_ops: u64,
    pub uploaded_blobs: u64,
    pub downloaded_blobs: u64,
    pub conflicts: Vec<SyncConflictInfo>,
    pub completed_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectMeta {
    pub path: String,
    pub size: u64,
    pub etag: Option<String>,
    pub last_modified: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectEntry {
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
}

/// Cloud sync transport abstraction (DESIGN-02 §5.1).
#[async_trait]
pub trait SyncTransport: Send + Sync {
    async fn put_object(
        &self,
        path: &str,
        data: Bytes,
        if_none_match: bool,
    ) -> Result<(), AppError>;
    async fn get_object(&self, path: &str) -> Result<Option<Bytes>, AppError>;
    async fn get_object_range(&self, path: &str, start: u64, end: u64) -> Result<Bytes, AppError>;
    async fn head_object(&self, path: &str) -> Result<Option<ObjectMeta>, AppError>;
    async fn list_prefix(&self, prefix: &str) -> Result<Vec<ObjectEntry>, AppError>;
    async fn delete_object(&self, path: &str) -> Result<(), AppError>;
}

#[derive(Debug, Clone, serde::Serialize, specta::Type)]
pub struct SyncDevice {
    pub id: String,
    pub name: String,
    pub local: bool,
    pub sequence: u64,
    pub last_seen: Option<i64>,
}
