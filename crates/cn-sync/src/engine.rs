//! End-to-end encrypted Push & Pull sync engine (`SyncEngine`).
//!
//! Follows DESIGN-02 §5 strictly:
//! - Uploads `vault.meta` if absent remotely
//! - Content-deduplicated `.cnblob` fast-upload (`HEAD` check; uploads raw local ciphertext only)
//! - Coalesced per-device append-only `.cnpack` (Zstd + AES-256-GCM with path-bound AAD)
//! - Peer `.cnpack` discovery (compatible with both S3 flat recursive lists and WebDAV Depth: 1)
//! - Transactional `VaultDb::apply_remote_batch` with HLC causality merge, conflict backup &
//!   callout retention, Edit-Wins, and cursor advancement
//! - Lazy attachment download (`lazy_attachments`) + `fetch_blob_on_demand` / remote Range fetch
//! - Periodic `.cnsnap` remote snapshot creation & restoration

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use cn_core::{
    new_id, now_ms, AppError, AppResult, BlockRecord, HlcClock, NodeType, PageMeta, PageProps,
    SyncConfigInput, SyncConflictInfo, SyncProviderKind, SyncReport, SyncStateKind, SyncStatus,
    SyncTransport,
};
use cn_crypto::VaultKeys;
use cn_storage::{blob_file_path, SyncCursorRecord, SyncOpRecord, VaultDb};
use serde_json::Value;

use crate::config::{
    load_local_sync_state, save_local_sync_state, KV_SYNC_CONFIG_LOCAL, KV_SYNC_STATE_LOCAL,
};
use crate::layout::{DeltaPackRef, RemoteLayout};
use crate::pack::{
    coalesce_sync_ops, decode_delta_pack, decode_remote_snapshot, encode_delta_pack,
    encode_remote_snapshot, DeltaPackPayload, RemoteSnapshotPayload, PACK_FORMAT_VERSION,
    SNAPSHOT_FORMAT_VERSION,
};
use crate::transport::build_transport;

fn duplicate_device() -> AppError {
    AppError::InvalidInput("云端已有相同设备 ID 的同步记录，请使用独立安装的新设备加入".into())
}

// Manual and scheduled sync may create separate engines for the same vault.
// Serialize only that vault, without holding a blocking lock during network I/O.
fn vault_sync_lock(dir: &Path) -> Arc<tokio::sync::Mutex<()>> {
    use std::sync::{LazyLock, Mutex, Weak};
    type Locks = BTreeMap<PathBuf, Weak<tokio::sync::Mutex<()>>>;
    static LOCKS: LazyLock<Mutex<Locks>> = LazyLock::new(Mutex::default);
    let mut locks = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(dir).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(dir.to_owned(), Arc::downgrade(&lock));
    lock
}

/// Options controlling `SyncEngine` behavior.
#[derive(Debug, Clone, Default)]
pub struct SyncEngineOptions {
    pub prefix: Option<String>,
    pub lazy_attachments: bool,
    pub wifi_only_attachments: bool,
    /// Optional automatic `.cnsnap` generation threshold (number of pushed packs). `None` = manual only.
    pub auto_snapshot_every_packs: Option<u64>,
}

/// Core E2EE sync orchestrator bound to a single unlocked workspace and transport.
pub struct SyncEngine {
    workspace_id: String,
    workspace_dir: PathBuf,
    device_id: String,
    keys: Arc<VaultKeys>,
    transport: Arc<dyn SyncTransport>,
    layout: RemoteLayout,
    options: SyncEngineOptions,
}

impl SyncEngine {
    pub fn new(
        workspace_id: impl Into<String>,
        workspace_dir: impl Into<PathBuf>,
        device_id: impl Into<String>,
        keys: Arc<VaultKeys>,
        transport: Arc<dyn SyncTransport>,
        options: SyncEngineOptions,
    ) -> AppResult<Self> {
        let workspace_id = workspace_id.into();
        // Normalize device_id using the exact same rule as `HlcClock`
        let normalized_device = HlcClock::new(device_id).device_id().to_string();
        let layout = RemoteLayout::new(&workspace_id, options.prefix.as_deref())?;
        Ok(Self {
            workspace_id,
            workspace_dir: workspace_dir.into(),
            device_id: normalized_device,
            keys,
            transport,
            layout,
            options,
        })
    }

    pub fn from_config(
        config: &SyncConfigInput,
        workspace_dir: impl Into<PathBuf>,
        device_id: impl Into<String>,
        keys: Arc<VaultKeys>,
    ) -> AppResult<Self> {
        let transport = build_transport(config)?;
        Self::new(
            &config.workspace_id,
            workspace_dir,
            device_id,
            keys,
            transport,
            SyncEngineOptions {
                prefix: config.prefix.clone(),
                lazy_attachments: config.lazy_attachments,
                wifi_only_attachments: config.wifi_only_attachments,
                auto_snapshot_every_packs: Some(500),
            },
        )
    }

    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn layout(&self) -> &RemoteLayout {
        &self.layout
    }

