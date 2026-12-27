//! Encrypted `.cnpack` delta bundle and `.cnsnap` remote snapshot codecs + op coalescing.

use std::collections::HashMap;

use bytes::Bytes;
use cn_core::{AppError, AppResult};
use cn_crypto::{decrypt_aead_packed, encrypt_aead_packed};
use cn_storage::{SyncCursorRecord, SyncOpRecord};
use serde::{Deserialize, Serialize};

pub const PACK_FORMAT_VERSION: u32 = 1;
pub const SNAPSHOT_FORMAT_VERSION: u32 = 1;
const ZSTD_LEVEL: i32 = 3;

/// Plaintext payload serialized inside an encrypted `.cnpack` delta bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaPackPayload {
    pub format_version: u32,
    pub workspace_id: String,
    pub device_id: String,
    pub seq: u64,
    pub max_hlc: String,
    pub created_at: i64,
    pub ops: Vec<SyncOpRecord>,
}

/// Plaintext payload serialized inside an encrypted `.cnsnap` periodic workspace snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteSnapshotPayload {
    pub format_version: u32,
    pub workspace_id: String,
    pub device_id: String,
    pub hlc: String,
    pub created_at: i64,
    pub cursors: Vec<SyncCursorRecord>,
    pub ops: Vec<SyncOpRecord>,
}

/// Canonical AAD binding for `.cnpack` (DESIGN-02 §5):
/// `cn-v1-pack:{workspace_id}:{device_id}:{seq}`
pub fn pack_aad(workspace_id: &str, device_id: &str, seq: u64) -> String {
    format!("cn-v1-pack:{workspace_id}:{device_id}:{seq}")
}

/// Canonical AAD binding for `.cnsnap`:
/// `cn-v1-snap:{workspace_id}:{device_id}:{hlc}`
pub fn snapshot_aad(workspace_id: &str, device_id: &str, hlc: &str) -> String {
    format!("cn-v1-snap:{workspace_id}:{device_id}:{hlc}")
}

/// Coalesce multiple unpushed `sync_ops` targeting the same `(entity_type, entity_id)`.
///
/// Rules:
/// - Preserves the **earliest `base_hlc`** so remote peers can detect offline concurrent conflicts
///   accurately even after many local edits.
/// - Preserves the **latest `payload_json` and `hlc`** for each entity.
/// - If a newly created `page` (`earliest.base_hlc == None`) is later soft-deleted in the same
///   unpushed batch, retains the latest `upsert` before the `delete` so foreign keys on `blocks`
///   remain satisfied on remote peers.
/// - Orders the output in FK-safe dependency phases:
///   1. `page` upserts (`hlc ASC`)
///   2. `tag` upserts and database definitions (including soft-deleted parents)
///   3. `block`, `attachment`, database fields, views, rows and `kv` upserts (`hlc ASC`)
///   4. `delete` ops (non-page deletes before `page` deletes, `hlc ASC`)
///
/// Returns `(coalesced_ops, all_source_op_ids)`.
pub fn coalesce_sync_ops(ops: Vec<SyncOpRecord>) -> (Vec<SyncOpRecord>, Vec<String>) {
    let source_op_ids: Vec<String> = ops.iter().map(|o| o.op_id.clone()).collect();
    if ops.is_empty() {
        return (Vec::new(), source_op_ids);
    }

    struct EntityGroup {
        earliest_base_hlc: Option<String>,
        latest_upsert: Option<SyncOpRecord>,
        latest: SyncOpRecord,
    }

    let mut groups: HashMap<(String, String), EntityGroup> = HashMap::new();

    for op in ops {
        let key = (op.entity_type.clone(), op.entity_id.clone());
        match groups.get_mut(&key) {
            None => {
                let latest_upsert = if op.op_type != "delete" {
                    Some(op.clone())
                } else {
                    None
                };
                groups.insert(
                    key,
                    EntityGroup {
                        earliest_base_hlc: op.base_hlc.clone(),
                        latest_upsert,
                        latest: op,
                    },
                );
            }
            Some(group) => {
                if op.op_type != "delete" {
                    group.latest_upsert = Some(op.clone());
                }
                if op.hlc >= group.latest.hlc {
                    group.latest = op;
                }
            }
        }
    }

    let mut coalesced = Vec::with_capacity(groups.len());
    for ((entity_type, _entity_id), group) in groups {
        if entity_type == "page"
            && group.latest.op_type == "delete"
            && group.earliest_base_hlc.is_none()
        {
            // Keep the initial upsert so remote peers create the page row before applying blocks/tombstone
            if let Some(mut upsert_op) = group.latest_upsert {
                upsert_op.base_hlc = None;
                coalesced.push(upsert_op);
            }
            coalesced.push(group.latest);
        } else {
            let mut merged = group.latest;
            // Both peers may create the same warning independently. A resolution
            // before its first push still targets that deterministic warning.
            if !(entity_type == "block" && merged.op_type == "delete"
                && merged.entity_id.starts_with("conflict-")) {
                merged.base_hlc = group.earliest_base_hlc;
            }
            coalesced.push(merged);
        }
    }

    coalesced.sort_by(|a, b| {
        entity_apply_phase(a)
            .cmp(&entity_apply_phase(b))
            .then_with(|| a.hlc.cmp(&b.hlc))
            .then_with(|| a.op_id.cmp(&b.op_id))
    });

    (coalesced, source_op_ids)
}

