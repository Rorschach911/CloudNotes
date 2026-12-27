use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryIndex {
    pub attachments: Vec<crate::AttachmentMeta>,
    pub links: Vec<(String, String)>,
    pub positions: std::collections::BTreeMap<String, (u32, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SearchScope {
    All,
    TitleOnly,
    ContentOnly,
    AttachmentOnly,
}

impl Default for SearchScope {
    fn default() -> Self {
        Self::All
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchQuery {
    pub query: String,
    pub workspace_ids: Option<Vec<String>>,
    pub scope: SearchScope,
    pub updated_since: Option<i64>,
    pub tag_ids: Option<Vec<String>>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct HighlightSpan {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchHit {
    pub workspace_id: String,
    pub page_id: String,
    pub block_id: Option<String>,
    pub entity_type: String,
    pub title: String,
    pub snippet: String,
    pub highlights: Vec<HighlightSpan>,
    pub score: f64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct QuickCaptureInput {
    pub workspace_id: Option<String>,
    pub target: QuickCaptureTarget,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum QuickCaptureTarget {
    Inbox,
    DailyNote,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct QuickCaptureResult {
    pub queued_blind: bool,
    pub page_id: Option<String>,
    pub block_id: Option<String>,
}
