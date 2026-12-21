//! CloudNotes cryptography engine (`cn-crypto`).
//!
//! Responsible for:
//! - Argon2id KDF (m=64MiB, t=3, p=2)
//! - Envelope encryption (`vault.meta`, AAD-bound DEK wrapping)
//! - HKDF-SHA256 domain-separated subkeys (DB_KEY, BLOB_MASTER_KEY, SYNC_KEY, NODE_WRAP_KEY)
//! - 24-word BIP-39 offline recovery kit
//! - 64 KiB chunked streaming AEAD `.cnblob` container with HTTP Range random access
//! - Strict `zeroize` memory wiping for all key material

pub use cn_core::{AppError, AppResult};