    pub fn transport(&self) -> &Arc<dyn SyncTransport> {
        &self.transport
    }

    /// Execute a full Push & Pull E2EE synchronization cycle.
    pub async fn push_and_pull(
        &self,
        db: &VaultDb,
        hlc_clock: &HlcClock,
    ) -> AppResult<SyncReport> {
        let lock = vault_sync_lock(&self.workspace_dir);
        let _guard = lock.lock().await;
        let result = self.sync_cycle(db, hlc_clock).await;
        if let Err(error) = &result {
            // Persist the error before releasing the lock. Never reset cursors
            // or the last uploaded sequence on a failed state read.
            if let Ok(mut state) = load_local_sync_state(db) {
                state.last_error = Some(error.to_string());
                let _ = save_local_sync_state(db, &state);
            }
        }
        result
    }

    async fn sync_cycle(&self, db: &VaultDb, hlc_clock: &HlcClock) -> AppResult<SyncReport> {
        // 0. Ensure vault.meta exists remotely if present locally
        self.ensure_remote_vault_meta().await?;

        let mut local_state = load_local_sync_state(db)?;
        let mut uploaded_blobs: u64 = 0;
        let mut pushed_ops: u64 = 0;

        // 1. PUSH PHASE
        let unpushed = db.get_unpushed_ops(None)?;
        if !unpushed.is_empty() {
            // Only require files referenced by the final operation, never superseded uploads.
            let (coalesced, source_op_ids) = coalesce_sync_ops(unpushed);
            let blob_ids = collect_referenced_blobs(&coalesced);
            for blob_id in &blob_ids {
                if self.upload_blob_if_missing(blob_id).await? {
                    uploaded_blobs += 1;
                }
            }

            if !coalesced.is_empty() {
                let next_seq = self.next_push_seq(local_state.last_pushed_seq).await?;
                let max_hlc = coalesced
                    .iter()
                    .map(|o| o.hlc.as_str())
                    .max()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| hlc_clock.tick());

                let payload = DeltaPackPayload {
                    format_version: PACK_FORMAT_VERSION,
                    workspace_id: self.workspace_id.clone(),
                    device_id: self.device_id.clone(),
                    seq: next_seq,
                    max_hlc: max_hlc.clone(),
                    created_at: now_ms(),
                    ops: coalesced.clone(),
                };
                let encrypted_pack = encode_delta_pack(&payload, &self.keys.sync_key)?;
                let remote_path = self.layout.delta_pack_path(&self.device_id, next_seq, &max_hlc);

                self.transport
                    .put_object(&remote_path, encrypted_pack, true)
                    .await?;

                // Mark all original unpushed ops as pushed in a single local transaction
                db.mark_ops_pushed(&source_op_ids)?;

                pushed_ops = coalesced.len() as u64;
                local_state.last_pushed_seq = next_seq;
                local_state.packs_since_snapshot = local_state.packs_since_snapshot.saturating_add(1);
                save_local_sync_state(db, &local_state)?;
            }
        }

        // 2. PULL PHASE
        let mut report = self.pull_deltas(db, hlc_clock).await?;
        report.pushed_ops = pushed_ops;
        report.uploaded_blobs = uploaded_blobs;
        report.conflicts = db.list_sync_conflicts()?;

