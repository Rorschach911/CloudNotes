//! Encrypted local sync configuration & state persistence inside SQLCipher `workspace_kv`.
//!
//! Security guarantee:
//! - Credentials (`password_or_secret`, `access_key_id`, `endpoint`) are stored ONLY inside
//!   SQLCipher-encrypted `vault.db` (and additionally AEAD-wrapped with `keys.sync_key`),
//!   NEVER in plaintext on disk.
//! - Stored directly into `workspace_kv` without emitting `sync_ops` so device-local sync
//!   configuration and sequence counters never pollute peer delta packs.

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use cn_core::{now_ms, AppError, AppResult, SyncConfigInput};
use cn_crypto::{decrypt_aead_packed, encrypt_aead_packed, VaultKeys};
use cn_storage::VaultDb;
use rusqlite::params;
use serde::{Deserialize, Serialize};

pub const KV_SYNC_CONFIG_LOCAL: &str = "sync.config.local";
pub const KV_SYNC_STATE_LOCAL: &str = "sync.state.local";

/// Device-local sync state stored inside SQLCipher `workspace_kv` (never pushed to peers).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalSyncState {
    pub last_pushed_seq: u64,
    pub last_synced_at: Option<i64>,
    pub last_error: Option<String>,
    pub packs_since_snapshot: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct EncryptedSyncConfigEnvelope {
    v: u32,
    ciphertext_b64: String,
}

fn config_aad(workspace_id: &str) -> String {
    format!("cn-v1-sync-cfg:{workspace_id}")
}

fn set_local_kv_no_sync_op(db: &VaultDb, key: &str, value_json: &str) -> AppResult<()> {
    let now = now_ms();
    db.with_tx(|tx| {
        tx.execute(
            r#"
            INSERT INTO workspace_kv (key, value_json, updated_at, hlc)
            VALUES (?1, ?2, ?3, 'local')
            ON CONFLICT(key) DO UPDATE SET
                value_json = excluded.value_json,
                updated_at = excluded.updated_at,
                hlc = excluded.hlc
            "#,
            params![key, value_json, now],
        )
        .map_err(|e| AppError::StorageError(e.to_string()))?;
        Ok(())
    })
}

pub use cn_core::SyncDevice;

/// Labels are local to this encrypted vault. A cursor is evidence of a
/// previous transfer only. The provider controls device credentials.
pub fn sync_devices(
    db: &VaultDb,
    local_id: &str,
    rename: Option<(String, String)>,
) -> AppResult<Vec<SyncDevice>> {
    const KEY: &str = "local.sync.device_names";
    let mut names: std::collections::BTreeMap<String, String> = db
        .get_kv(KEY)?
        .map(|raw| serde_json::from_str(&raw))
        .transpose()?
        .unwrap_or_default();
    let state = load_local_sync_state(db)?;
    let peers = db.list_sync_cursors()?;
    if let Some((id, name)) = rename {
        let label = name.trim();
        if (id != local_id && !peers.iter().any(|peer| peer.remote_device_id == id))
            || label.chars().count() > 48
            || label.chars().any(char::is_control)
        {
            return Err(AppError::InvalidInput("无效的设备标识或备注".into()));
        }
        if label.is_empty() {
            names.remove(&id);
        } else {
            names.insert(id, label.to_owned());
        }
        set_local_kv_no_sync_op(db, KEY, &serde_json::to_string(&names)?)?;
    }
    let mut devices = vec![SyncDevice {
        id: local_id.to_owned(),
        name: names.remove(local_id).unwrap_or_default(),
        local: true,
        sequence: state.last_pushed_seq,
        last_seen: state.last_synced_at,
    }];
    for peer in peers {
        if peer.remote_device_id == local_id {
            continue;
        }
        devices.push(SyncDevice {
            name: names.remove(&peer.remote_device_id).unwrap_or_default(),
            id: peer.remote_device_id,
            local: false,
            sequence: peer.last_pack_seq as u64,
            last_seen: Some(peer.updated_at),
        });
    }
    Ok(devices)
}

/// Persist `SyncConfigInput` encrypted inside `workspace_kv` (SQLCipher + `sync_key` AEAD).
pub fn save_sync_config(db: &VaultDb, keys: &VaultKeys, config: &SyncConfigInput) -> AppResult<()> {
    let plain = serde_json::to_vec(config)?;
    let aad = config_aad(db.workspace_id());
    let packed = encrypt_aead_packed(&keys.sync_key, &plain, aad.as_bytes())?;
    let env = EncryptedSyncConfigEnvelope {
        v: 1,
        ciphertext_b64: BASE64.encode(packed),
    };
    let json = serde_json::to_string(&env)?;
    set_local_kv_no_sync_op(db, KV_SYNC_CONFIG_LOCAL, &json)
}

/// Load and decrypt `SyncConfigInput` from SQLCipher `workspace_kv`.
pub fn load_sync_config(db: &VaultDb, keys: &VaultKeys) -> AppResult<Option<SyncConfigInput>> {
    let Some(raw) = db.get_kv(KV_SYNC_CONFIG_LOCAL)? else {
        return Ok(None);
    };
    let env: EncryptedSyncConfigEnvelope = serde_json::from_str(&raw)?;
    if env.v != 1 {
        return Err(AppError::CryptoIntegrityFailed(format!(
            "unsupported encrypted sync config version: {}",
            env.v
        )));
    }
    let packed = BASE64.decode(&env.ciphertext_b64).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("invalid sync config ciphertext base64: {e}"))
    })?;
    let aad = config_aad(db.workspace_id());
    let plain = decrypt_aead_packed(&keys.sync_key, &packed, aad.as_bytes())?;
    let cfg: SyncConfigInput = serde_json::from_slice(&plain)?;
    Ok(Some(cfg))
}

/// Remove stored sync configuration from `workspace_kv`.
pub fn clear_sync_config(db: &VaultDb) -> AppResult<()> {
    db.with_tx(|tx| {
        tx.execute(
            "DELETE FROM workspace_kv WHERE key = ?1",
            params![KV_SYNC_CONFIG_LOCAL],
        )
        .map_err(|e| AppError::StorageError(e.to_string()))?;
        Ok(())
    })
}

/// Load device-local sync progress metadata from `workspace_kv`.
pub fn load_local_sync_state(db: &VaultDb) -> AppResult<LocalSyncState> {
    match db.get_kv(KV_SYNC_STATE_LOCAL)? {
        Some(raw) => Ok(serde_json::from_str(&raw)?),
        None => Ok(LocalSyncState::default()),
    }
}

/// Persist device-local sync progress metadata into `workspace_kv` without emitting `sync_ops`.
pub fn save_local_sync_state(db: &VaultDb, state: &LocalSyncState) -> AppResult<()> {
    let json = serde_json::to_string(state)?;
    set_local_kv_no_sync_op(db, KV_SYNC_STATE_LOCAL, &json)
}
