//! CloudNotes Chinese segmentation + Pinyin FTS5 search engine (`cn-search`).
//!
//! Responsible for:
//! - Rust-side pre-tokenization (`jieba-rs` + `pinyin` full & initials) stored inside SQLCipher FTS5
//! - BM25-weighted search queries with node-lock filtering and highlight span extraction

pub use cn_core::{AppError, AppResult, SearchHit, SearchQuery};