        // 4. Optional periodic snapshot generation
        if let Some(threshold) = self.options.auto_snapshot_every_packs {
            if threshold > 0 && local_state.packs_since_snapshot >= threshold {
                let _ = self.create_remote_snapshot(db, hlc_clock).await?;
                local_state.packs_since_snapshot = 0;
            }
        }
        report.completed_at = now_ms();
        local_state.last_synced_at = Some(report.completed_at);
        local_state.last_error = None;
        save_local_sync_state(db, &local_state)?;
        Ok(report)
    }

    /// Bootstrap only a fresh, staged database. No push, metadata creation
    /// or snapshot upload is reachable from this path, even after conflicts.
    pub async fn join_remote(&self, db: &VaultDb, clock: &HlcClock) -> AppResult<SyncReport> {
        if db.workspace_id() != self.workspace_id
            || db.get_kv(cn_storage::KV_WORKSPACE_PROFILE)?.is_some()
            || db.count_unpushed_ops()? != 0
            || !db.list_sync_cursors()?.is_empty()
        {
            return Err(AppError::InvalidInput("请在新的本地目录加入工作空间".into()));
        }
        let existing = self
            .transport
            .list_prefix(&self.layout.device_deltas_prefix(&self.device_id))
            .await?;
        if existing.iter().any(|entry| !entry.is_dir) {
            return Err(duplicate_device());
        }
        let initial = self.restore_snapshot(db, clock, true).await?.unwrap_or(0);
        let mut report = self.pull_deltas(db, clock).await?;
        report.pulled_ops += initial;
        if report.pulled_ops == 0 || db.get_kv(cn_storage::KV_WORKSPACE_PROFILE)?.is_none() {
            return Err(AppError::InvalidInput(
                "云端数据不完整，请在原设备完成一次同步后重试".into(),
            ));
        }
        // Even when originals are fetched lazily, check each live attachment
        // still exists remotely. Eager downloads have already been verified.
        if self.options.lazy_attachments {
            for blob_id in db.referenced_blob_ids()? {
                if blob_file_path(&self.workspace_dir, &blob_id)?.is_file() {
                    continue;
                }
                let path = self.layout.blob_path(&blob_id)?;
                if self.transport.head_object(&path).await?.is_none() {
                    return Err(AppError::NotFound("云端缺少附件，请在原设备重新同步".into()));
                }
            }
        }
        report.completed_at = now_ms();
        save_local_sync_state(
            db,
            &crate::LocalSyncState {
                last_synced_at: Some(report.completed_at),
                ..Default::default()
            },
        )?;
        Ok(report)
    }

    async fn pull_deltas(&self, db: &VaultDb, hlc_clock: &HlcClock) -> AppResult<SyncReport> {
        let mut downloaded_blobs: u64 = 0;
        let mut pulled_ops: u64 = 0;
        let mut conflicts: Vec<SyncConflictInfo> = Vec::new();
        let peer_packs = self.discover_peer_delta_packs().await?;
        let mut pending_packs: Vec<DeltaPackRef> = Vec::new();
        for (peer_id, mut packs) in peer_packs {
            packs.sort_by_key(|p| p.seq);
            let last_seq = db
                .get_sync_cursor(&peer_id)?
                .map(|c| c.last_pack_seq)
                .unwrap_or(0);
            let mut cursor = last_seq as u64;
            let mut causal_hlc = String::new();
            for mut pack in packs {
                if pack.seq <= last_seq as u64 { continue; }
                if pack.seq != cursor + 1 || pack.seq > i64::MAX as u64 {
                    return Err(AppError::SyncTransportError(format!(
                        "设备 {peer_id} 的同步包缺失或重复，预计序号 {}，收到 {}。请重试或从完整快照恢复。",
                        cursor + 1, pack.seq
                    )));
                }
                // A backfill can have an older HLC than the preceding pack.
                // Sort on the running maximum without ever reordering one peer.
                cursor = pack.seq;
                causal_hlc = causal_hlc.max(pack.hlc);
                pack.hlc = causal_hlc.clone();
                pending_packs.push(pack);
            }
        }

        // Apply remote packs in global causal HLC order (with deterministic tie-breakers)
        pending_packs.sort_by(|a, b| {
            a.hlc
                .cmp(&b.hlc)
                .then_with(|| a.device_id.cmp(&b.device_id))
                .then_with(|| a.seq.cmp(&b.seq))
        });

        for pack_ref in pending_packs {
            let raw_bytes = self.transport.get_object(&pack_ref.path).await?.ok_or_else(|| {
                AppError::SyncTransportError(format!(
                    "设备 {} 的同步包 {} 暂不可用，请重试", pack_ref.device_id, pack_ref.seq
                ))
            })?;
            let pack = decode_delta_pack(
                &self.workspace_id,
                &pack_ref.device_id,
                pack_ref.seq,
                &raw_bytes,
                &self.keys.sync_key,
            )?;

            hlc_clock.observe(&pack.max_hlc);
            let outcomes = db.apply_remote_batch(
                &pack.device_id,
                pack.seq as i64,
                &pack.max_hlc,
                &pack.ops,
                hlc_clock,
            )?;

            pulled_ops += pack.ops.len() as u64;
            for outcome in outcomes {
                if let Some(conflict) = outcome.conflict {
                    conflicts.push(conflict);
                }
            }

        }

        // Apply permanent deletions before downloading any orphaned attachments.
        let orphaned = db.purge_expired_trash(hlc_clock)?;
        cn_storage::shred_blob_files(&self.workspace_dir, &orphaned)?;

        // Cursors commit with the rows. A failed download must be retried even
        // on a later cycle with no new packs. Ignore already deleted attachments.
        for id in db.required_attachment_files(!self.options.lazy_attachments)? {
            if self.download_blob_if_missing(&id).await? {
                downloaded_blobs += 1;
            }
        }

        Ok(SyncReport {
            workspace_id: self.workspace_id.clone(),
            pushed_ops: 0,
            pulled_ops,
            uploaded_blobs: 0,
            downloaded_blobs,
            conflicts,
            completed_at: now_ms(),
        })
    }

    /// Download an encrypted `.cnblob` on demand (for mobile lazy attachment loading) into the
    /// local workspace blob pool without decrypting it.
    pub async fn fetch_blob_on_demand(&self, blob_id: &str) -> AppResult<PathBuf> {
        let local_path = blob_file_path(&self.workspace_dir, blob_id)?;
        if local_path.exists() {
            return Ok(local_path);
        }
        let remote_path = self.layout.blob_path(blob_id)?;
        let Some(data) = self.transport.get_object(&remote_path).await? else {
            return Err(AppError::NotFound(format!(
                "remote encrypted blob '{blob_id}' not found"
            )));
        };
        self.cache_download(&local_path, blob_id, &data)?;
        Ok(local_path)
    }

    /// Fetch a byte range directly from a remote encrypted `.cnblob` (supports streaming Range
    /// decryption for large PDFs/videos on mobile without downloading the entire file).
    pub async fn fetch_blob_range_remote(
        &self,
        blob_id: &str,
        start: u64,
        end: u64,
    ) -> AppResult<Bytes> {
        let remote_path = self.layout.blob_path(blob_id)?;
        self.transport.get_object_range(&remote_path, start, end).await
    }

    /// Generate and upload an encrypted `.cnsnap` full workspace snapshot to accelerate onboarding
    /// of new devices.
    pub async fn create_remote_snapshot(
        &self,
        db: &VaultDb,
        hlc_clock: &HlcClock,
    ) -> AppResult<String> {
        self.ensure_remote_vault_meta().await?;
        let local_state = load_local_sync_state(db)?;
        let hlc = hlc_clock.tick();

        let (ops, mut cursors) = collect_full_workspace_snapshot(db, &self.device_id)?;
        // A live edit may have inserted a file between the push and snapshot phases.
        // Never publish a snapshot with an attachment that is absent remotely.
        for id in collect_referenced_blobs(&ops) {
            self.upload_blob_if_missing(&id).await?;
        }

        // Include self cursor so new devices restoring from this snapshot skip our already-merged packs
        if local_state.last_pushed_seq > 0 {
            cursors.retain(|c| c.remote_device_id != self.device_id);
            cursors.push(SyncCursorRecord {
                remote_device_id: self.device_id.clone(),
                last_pack_seq: local_state.last_pushed_seq as i64,
                last_pack_hlc: hlc.clone(),
                updated_at: now_ms(),
            });
        }

        let payload = RemoteSnapshotPayload {
            format_version: SNAPSHOT_FORMAT_VERSION,
            workspace_id: self.workspace_id.clone(),
            device_id: self.device_id.clone(),
            hlc: hlc.clone(),
            created_at: now_ms(),
            cursors,
            ops,
        };

        let encrypted = encode_remote_snapshot(&payload, &self.keys.sync_key)?;
        let remote_path = self.layout.snapshot_path(&hlc, &self.device_id);
        self.transport.put_object(&remote_path, encrypted, true).await?;
        Ok(remote_path)
    }

    /// Discover the latest encrypted `.cnsnap` remote snapshot and restore it into `db`.
    /// Returns `Ok(Some(applied_ops_count))` if a snapshot existed, or `Ok(None)` if none found.
    pub async fn restore_from_remote_snapshot(
        &self,
        db: &VaultDb,
        hlc_clock: &HlcClock,
    ) -> AppResult<Option<u64>> {
        self.restore_snapshot(db, hlc_clock, false).await
    }

    async fn restore_snapshot(
        &self,
        db: &VaultDb,
        hlc_clock: &HlcClock,
        joining: bool,
    ) -> AppResult<Option<u64>> {
        let entries = self
            .transport
            .list_prefix(&self.layout.snapshots_prefix())
            .await?;
        let mut snaps: Vec<_> = entries
            .iter()
            .filter(|e| !e.is_dir)
            .filter_map(|e| self.layout.parse_snapshot_path(&e.path))
            .collect();
        if snaps.is_empty() {
            return Ok(None);
        }
        if joining && snaps.iter().any(|snap| snap.device_id == self.device_id) {
            return Err(duplicate_device());
        }
        snaps.sort_by(|a, b| a.hlc.cmp(&b.hlc).then_with(|| a.device_id.cmp(&b.device_id)));
        let latest = snaps.pop().expect("non-empty snapshots");

        let Some(raw) = self.transport.get_object(&latest.path).await? else {
            if joining {
                return Err(AppError::NotFound("最新云端快照暂时不可用，请重试".into()));
            }
            return Ok(None);
        };
        let snap = decode_remote_snapshot(
            &self.workspace_id,
            &latest.device_id,
            &latest.hlc,
            &raw,
            &self.keys.sync_key,
        )?;

        if joining
            && (snap.device_id == self.device_id
                || snap.cursors.iter().any(|cursor| cursor.remote_device_id == self.device_id))
        {
            return Err(duplicate_device());
        }
        hlc_clock.observe(&snap.hlc);

        let applied = db.apply_remote_snapshot(
            &snap.ops, &snap.cursors, &self.device_id, hlc_clock,
        )?;
        if joining {
            // Pull the tail first. The final set of live attachments may be
            // smaller than the one referenced by this historical snapshot.
            return Ok(Some(applied));
        }
        let mut thumbs: BTreeSet<String> = BTreeSet::new();
        let mut blobs: BTreeSet<String> = BTreeSet::new();

        collect_attachment_blobs_split(&snap.ops, &mut thumbs, &mut blobs);

        for thumb_id in thumbs {
            let _ = self.download_blob_if_missing(&thumb_id).await?;
        }
        if !self.options.lazy_attachments {
            for blob_id in blobs {
                let _ = self.download_blob_if_missing(&blob_id).await?;
            }
        }

        Ok(Some(applied))
    }

    /// Compute current [`SyncStatus`] snapshot for UI reporting.
    pub fn get_sync_status(&self, db: &VaultDb, provider: SyncProviderKind) -> AppResult<SyncStatus> {
        let pending_ops_count = db.count_unpushed_ops()?;
        let local_state = load_local_sync_state(db)?;
        let state = if local_state.last_error.is_some() {
            SyncStateKind::Error
        } else {
            SyncStateKind::Idle
        };
        Ok(SyncStatus {
            workspace_id: self.workspace_id.clone(),
            provider,
            state,
            pending_ops_count,
            last_synced_at: local_state.last_synced_at,
            last_error: local_state.last_error,
            conflicts: db.list_sync_conflicts()?,
        })
    }

    async fn ensure_remote_vault_meta(&self) -> AppResult<()> {
        let local_meta = self.workspace_dir.join("vault.meta");
        if !local_meta.exists() {
            return Ok(());
        }
        let remote_path = self.layout.vault_meta_path();
        if self.transport.head_object(&remote_path).await?.is_some() {
            return Ok(());
        }
        let raw = fs::read(&local_meta)?;
        // Best-effort put (ignore 412 race if another device uploaded simultaneously)
        if let Err(err) = self
            .transport
            .put_object(&remote_path, Bytes::from(raw), true)
            .await
        {
            if self.transport.head_object(&remote_path).await?.is_none() {
                return Err(err);
            }
        }
        Ok(())
    }

    async fn next_push_seq(&self, local_last_seq: u64) -> AppResult<u64> {
        // A PUT can succeed remotely while its acknowledgement is lost.
        // Never reuse that sequence number with another payload.
        let entries = self
            .transport
            .list_prefix(&self.layout.device_deltas_prefix(&self.device_id))
            .await?;
        let remote_max = entries
            .iter()
            .filter_map(|e| self.layout.parse_delta_pack_path(&e.path))
            .map(|p| p.seq)
            .max()
            .unwrap_or(0);
        if remote_max < local_last_seq || remote_max >= i64::MAX as u64 {
            return Err(AppError::SyncTransportError("同步目标缺少本机已上传的历史，请核对云端目录并重试".into()));
        }
        Ok(remote_max + 1)
    }

    /// Discover all peer `.cnpack` files. Supports both flat S3 recursive listings and
    /// hierarchical WebDAV `Depth: 1` listings.
    async fn discover_peer_delta_packs(&self) -> AppResult<BTreeMap<String, Vec<DeltaPackRef>>> {
        let mut by_peer: BTreeMap<String, Vec<DeltaPackRef>> = BTreeMap::new();
        let mut dir_peers: BTreeSet<String> = BTreeSet::new();

        let top_entries = self
            .transport
            .list_prefix(&self.layout.devices_prefix())
            .await?;

        for entry in top_entries {
            if !entry.is_dir {
                if let Some(pack_ref) = self.layout.parse_delta_pack_path(&entry.path) {
                    if pack_ref.device_id != self.device_id {
                        by_peer
                            .entry(pack_ref.device_id.clone())
                            .or_default()
                            .push(pack_ref);
                    }
                }
            } else if let Some(dev_id) = self.layout.parse_device_dir_entry(&entry.path) {
                if dev_id != self.device_id {
                    dir_peers.insert(dev_id);
                }
            }
        }

        // For WebDAV Depth: 1 servers, list each peer's `deltas/` subdirectory
        for peer_id in dir_peers {
            if by_peer.contains_key(&peer_id) {
                continue;
            }
            let delta_entries = self
                .transport
                .list_prefix(&self.layout.device_deltas_prefix(&peer_id))
                .await?;
            for entry in delta_entries {
                if !entry.is_dir {
                    if let Some(pack_ref) = self.layout.parse_delta_pack_path(&entry.path) {
                        if pack_ref.device_id != self.device_id {
                            by_peer
                                .entry(pack_ref.device_id.clone())
                                .or_default()
                                .push(pack_ref);
                        }
                    }
                }
            }
        }

        Ok(by_peer)
    }

    /// Content-deduplicated fast-upload: `HEAD` remote first; if absent, upload raw local `.cnblob`.
    async fn upload_blob_if_missing(&self, blob_id: &str) -> AppResult<bool> {
        let local_path = blob_file_path(&self.workspace_dir, blob_id)?;
        let remote_path = self.layout.blob_path(blob_id)?;
        if self.transport.head_object(&remote_path).await?.is_some() {
            return Ok(false);
        }
        let raw_cipher = fs::read(&local_path)?;
        match self
            .transport
            .put_object(&remote_path, Bytes::from(raw_cipher), true)
            .await
        {
            Ok(()) => Ok(true),
            Err(err) => {
                // If another device uploaded this content-addressed blob concurrently, treat as dedup hit
                if self.transport.head_object(&remote_path).await?.is_some() {
                    Ok(false)
                } else {
                    Err(err)
                }
            }
        }
    }

    async fn download_blob_if_missing(&self, blob_id: &str) -> AppResult<bool> {
        let local_path = blob_file_path(&self.workspace_dir, blob_id)?;
        if local_path.exists() {
            return Ok(false);
        }
        let remote_path = self.layout.blob_path(blob_id)?;
        let data = self.transport.get_object(&remote_path).await?.ok_or_else(|| {
            AppError::SyncTransportError("云端缺少附件，后续同步将重试".into())
        })?;
        self.cache_download(&local_path, blob_id, &data)?;
        Ok(true)
    }

    // Never publish an incomplete or unauthenticated download to the blob pool.
    fn cache_download(&self, dest: &Path, blob_id: &str, data: &[u8]) -> AppResult<()> {
        let mut reader = std::io::Cursor::new(data);
        let size = cn_crypto::read_blob_header(&mut reader)?.plain_size;
        let mut start = 0;
        loop {
            let end = size.min(start + 1024 * 1024);
            cn_crypto::decrypt_blob_range_reader(
                &mut reader, data.len() as u64, &self.workspace_id, blob_id,
                &self.keys.blob_master_key, start, end,
            )?;
            if end == size { break; }
            start = end;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        // Multiple media range requests may complete together.
        let tmp = dest.with_extension(format!("{}.dl.tmp", new_id()));
        let result = (|| -> std::io::Result<()> {
            let mut f = fs::File::create_new(&tmp)?;
            f.write_all(data)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, dest)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
            if !dest.is_file() { result?; }
        }
        Ok(())
    }
}

