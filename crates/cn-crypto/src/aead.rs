//! Symmetric AES-256-GCM AEAD and HMAC-SHA256 primitives.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use cn_core::{AppError, AppResult};
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub const AES_GCM_NONCE_LEN: usize = 12;
pub const AES_GCM_TAG_LEN: usize = 16;

type HmacSha256 = Hmac<Sha256>;

/// AES-256-GCM wrapped secret / key payload (matches DESIGN-03 §3.1 JSON schema).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrappedKey {
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

/// Generate a random 12-byte AES-GCM nonce.
pub fn generate_nonce() -> [u8; AES_GCM_NONCE_LEN] {
    let mut nonce = [0u8; AES_GCM_NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    nonce
}

/// Encrypt `plaintext` with AES-256-GCM using a fresh random 12-byte nonce and caller-provided AAD.
/// Returns `(nonce, ciphertext_with_tag)`.
pub fn encrypt_aead(
    key: &[u8; 32],
    plaintext: &[u8],
    aad: &[u8],
) -> AppResult<([u8; AES_GCM_NONCE_LEN], Vec<u8>)> {
    let nonce = generate_nonce();
    let ciphertext = encrypt_aead_with_nonce(key, &nonce, plaintext, aad)?;
    Ok((nonce, ciphertext))
}

/// Encrypt `plaintext` with AES-256-GCM using an explicit 12-byte nonce and AAD.
pub fn encrypt_aead_with_nonce(
    key: &[u8; 32],
    nonce: &[u8; AES_GCM_NONCE_LEN],
    plaintext: &[u8],
    aad: &[u8],
) -> AppResult<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| AppError::CryptoIntegrityFailed(format!("invalid AES-256 key: {e}")))?;
    cipher
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| AppError::CryptoIntegrityFailed("AES-256-GCM encryption failed".to_string()))
}

/// Decrypt `ciphertext` (including 16-byte GCM tag) using AES-256-GCM and AAD.
/// Returns `AppError::CryptoIntegrityFailed` on any authentication failure.
pub fn decrypt_aead(
    key: &[u8; 32],
    nonce: &[u8; AES_GCM_NONCE_LEN],
    ciphertext: &[u8],
    aad: &[u8],
) -> AppResult<Zeroizing<Vec<u8>>> {
    if ciphertext.len() < AES_GCM_TAG_LEN {
        return Err(AppError::CryptoIntegrityFailed(
            "AEAD ciphertext shorter than GCM tag".to_string(),
        ));
    }
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| AppError::CryptoIntegrityFailed(format!("invalid AES-256 key: {e}")))?;
    let plain = cipher
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| {
            AppError::CryptoIntegrityFailed(
                "AES-256-GCM authentication failed (wrong key, tampered data, or AAD mismatch)"
                    .to_string(),
            )
        })?;
    Ok(Zeroizing::new(plain))
}

/// Encrypt into a single self-contained buffer: `nonce (12B) || ciphertext || tag (16B)`.
/// Convenient for `.cnpack` sync bundles and encrypted local records.
pub fn encrypt_aead_packed(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> AppResult<Vec<u8>> {
    let (nonce, ciphertext) = encrypt_aead(key, plaintext, aad)?;
    let mut packed = Vec::with_capacity(AES_GCM_NONCE_LEN + ciphertext.len());
    packed.extend_from_slice(&nonce);
    packed.extend_from_slice(&ciphertext);
    Ok(packed)
}

/// Decrypt a buffer produced by [`encrypt_aead_packed`].
pub fn decrypt_aead_packed(
    key: &[u8; 32],
    packed: &[u8],
    aad: &[u8],
) -> AppResult<Zeroizing<Vec<u8>>> {
    if packed.len() < AES_GCM_NONCE_LEN + AES_GCM_TAG_LEN {
        return Err(AppError::CryptoIntegrityFailed(
            "packed AEAD payload truncated".to_string(),
        ));
    }
    let nonce: [u8; AES_GCM_NONCE_LEN] = packed[..AES_GCM_NONCE_LEN]
        .try_into()
        .map_err(|_| AppError::CryptoIntegrityFailed("invalid packed nonce".to_string()))?;
    decrypt_aead(key, &nonce, &packed[AES_GCM_NONCE_LEN..], aad)
}

/// Wrap arbitrary secret bytes into a base64 [`WrappedKey`] envelope using AES-256-GCM + AAD.
pub fn wrap_secret_bytes(kek: &[u8; 32], secret: &[u8], aad: &[u8]) -> AppResult<WrappedKey> {
    let (nonce, ciphertext) = encrypt_aead(kek, secret, aad)?;
    Ok(WrappedKey {
        nonce_b64: BASE64.encode(nonce),
        ciphertext_b64: BASE64.encode(ciphertext),
    })
}

/// Unwrap arbitrary secret bytes from a [`WrappedKey`] envelope using AES-256-GCM + AAD.
pub fn unwrap_secret_bytes(
    kek: &[u8; 32],
    wrapped: &WrappedKey,
    aad: &[u8],
) -> AppResult<Zeroizing<Vec<u8>>> {
    let nonce_vec = BASE64
        .decode(&wrapped.nonce_b64)
        .map_err(|e| AppError::CryptoIntegrityFailed(format!("invalid wrapped nonce base64: {e}")))?;
    let nonce: [u8; AES_GCM_NONCE_LEN] = nonce_vec.try_into().map_err(|_| {
        AppError::CryptoIntegrityFailed(format!(
            "invalid wrapped nonce length: expected {AES_GCM_NONCE_LEN} bytes"
        ))
    })?;
    let ciphertext = BASE64.decode(&wrapped.ciphertext_b64).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("invalid wrapped ciphertext base64: {e}"))
    })?;
    decrypt_aead(kek, &nonce, &ciphertext, aad)
}

/// Wrap a 32-byte DEK with a 32-byte KEK using AES-256-GCM + AAD.
pub fn wrap_key_32(kek: &[u8; 32], key_to_wrap: &[u8; 32], aad: &[u8]) -> AppResult<WrappedKey> {
    wrap_secret_bytes(kek, key_to_wrap, aad)
}

/// Unwrap a 32-byte DEK with a 32-byte KEK using AES-256-GCM + AAD.
pub fn unwrap_key_32(
    kek: &[u8; 32],
    wrapped: &WrappedKey,
    aad: &[u8],
) -> AppResult<Zeroizing<[u8; 32]>> {
    let raw = unwrap_secret_bytes(kek, wrapped, aad)?;
    let key: [u8; 32] = raw.as_slice().try_into().map_err(|_| {
        AppError::CryptoIntegrityFailed("unwrapped key is not 32 bytes".to_string())
    })?;
    Ok(Zeroizing::new(key))
}

/// Compute HMAC-SHA256 over `data` using `key`.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key)
        .expect("HMAC-SHA256 accepts keys of any length");
    mac.update(data);
    let result = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}

/// Verify an HMAC-SHA256 tag in constant time.
pub fn verify_hmac_sha256(key: &[u8], data: &[u8], expected_tag: &[u8]) -> bool {
    if expected_tag.len() != 32 {
        return false;
    }
    let computed = hmac_sha256(key, data);
    bool::from(computed.ct_eq(expected_tag))
}
