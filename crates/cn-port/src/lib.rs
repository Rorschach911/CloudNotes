//! CloudNotes data sovereignty import/export engine (`cn-port`).
//!
//! Responsible for:
//! - Standard Markdown + `assets/` tree export (with GFM tables & links)
//! - Cold encrypted `.cnote-vault` backup archive export/restore
//! - Notion ZIP and Markdown folder encrypted import

pub use cn_core::{AppError, AppResult};
