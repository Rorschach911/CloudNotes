//! CloudNotes SQLCipher encrypted storage engine (`cn-storage`).
//!
//! Responsible for:
//! - Physically isolated per-workspace SQLCipher databases (`vault.db` + WAL + `secure_delete`)
//! - Core DDL migrations, page/folder tree CRUD, Base62 fractional indexing with device jitter
//! - Single-transaction `apply_block_mutations` (blocks + FTS5 + `block_links` + `sync_ops`)
//! - `.cnblob` encrypted attachment pool, thumbnails, trash, and Zstd page snapshots

pub use cn_core::{AppError, AppResult};
