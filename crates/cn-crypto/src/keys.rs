//! Domain-separated HKDF-SHA256 vault subkeys with `ZeroizeOnDrop` memory wiping.

use std::fmt;

use cn_core::AppResult;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::kdf::hkdf_sha256_32;

const INFO_DB_KEY: &[u8] = b"cn-v1-db-key";
const INFO_BLOB_MASTER_KEY: &[u8] = b"cn-v1-blob-master-key";
const INFO_SYNC_KEY: &[u8] = b"cn-v1-sync-key";
const INFO_NODE_WRAP_KEY: &[u8] = b"cn-v1-node-wrap-key";
const INFO_BLOB_FILE_KEY: &[u8] = b"cn-v1-blob";
const INFO_NODE_ITEM_KEY: &[u8] = b"cn-v1-node";

/// Domain-separated subkey bundle for an unlocked workspace vault (DESIGN-03 §2.1).
///
/// All key material is wiped from memory automatically when dropped.
/// `Debug` output strictly redacts all raw bytes.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct VaultKeys {
    pub dek: [u8; 32],
    pub db_key: [u8; 32],
    pub blob_master_key: [u8; 32],
    pub sync_key: [u8; 32],
    pub node_wrap_key: [u8; 32],
}

impl fmt::Debug for VaultKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultKeys")
            .field("dek", &"[REDACTED]")
            .field("db_key", &"[REDACTED]")
            .field("blob_master_key", &"[REDACTED]")
            .field("sync_key", &"[REDACTED]")
            .field("node_wrap_key", &"[REDACTED]")
            .finish()
    }
}

impl VaultKeys {
    /// Derive all domain-separated workspace subkeys from a 256-bit DEK via HKDF-SHA256.
    pub fn from_dek(dek: &[u8; 32]) -> AppResult<Self> {
        let db_key = hkdf_sha256_32(dek, None, INFO_DB_KEY)?;
        let blob_master_key = hkdf_sha256_32(dek, None, INFO_BLOB_MASTER_KEY)?;
        let sync_key = hkdf_sha256_32(dek, None, INFO_SYNC_KEY)?;
        let node_wrap_key = hkdf_sha256_32(dek, None, INFO_NODE_WRAP_KEY)?;
        Ok(Self {
            dek: *dek,
            db_key: *db_key,
            blob_master_key: *blob_master_key,
            sync_key: *sync_key,
            node_wrap_key: *node_wrap_key,
        })
    }

    /// 64 lowercase hex characters suitable for SQLCipher `PRAGMA key = "x'...'"`.
    pub fn db_key_hex(&self) -> Zeroizing<String> {
        Zeroizing::new(hex::encode(self.db_key))
    }

    /// Derive a per-attachment file encryption key:
    /// `HKDF-SHA256(ikm = blob_master_key, salt = blob_id, info = "cn-v1-blob")`.
    pub fn derive_file_key(&self, blob_id: &str) -> AppResult<Zeroizing<[u8; 32]>> {
        derive_file_key(&self.blob_master_key, blob_id)
    }

    /// Derive a per-node secondary encryption key from `node_wrap_key`.
    pub fn derive_node_key(&self, page_id: &str) -> AppResult<Zeroizing<[u8; 32]>> {
        hkdf_sha256_32(&self.node_wrap_key, Some(page_id.as_bytes()), INFO_NODE_ITEM_KEY)
    }
}

/// Derive a single-file `.cnblob` encryption key directly from `blob_master_key` and `blob_id`:
/// `HKDF-SHA256(ikm = blob_master_key, salt = blob_id, info = "cn-v1-blob")`.
pub fn derive_file_key(
    blob_master_key: &[u8; 32],
    blob_id: &str,
) -> AppResult<Zeroizing<[u8; 32]>> {
    hkdf_sha256_32(blob_master_key, Some(blob_id.as_bytes()), INFO_BLOB_FILE_KEY)
}
