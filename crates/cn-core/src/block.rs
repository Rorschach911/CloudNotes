use serde::{Deserialize, Serialize};
use specta::Type;

use crate::PageMeta;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct BlockRecord {
    pub id: String,
    pub page_id: String,
    pub parent_id: Option<String>,
    pub order_key: String,
    pub block_type: String,
    pub props_json: String,
    pub content_json: String,
    pub plain_text: String,
    pub is_deleted: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub hlc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PageBlocksResponse {
    pub page: PageMeta,
    pub blocks: Vec<BlockRecord>,
    pub hlc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockMutation {
    UpsertBlock {
        id: String,
        parent_id: Option<String>,
        order_key: String,
        block_type: String,
        props_json: String,
        content_json: String,
        plain_text: String,
    },
    MoveBlock {
        id: String,
        new_parent_id: Option<String>,
        new_order_key: String,
    },
    DeleteBlock {
        id: String,
    },
}

impl BlockMutation {
    pub fn id(&self) -> &str {
        match self {
            Self::UpsertBlock { id, .. } | Self::MoveBlock { id, .. } | Self::DeleteBlock { id } => id,
        }
    }
}

/// Every touched id must have a precondition. Null means absent at read time.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CheckedBlockMutationsInput {
    pub workspace_id: String,
    pub page_id: String,
    pub mutations: Vec<BlockMutation>,
    pub expected_hlcs: std::collections::BTreeMap<String, Option<String>>,
    #[serde(default)]
    pub resolving_conflict: bool,
}

impl From<ApplyBlockMutationsInput> for CheckedBlockMutationsInput {
    fn from(input: ApplyBlockMutationsInput) -> Self {
        // Legacy clients may append new blocks, but cannot replace existing data blindly.
        let expected_hlcs = input.mutations.iter().map(|m| (m.id().to_owned(), None)).collect();
        Self {
            workspace_id: input.workspace_id,
            page_id: input.page_id,
            mutations: input.mutations,
            expected_hlcs,
            resolving_conflict: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PageDraft {
    pub id: String,
    pub base_hlc: String,
    pub doc_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ApplyBlockMutationsInput {
    pub workspace_id: String,
    pub page_id: String,
    pub mutations: Vec<BlockMutation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ApplyBlockMutationsResult {
    pub page_id: String,
    pub latest_hlc: String,
    pub applied_count: u32,
    pub updated_at: i64,
    pub updated_block_ids: Vec<String>,
    pub block_hlcs: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LinkType {
    PageLink,
    BlockRef,
    SyncedBlock,
}

impl LinkType {
    pub fn as_str(&self) -> &'static str {
        match self {
            LinkType::PageLink => "page_link",
            LinkType::BlockRef => "block_ref",
            LinkType::SyncedBlock => "synced_block",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "block_ref" => LinkType::BlockRef,
            "synced_block" => LinkType::SyncedBlock,
            _ => LinkType::PageLink,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct BacklinkItem {
    pub source_page_id: String,
    pub source_page_title: String,
    pub source_page_icon: Option<String>,
    pub source_block_id: String,
    pub target_page_id: String,
    pub target_block_id: Option<String>,
    pub link_type: LinkType,
    pub snippet: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct BlockPreview {
    pub block_id: String,
    pub page_id: String,
    pub page_title: String,
    pub page_icon: Option<String>,
    pub block_type: String,
    pub plain_text: String,
    pub content_json: String,
    pub props_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PageSnapshotMeta {
    pub id: String,
    pub page_id: String,
    pub snapshot_reason: String,
    pub block_count: u32,
    pub created_at: i64,
}
