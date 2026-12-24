//! CloudNotes decentralized E2EE sync engine (`cn-sync`).
//!
//! Responsible for:
//! - `MockTransport`, `WebDavTransport` & `S3Transport` implementing `SyncTransport`
//! - Per-device append-only `.cnpack` (Zstd + AES-256-GCM) delta bundles
//! - Content-deduplicated `.cnblob` upload/download & lazy attachment fetch
//! - HLC conflict detection, deterministic convergence, conflict callout retention & Edit-Wins
//! - Periodic `.cnsnap` remote snapshots and encrypted sync config storage in `workspace_kv`

pub mod config;
pub mod engine;
pub mod layout;
pub mod pack;
pub mod transport;

pub use cn_core::{AppError, AppResult, SyncTransport};
pub use config::{
    clear_sync_config, load_local_sync_state, load_sync_config, save_local_sync_state,
    save_sync_config, LocalSyncState, KV_SYNC_CONFIG_LOCAL, KV_SYNC_STATE_LOCAL,
};
pub use engine::{SyncEngine, SyncEngineOptions};
pub use layout::{blob_prefix, normalize_prefix, DeltaPackRef, RemoteLayout, SnapshotRef};
pub use pack::{
    coalesce_sync_ops, decode_delta_pack, decode_remote_snapshot, encode_delta_pack,
    encode_remote_snapshot, pack_aad, snapshot_aad, DeltaPackPayload, RemoteSnapshotPayload,
    PACK_FORMAT_VERSION, SNAPSHOT_FORMAT_VERSION,
};
pub use transport::{
    build_transport, parse_list_objects_v2_xml, parse_propfind_xml, sign_v4_with_timestamp,
    test_sync_connection, ListObjectsV2Page, MockFaultConfig, MockTransport, S3Config, S3Transport,
    SignedV4Headers, WebDavConfig, WebDavTransport,
};
