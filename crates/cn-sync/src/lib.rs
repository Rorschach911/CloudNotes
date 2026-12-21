//! CloudNotes decentralized E2EE sync engine (`cn-sync`).
//!
//! Responsible for:
//! - `WebDavTransport` & `S3Transport` implementing `SyncTransport`
//! - Per-device append-only `.cnpack` (Zstd + AES-256-GCM) delta bundles
//! - Content-deduplicated `.cnblob` upload/download & lazy attachment fetch
//! - HLC conflict detection, deterministic convergence, conflict callout retention & Edit-Wins

pub use cn_core::{AppError, AppResult, SyncTransport};