fn entity_apply_phase(op: &SyncOpRecord) -> u8 {
    // Even a deleted database has child tombstones with live foreign keys.
    if op.entity_type == "database" {
        return 1;
    }
    if op.op_type == "delete" {
        match op.entity_type.as_str() {
            "page" => 5,
            _ => 4,
        }
    } else {
        match op.entity_type.as_str() {
            "page" => 0,
            "tag" => 1,
            "block" => 2,
            "attachment" | "database_field" | "database_view" | "database_row" => 2,
            "kv" => 3,
            _ => 3,
        }
    }
}

/// Serialize -> Zstd compress -> AES-256-GCM encrypt a `.cnpack` delta bundle.
pub fn encode_delta_pack(payload: &DeltaPackPayload, sync_key: &[u8; 32]) -> AppResult<Bytes> {
    let json = serde_json::to_vec(payload)?;
    let compressed = zstd::encode_all(json.as_slice(), ZSTD_LEVEL)
        .map_err(|e| AppError::StorageError(format!("delta pack zstd compress failed: {e}")))?;
    let aad = pack_aad(&payload.workspace_id, &payload.device_id, payload.seq);
    let encrypted = encrypt_aead_packed(sync_key, &compressed, aad.as_bytes())?;
    Ok(Bytes::from(encrypted))
}

/// Decrypt (verifying AEAD tag + AAD) -> Zstd decompress -> deserialize a `.cnpack` delta bundle.
pub fn decode_delta_pack(
    workspace_id: &str,
    device_id: &str,
    seq: u64,
    ciphertext: &[u8],
    sync_key: &[u8; 32],
) -> AppResult<DeltaPackPayload> {
    let aad = pack_aad(workspace_id, device_id, seq);
    let compressed = decrypt_aead_packed(sync_key, ciphertext, aad.as_bytes())?;
    let json = zstd::decode_all(compressed.as_slice()).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("delta pack zstd decompress failed: {e}"))
    })?;
    let payload: DeltaPackPayload = serde_json::from_slice(&json).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("delta pack json parse failed: {e}"))
    })?;
    if payload.format_version != PACK_FORMAT_VERSION {
        return Err(AppError::CryptoIntegrityFailed(format!(
            "unsupported delta pack format_version: {}",
            payload.format_version
        )));
    }
    if payload.workspace_id != workspace_id
        || payload.device_id != device_id
        || payload.seq != seq
    {
        return Err(AppError::CryptoIntegrityFailed(
            "delta pack metadata mismatch against path AAD".to_string(),
        ));
    }
    Ok(payload)
}

/// Serialize -> Zstd compress -> AES-256-GCM encrypt a `.cnsnap` remote snapshot.
pub fn encode_remote_snapshot(
    payload: &RemoteSnapshotPayload,
    sync_key: &[u8; 32],
) -> AppResult<Bytes> {
    let json = serde_json::to_vec(payload)?;
    let compressed = zstd::encode_all(json.as_slice(), ZSTD_LEVEL)
        .map_err(|e| AppError::StorageError(format!("snapshot zstd compress failed: {e}")))?;
    let aad = snapshot_aad(&payload.workspace_id, &payload.device_id, &payload.hlc);
    let encrypted = encrypt_aead_packed(sync_key, &compressed, aad.as_bytes())?;
    Ok(Bytes::from(encrypted))
}

