//! CloudNotes cryptography engine (`cn-crypto`).
//!
//! Responsible for:
//! - Argon2id KDF (`m=64MiB, t=3, p=2`, version 19, 32-byte random salt)
//! - Envelope encryption (`vault.meta`, AAD-bound DEK wrapping, instant master password rotation)
//! - HKDF-SHA256 domain-separated subkeys (`DB_KEY`, `BLOB_MASTER_KEY`, `SYNC_KEY`, `NODE_WRAP_KEY`)
//! - 24-word BIP-39 offline recovery kit
//! - 64 KiB chunked streaming AEAD `.cnblob` container with O(1) HTTP Range random access
//! - Symmetric AES-256-GCM AEAD + HMAC-SHA256 helpers for `.cnpack` sync bundles & metadata integrity
//! - Secure file wiping (`secure_wipe_file` / `secure_wipe_dir`) and `zeroize` memory wiping

pub mod aead;
pub mod blob;
pub mod kdf;
pub mod keys;
pub mod recovery;
pub mod vault;
pub mod wipe;

pub use aead::{
    decrypt_aead, decrypt_aead_packed, encrypt_aead, encrypt_aead_packed, encrypt_aead_with_nonce,
    generate_nonce, hmac_sha256, unwrap_key_32, unwrap_secret_bytes, verify_hmac_sha256,
    wrap_key_32, wrap_secret_bytes, WrappedKey, AES_GCM_NONCE_LEN, AES_GCM_TAG_LEN,
};
pub use blob::{
    compute_blob_context_hash, decrypt_blob_all, decrypt_blob_file_all, decrypt_blob_http_range,
    decrypt_blob_range, decrypt_blob_range_reader, decrypt_blob_reader_all, encrypt_blob_bytes,
    encrypt_blob_file, encrypt_blob_reader, read_blob_header, read_blob_header_from_file,
    BlobEncryptStats, BlobHeader, CNBLOB_DEFAULT_CHUNK_EXP, CNBLOB_DEFAULT_CHUNK_SIZE,
    CNBLOB_DEFAULT_ENC_CHUNK_SIZE, CNBLOB_HEADER_SIZE, CNBLOB_MAGIC,
};
pub use cn_core::{AppError, AppResult, KeyMode};
pub use kdf::{
    derive_kek_from_recovery_entropy, derive_kek_password, generate_random_key_32,
    generate_random_salt, hkdf_sha256_32, KdfParams, DEFAULT_ARGON2_ALGORITHM,
    DEFAULT_ARGON2_VERSION, DEFAULT_M_COST_KIB, DEFAULT_P_COST, DEFAULT_T_COST, SALT_LEN,
};
pub use keys::{derive_file_key, VaultKeys};
pub use recovery::{
    derive_recovery_kek, generate_recovery_challenge_indices, generate_recovery_words,
    validate_recovery_words, verify_recovery_challenge, RECOVERY_WORD_COUNT,
};
pub use vault::{
    dek_password_aad, dek_recovery_aad, write_bytes_atomic, VaultMeta, CIPHER_SUITE_AES_256_GCM,
    VAULT_META_FORMAT_VERSION,
};
pub use wipe::{secure_wipe_dir, secure_wipe_file};
