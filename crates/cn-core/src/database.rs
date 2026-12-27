use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseFieldType {
    Title,
    Text,
    Number,
    Select,
    MultiSelect,
    Checkbox,
    Date,
    Url,
    Email,
    Phone,
    CreatedTime,
    UpdatedTime,
    AutoId,
    Relation,
    Rollup,
    Formula,
}

impl DatabaseFieldType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Text => "text",
            Self::Number => "number",
            Self::Select => "select",
            Self::MultiSelect => "multi_select",
            Self::Checkbox => "checkbox",
            Self::Date => "date",
            Self::Url => "url",
            Self::Email => "email",
            Self::Phone => "phone",
            Self::CreatedTime => "created_time",
            Self::UpdatedTime => "updated_time",
            Self::AutoId => "auto_id",
            Self::Relation => "relation",
            Self::Rollup => "rollup",
            Self::Formula => "formula",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "title" => Self::Title,
            "number" => Self::Number,
            "select" => Self::Select,
            "multi_select" => Self::MultiSelect,
            "checkbox" => Self::Checkbox,
            "date" => Self::Date,
            "url" => Self::Url,
            "email" => Self::Email,
            "phone" => Self::Phone,
            "created_time" => Self::CreatedTime,
            "updated_time" => Self::UpdatedTime,
            "auto_id" => Self::AutoId,
            "relation" => Self::Relation,
            "rollup" => Self::Rollup,
            "formula" => Self::Formula,
            _ => Self::Text,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseViewType {
    Table,
    Board,
    Calendar,
    Gallery,
    List,
    Timeline,
}

impl DatabaseViewType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Board => "board",
            Self::Calendar => "calendar",
            Self::Gallery => "gallery",
            Self::List => "list",
            Self::Timeline => "timeline",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "board" => Self::Board,
            "calendar" => Self::Calendar,
            "gallery" => Self::Gallery,
            "list" => Self::List,
            "timeline" => Self::Timeline,
            _ => Self::Table,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DatabaseMeta {
    pub id: String,
    pub page_id: Option<String>,
    pub title: String,
    pub icon: Option<String>,
    pub description: String,
    pub is_inline: bool,
    pub auto_id_prefix: String,
    pub next_auto_id: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub hlc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DatabaseFieldDef {
    pub id: String,
    pub database_id: String,
    pub name: String,
    pub field_type: DatabaseFieldType,
    pub order_key: String,
    pub options_json: String,
    pub width: i32,
    pub is_visible: bool,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DatabaseViewDef {
    pub id: String,
    pub database_id: String,
    pub name: String,
    pub view_type: DatabaseViewType,
    pub order_key: String,
    pub config_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DatabaseRowItem {
    pub id: String,
    pub database_id: String,
    pub page_id: String,
    pub order_key: String,
    pub auto_id: i64,
    /// Read-time disambiguation for offline allocations of the same number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_id_suffix: Option<String>,
    pub title: String,
    pub icon: Option<String>,
    pub cover_json: Option<String>,
    pub values_json: String,
    /// Only unresolved concurrent writes, grouped by field and version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_conflicts_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub hlc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DatabaseFullData {
    pub database: DatabaseMeta,
    pub fields: Vec<DatabaseFieldDef>,
    pub views: Vec<DatabaseViewDef>,
    pub rows: Vec<DatabaseRowItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RowDatabaseContext {
    pub database: DatabaseMeta,
    pub fields: Vec<DatabaseFieldDef>,
    pub row: DatabaseRowItem,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateDatabaseInput {
    pub workspace_id: String,
    pub parent_id: Option<String>,
    pub page_id: Option<String>,
    pub title: String,
    pub icon: Option<String>,
    pub description: Option<String>,
    pub is_inline: bool,
    pub auto_id_prefix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UpdateDatabaseInput {
    pub expected_title: Option<String>,
    pub expected_description: Option<String>,
    pub workspace_id: String,
    pub database_id: String,
    pub title: Option<String>,
    pub icon: Option<Option<String>>,
    pub description: Option<String>,
    pub auto_id_prefix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateDatabaseFieldInput {
    pub workspace_id: String,
    pub database_id: String,
    pub name: String,
    pub field_type: DatabaseFieldType,
    pub options_json: Option<String>,
    pub width: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UpdateDatabaseFieldInput {
    pub workspace_id: String,
    pub database_id: String,
    pub field_id: String,
    pub name: Option<String>,
    pub field_type: Option<DatabaseFieldType>,
    pub order_key: Option<String>,
    pub options_json: Option<String>,
    pub width: Option<i32>,
    pub is_visible: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateDatabaseViewInput {
    pub workspace_id: String,
    pub database_id: String,
    pub name: String,
    pub view_type: DatabaseViewType,
    pub config_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UpdateDatabaseViewInput {
    pub workspace_id: String,
    pub database_id: String,
    pub view_id: String,
    pub name: Option<String>,
    pub view_type: Option<DatabaseViewType>,
    pub order_key: Option<String>,
    pub config_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateDatabaseRowInput {
    pub workspace_id: String,
    pub database_id: String,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub values_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UpdateDatabaseRowInput {
    pub expected_title: Option<String>,
    pub workspace_id: String,
    pub database_id: String,
    pub row_id: String,
    pub title: Option<String>,
    pub icon: Option<Option<String>>,
    pub order_key: Option<String>,
    pub values_json: Option<String>,
    /// If supplied, merge just this field into the current row in the write transaction.
    pub changed_field_id: Option<String>,
    pub expected_value_json: Option<String>,
    /// Acknowledge exactly the candidate versions compared by the user.
    pub resolve_cell_hlcs: Option<Vec<String>>,
}
