use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AttachmentMeta {
    pub id: String,
    pub page_id: String,
    pub block_id: Option<String>,
    pub blob_id: String,
    pub thumb_blob_id: Option<String>,
    pub original_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub sha256_plain: String,
    pub meta_json: String,
    pub blob_uri: String,
    pub thumb_uri: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct IngestAttachmentPathInput {
    pub workspace_id: String,
    pub page_id: String,
    pub block_id: Option<String>,
    pub file_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct IngestAttachmentBytesInput {
    pub workspace_id: String,
    pub page_id: String,
    pub block_id: Option<String>,
    pub original_name: String,
    pub mime_type: Option<String>,
    pub bytes: Vec<u8>,
}

/// Format a `cn-blob://` URI used by the Tauri custom streaming decryption protocol.
pub fn format_blob_uri(workspace_id: &str, attachment_or_blob_id: &str) -> String {
    format!("cn-blob://localhost/{workspace_id}/{attachment_or_blob_id}")
}