/// Decrypt (verifying AEAD tag + AAD) -> Zstd decompress -> deserialize a `.cnsnap` remote snapshot.
pub fn decode_remote_snapshot(
    workspace_id: &str,
    device_id: &str,
    hlc: &str,
    ciphertext: &[u8],
    sync_key: &[u8; 32],
) -> AppResult<RemoteSnapshotPayload> {
    let aad = snapshot_aad(workspace_id, device_id, hlc);
    let compressed = decrypt_aead_packed(sync_key, ciphertext, aad.as_bytes())?;
    let json = zstd::decode_all(compressed.as_slice()).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("snapshot zstd decompress failed: {e}"))
    })?;
    let payload: RemoteSnapshotPayload = serde_json::from_slice(&json).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("snapshot json parse failed: {e}"))
    })?;
    if payload.format_version != SNAPSHOT_FORMAT_VERSION {
        return Err(AppError::CryptoIntegrityFailed(format!(
            "unsupported snapshot format_version: {}",
            payload.format_version
        )));
    }
    if payload.workspace_id != workspace_id
        || payload.device_id != device_id
        || payload.hlc != hlc
    {
        return Err(AppError::CryptoIntegrityFailed(
            "snapshot metadata mismatch against path AAD".to_string(),
        ));
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_op(
        op_id: &str,
        hlc: &str,
        entity_type: &str,
        entity_id: &str,
        op_type: &str,
        base_hlc: Option<&str>,
        payload: &str,
    ) -> SyncOpRecord {
        SyncOpRecord {
            op_id: op_id.into(),
            hlc: hlc.into(),
            device_id: "deva".into(),
            entity_type: entity_type.into(),
            entity_id: entity_id.into(),
            op_type: op_type.into(),
            base_hlc: base_hlc.map(|s| s.into()),
            payload_json: payload.into(),
            is_pushed: false,
            created_at: 1000,
        }
    }

    #[test]
    fn test_coalesce_preserves_earliest_base_hlc_and_latest_payload() {
        let ops = vec![
            make_op("o1", "0001-0001-deva", "block", "b1", "upsert", Some("0000-0001-devb"), "{\"v\":1}"),
            make_op("o2", "0001-0002-deva", "block", "b1", "upsert", Some("0001-0001-deva"), "{\"v\":2}"),
            make_op("o3", "0001-0003-deva", "block", "b1", "upsert", Some("0001-0002-deva"), "{\"v\":3}"),
            make_op("o4", "0001-0004-deva", "page", "p1", "upsert", None, "{\"title\":\"P\"}"),
        ];
        let (coalesced, ids) = coalesce_sync_ops(ops);
        assert_eq!(ids, vec!["o1", "o2", "o3", "o4"]);
        assert_eq!(coalesced.len(), 2);
        // Page upsert ordered before block upsert
        assert_eq!(coalesced[0].entity_type, "page");
        assert_eq!(coalesced[1].entity_type, "block");
        assert_eq!(coalesced[1].base_hlc.as_deref(), Some("0000-0001-devb"));
        assert_eq!(coalesced[1].hlc, "0001-0003-deva");
        assert_eq!(coalesced[1].payload_json, "{\"v\":3}");
    }

    #[test]
    fn test_delta_pack_roundtrip_and_aad_tamper_rejection() {
        let key = [0x42u8; 32];
        let payload = DeltaPackPayload {
            format_version: PACK_FORMAT_VERSION,
            workspace_id: "ws1".into(),
            device_id: "deva".into(),
            seq: 7,
            max_hlc: "0001-0001-deva".into(),
            created_at: 12345,
            ops: vec![make_op("o1", "0001-0001-deva", "page", "p1", "upsert", None, "{}")],
        };
        let enc = encode_delta_pack(&payload, &key).unwrap();
        let dec = decode_delta_pack("ws1", "deva", 7, &enc, &key).unwrap();
        assert_eq!(dec.ops.len(), 1);
        assert_eq!(dec.seq, 7);

        // Wrong seq in AAD must fail AEAD check
        assert!(decode_delta_pack("ws1", "deva", 8, &enc, &key).is_err());
        // Wrong key must fail
        assert!(decode_delta_pack("ws1", "deva", 7, &enc, &[0x99u8; 32]).is_err());
        // Tampered byte must fail
        let mut tampered = enc.to_vec();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert!(decode_delta_pack("ws1", "deva", 7, &tampered, &key).is_err());
    }
}
