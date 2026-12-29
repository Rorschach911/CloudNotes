use serde::{Deserialize, Serialize};
use specta::Type;

use crate::AttachmentMeta;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NodeType {
    Document,
    Folder,
    Database,
}

impl Default for NodeType {
    fn default() -> Self {
        Self::Document
    }
}

impl NodeType {
    pub fn as_str(&self) -> &'static str {
        match self {
            NodeType::Document => "document",
            NodeType::Folder => "folder",
            NodeType::Database => "database",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "folder" => NodeType::Folder,
            "database" => NodeType::Database,
            _ => NodeType::Document,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PageProps {
    pub full_width: bool,
    pub font_family: String,
    pub small_text: bool,
    pub read_only_lock: bool,
    pub show_toc: bool,
}

impl Default for PageProps {
    fn default() -> Self {
        Self {
            full_width: false,
            font_family: "sans".to_string(),
            small_text: false,
            read_only_lock: false,
            show_toc: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PageNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub order_key: String,
    pub node_type: NodeType,
    pub title: String,
    pub icon: Option<String>,
    pub is_favorite: bool,
    pub is_template: bool,
    pub is_node_locked: bool,
    pub is_deleted: bool,
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PageMeta {
    pub id: String,
    pub parent_id: Option<String>,
    pub order_key: String,
    pub node_type: NodeType,
    pub title: String,
    pub icon: Option<String>,
    pub cover_json: Option<String>,
    pub page_props: PageProps,
    pub is_favorite: bool,
    pub is_template: bool,
    pub is_node_locked: bool,
    pub node_lock_meta_json: Option<String>,
    pub is_deleted: bool,
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub hlc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreatePageInput {
    pub workspace_id: String,
    pub parent_id: Option<String>,
    pub after_page_id: Option<String>,
    pub node_type: NodeType,
    pub title: String,
    pub icon: Option<String>,
    pub template_id: Option<String>,
    pub is_template: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MovePageInput {
    pub workspace_id: String,
    pub page_id: String,
    pub new_parent_id: Option<String>,
    pub prev_order_key: Option<String>,
    pub next_order_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UpdatePageMetaInput {
    pub workspace_id: String,
    pub page_id: String,
    pub title: Option<String>,
    pub icon: Option<Option<String>>,
    pub cover_json: Option<Option<String>>,
    pub page_props: Option<PageProps>,
    pub is_favorite: Option<bool>,
    pub is_template: Option<bool>,
    pub is_node_locked: Option<bool>,
    pub node_lock_meta_json: Option<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FolderItemsResponse {
    pub folder_id: String,
    pub subpages: Vec<PageNode>,
    pub attachments: Vec<AttachmentMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct TagItem {
    pub id: String,
    pub name: String,
    pub color: String,
    pub created_at: i64,
}