fn collect_referenced_blobs(ops: &[SyncOpRecord]) -> BTreeSet<String> {
    let mut blobs = BTreeSet::new();
    for op in ops {
        if op.entity_type == "attachment" && op.op_type != "delete" {
            if let Ok(val) = serde_json::from_str::<Value>(&op.payload_json) {
                if let Some(bid) = val.get("blob_id").and_then(|v| v.as_str()) {
                    if !bid.is_empty() {
                        blobs.insert(bid.to_string());
                    }
                }
                if let Some(tid) = val.get("thumb_blob_id").and_then(|v| v.as_str()) {
                    if !tid.is_empty() {
                        blobs.insert(tid.to_string());
                    }
                }
            }
        }
    }
    blobs
}

fn collect_attachment_blobs_split(
    ops: &[SyncOpRecord],
    thumbs: &mut BTreeSet<String>,
    blobs: &mut BTreeSet<String>,
) {
    for op in ops {
        if op.entity_type == "attachment" && op.op_type != "delete" {
            if let Ok(val) = serde_json::from_str::<Value>(&op.payload_json) {
                if let Some(tid) = val.get("thumb_blob_id").and_then(|v| v.as_str()) {
                    if !tid.is_empty() {
                        thumbs.insert(tid.to_string());
                    }
                }
                if let Some(bid) = val.get("blob_id").and_then(|v| v.as_str()) {
                    if !bid.is_empty() {
                        blobs.insert(bid.to_string());
                    }
                }
            }
        }
    }
}

