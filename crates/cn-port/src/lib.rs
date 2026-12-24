//! CloudNotes data sovereignty import/export engine (`cn-port`).
//!
//! Responsible for:
//! - Standard Markdown + `assets/` tree export (with GFM tables, math, mermaid & relative/wikilinks)
//! - Cold encrypted `.cnote-vault` backup archive export/restore (zero decryption!)
//! - Recursive Markdown folder encrypted import (GFM tables -> enhanced `table` blocks)
//! - Notion Export ZIP encrypted import (32-char hex ID stripping, CSV -> `table`, hierarchy & blobs)

pub mod backup;
pub mod export_md;
pub mod import_md;
pub mod import_notion;
pub mod md_parser;
pub mod util;

pub use backup::{
    export_vault_backup, restore_vault_backup, BackupManifest, RestoreBackupResult,
    BACKUP_FORMAT_VERSION,
};
pub use cn_core::{
    AppError, AppResult, ExportMarkdownInput, ExportResult, ExportVaultBackupInput, ImportInput,
    ImportResult,
};
pub use export_md::export_markdown;
pub use import_md::import_markdown_folder;
pub use import_notion::import_notion_zip;
pub use util::{sanitize_filename, strip_notion_id};
