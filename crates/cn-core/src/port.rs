use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PageExportFormat {
    Markdown,
    Docx,
    Pdf,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ExportPageInput {
    pub workspace_id: String,
    pub page_id: String,
    pub format: PageExportFormat,
    pub output_file_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ExportMarkdownInput {
    pub workspace_id: String,
    pub root_page_id: Option<String>,
    pub output_dir: String,
    pub use_wikilinks: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ExportVaultBackupInput {
    pub workspace_id: String,
    pub output_file_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct LocalBackupFile {
    pub path: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct LocalBackupStatus {
    pub interval_hours: u32,
    pub keep: u32,
    pub directory: String,
    pub last_failure: Option<i64>,
    pub files: Vec<LocalBackupFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ExportResult {
    pub output_path: String,
    pub pages_exported: u32,
    pub attachments_exported: u32,
    pub bytes_written: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ImportInput {
    pub workspace_id: String,
    pub target_parent_id: Option<String>,
    pub source_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ImportResult {
    pub pages_imported: u32,
    pub blocks_imported: u32,
    pub attachments_imported: u32,
    pub warnings: Vec<String>,
}