/// Export full workspace state as canonical `SyncOpRecord`s + `SyncCursorRecord`s for `.cnsnap`.
pub fn collect_full_workspace_snapshot(
    db: &VaultDb,
    device_id: &str,
) -> AppResult<(Vec<SyncOpRecord>, Vec<SyncCursorRecord>)> {
    db.with_conn(|connection| {
        let mut ops = Vec::new();
        let map_err = |e: rusqlite::Error| AppError::StorageError(e.to_string());
        // Keep cursors and all entity sets on the same SQLite read snapshot,
        // even when another open service writes through a separate connection.
        let tx = connection.unchecked_transaction().map_err(map_err)?;
        let conn = &*tx;
        let cursors = VaultDb::sync_cursors_in_conn(conn)?;

        // 1. Pages (all rows including deleted tombstones so deletes propagate)
        {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT
                        id, parent_id, order_key, node_type, title, icon, cover_json,
                        page_props_json, is_favorite, is_template, is_node_locked,
                        node_lock_meta_json, is_deleted, deleted_at, created_at, updated_at, hlc
                    FROM pages
                    ORDER BY created_at ASC
                    "#,
                )
                .map_err(map_err)?;
            let rows = stmt
                .query_map([], |r| {
                    let node_type_s: String = r.get(3)?;
                    let props_s: String = r.get(7)?;
                    let page_props: PageProps = serde_json::from_str(&props_s).unwrap_or_default();
                    Ok(PageMeta {
                        id: r.get(0)?,
                        parent_id: r.get(1)?,
                        order_key: r.get(2)?,
                        node_type: NodeType::from_db(&node_type_s),
                        title: r.get(4)?,
                        icon: r.get(5)?,
                        cover_json: r.get(6)?,
                        page_props,
                        is_favorite: r.get::<_, i64>(8)? != 0,
                        is_template: r.get::<_, i64>(9)? != 0,
                        is_node_locked: r.get::<_, i64>(10)? != 0,
                        node_lock_meta_json: r.get(11)?,
                        is_deleted: r.get::<_, i64>(12)? != 0,
                        deleted_at: r.get(13)?,
                        created_at: r.get(14)?,
                        updated_at: r.get(15)?,
                        hlc: r.get(16)?,
                    })
                })
                .map_err(map_err)?;

            for row in rows {
                let page = row.map_err(map_err)?;
                ops.push(SyncOpRecord {
                    op_id: new_id(),
                    hlc: page.hlc.clone(),
                    device_id: device_id.to_string(),
                    entity_type: "page".into(),
                    entity_id: page.id.clone(),
                    op_type: "upsert".into(),
                    base_hlc: None,
                    payload_json: serde_json::to_string(&page)?,
                    is_pushed: true,
                    created_at: page.updated_at,
                });
            }
        }

        cn_storage::databases::collect_database_snapshot(conn, device_id, &mut ops)?;

        // 2. Tags
        {
            let mut stmt = conn
                .prepare("SELECT id, name, color, created_at, hlc FROM tags ORDER BY created_at ASC")
                .map_err(map_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                })
                .map_err(map_err)?;
            for row in rows {
                let (id, name, color, created_at, hlc) = row.map_err(map_err)?;
                let payload = serde_json::json!({
                    "id": id,
                    "name": name,
                    "color": color,
                    "created_at": created_at,
                    "hlc": hlc,
                });
                ops.push(SyncOpRecord {
                    op_id: new_id(),
                    hlc,
                    device_id: device_id.to_string(),
                    entity_type: "tag".into(),
                    entity_id: id,
                    op_type: "upsert".into(),
                    base_hlc: None,
                    payload_json: payload.to_string(),
                    is_pushed: true,
                    created_at,
                });
            }
        }

        // Include actual assignments (also from pre-versioned vaults) and
        // empty sets. Tag deletion may have changed them since the last kv op.
        {
            let mut stmt = conn.prepare(
                "SELECT p.id, coalesce(k.hlc,p.hlc), coalesce(k.updated_at,p.updated_at),
                        json_object('page_id', p.id, 'tag_ids',
                            json_group_array(t.id) FILTER (WHERE t.id IS NOT NULL))
                 FROM pages p
                 LEFT JOIN workspace_kv k ON k.key = 'page_tags:' || p.id
                 LEFT JOIN page_tags pt ON pt.page_id = p.id
                 LEFT JOIN tags t ON t.id = pt.tag_id
                 WHERE k.key IS NOT NULL OR t.id IS NOT NULL
                 GROUP BY p.id"
            ).map_err(map_err)?;
            let rows = stmt.query_map([], |r| {
                Ok(SyncOpRecord {
                    op_id: new_id(),
                    hlc: r.get(1)?,
                    device_id: device_id.to_owned(),
                    entity_type: "kv".into(),
                    entity_id: format!("page_tags:{}", r.get::<_, String>(0)?),
                    op_type: "upsert".into(),
                    base_hlc: None,
                    payload_json: r.get(3)?,
                    is_pushed: true,
                    created_at: r.get(2)?,
                })
            }).map_err(map_err)?;
            for row in rows {
                ops.push(row.map_err(map_err)?);
            }
        }

        // 3. Blocks
        {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT
                        id, page_id, parent_id, order_key, block_type,
                        props_json, content_json, plain_text, is_deleted,
                        created_at, updated_at, hlc
                    FROM blocks
                    ORDER BY created_at ASC
                    "#,
                )
                .map_err(map_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(BlockRecord {
                        id: r.get(0)?,
                        page_id: r.get(1)?,
                        parent_id: r.get(2)?,
                        order_key: r.get(3)?,
                        block_type: r.get(4)?,
                        props_json: r.get(5)?,
                        content_json: r.get(6)?,
                        plain_text: r.get(7)?,
                        is_deleted: r.get::<_, i64>(8)? != 0,
                        created_at: r.get(9)?,
                        updated_at: r.get(10)?,
                        hlc: r.get(11)?,
                    })
                })
                .map_err(map_err)?;
            for row in rows {
                let block = row.map_err(map_err)?;
                ops.push(SyncOpRecord {
                    op_id: new_id(),
                    hlc: block.hlc.clone(),
                    device_id: device_id.to_string(),
                    entity_type: "block".into(),
                    entity_id: block.id.clone(),
                    op_type: "upsert".into(),
                    base_hlc: None,
                    payload_json: serde_json::to_string(&block)?,
                    is_pushed: true,
                    created_at: block.updated_at,
                });
            }
        }

        // 4. Attachments
        {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT
                        id, page_id, block_id, blob_id, thumb_blob_id,
                        original_name, mime_type, size_bytes, sha256_plain,
                        meta_json, is_deleted, created_at, hlc
                    FROM attachments
                    WHERE is_deleted = 0
                    ORDER BY created_at ASC
                    "#,
                )
                .map_err(map_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(serde_json::json!({
                        "id": r.get::<_, String>(0)?,
                        "page_id": r.get::<_, String>(1)?,
                        "block_id": r.get::<_, Option<String>>(2)?,
                        "blob_id": r.get::<_, String>(3)?,
                        "thumb_blob_id": r.get::<_, Option<String>>(4)?,
                        "original_name": r.get::<_, String>(5)?,
                        "mime_type": r.get::<_, String>(6)?,
                        "size_bytes": r.get::<_, i64>(7)?,
                        "sha256_plain": r.get::<_, String>(8)?,
                        "meta_json": r.get::<_, String>(9)?,
                        "is_deleted": r.get::<_, i64>(10)? != 0,
                        "created_at": r.get::<_, i64>(11)?,
                        "hlc": r.get::<_, String>(12)?,
                    }))
                })
                .map_err(map_err)?;
            for row in rows {
                let val = row.map_err(map_err)?;
                let id = val["id"].as_str().unwrap_or_default().to_string();
                let hlc = val["hlc"].as_str().unwrap_or_default().to_string();
                let created_at = val["created_at"].as_i64().unwrap_or(0);
                ops.push(SyncOpRecord {
                    op_id: new_id(),
                    hlc,
                    device_id: device_id.to_string(),
                    entity_type: "attachment".into(),
                    entity_id: id,
                    op_type: "upsert".into(),
                    base_hlc: None,
                    payload_json: val.to_string(),
                    is_pushed: true,
                    created_at,
                });
            }
        }

        // 5. Workspace KV (excluding device-local sync keys)
        {
            let mut stmt = conn
                .prepare("SELECT key, value_json, updated_at, hlc FROM workspace_kv WHERE hlc <> 'local' AND key NOT LIKE '%.local'")
                .map_err(map_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })
                .map_err(map_err)?;
            for row in rows {
                let (key, value_json, updated_at, hlc) = row.map_err(map_err)?;
                if key == KV_SYNC_CONFIG_LOCAL || key == KV_SYNC_STATE_LOCAL || key.starts_with("page_tags:")
                    || key.starts_with("local.") || key.ends_with(".local") {
                    continue;
                }
                let payload = serde_json::json!({
                    "key": key,
                    "value_json": value_json,
                    "updated_at": updated_at,
                    "hlc": hlc,
                });
                ops.push(SyncOpRecord {
                    op_id: new_id(),
                    hlc,
                    device_id: device_id.to_string(),
                    entity_type: "kv".into(),
                    entity_id: key,
                    op_type: "upsert".into(),
                    base_hlc: None,
                    payload_json: payload.to_string(),
                    is_pushed: true,
                    created_at: updated_at,
                });
            }
        }

        tx.commit().map_err(map_err)?;
        Ok((ops, cursors))
    })
}
