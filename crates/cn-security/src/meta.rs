//! HMAC-SHA256 authenticated `security.meta` persistence and `DeviceSecret` key wrapping.

use std::fs;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use cn_core::{new_id, AppError, AppResult, SecurityPolicy};
use cn_crypto::{
    generate_random_key_32, hkdf_sha256_32, hmac_sha256, unwrap_secret_bytes, verify_hmac_sha256,
    wrap_secret_bytes, write_bytes_atomic, WrappedKey,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::keyring_store::CredentialStore;
use crate::pin::{Argon2HashRecord, PinHashRecord};

pub const SECURITY_META_FILENAME: &str = "security.meta";
pub const SECURITY_META_FORMAT_VERSION: u32 = 1;

pub const ACCOUNT_DEVICE_SECRET: &str = "cn_device_secret";
pub const ACCOUNT_META_HMAC_KEY: &str = "cn_meta_hmac_key";
pub const ACCOUNT_BLIND_QUEUE_KEY: &str = "cn_blind_queue_key";

const HMAC_DOMAIN_PREFIX: &[u8] = b"cn-v1-security-meta:";
const INFO_PIN_KEK_WRAP: &[u8] = b"cn-v1-pin-kek-wrap";
const INFO_BIO_KEK_WRAP: &[u8] = b"cn-v1-bio-kek-wrap";
const SALT_BIO_KEK_WRAP: &[u8] = b"cn-v1-biometric";

/// Authenticated payload persisted inside `security.meta`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityMetaPayload {
    pub format_version: u32,
    pub device_id: String,
    pub initialized: bool,
    #[serde(default)]
    pub pin_only: bool,
    pub policy: SecurityPolicy,
    pub master_verifier: Option<Argon2HashRecord>,
    pub pin_record: Option<PinHashRecord>,
    pub failed_pin_attempts: u8,
    pub lockout_until: Option<i64>,
    pub pin_disabled_require_master: bool,
    /// Master credential wrapped with `HKDF(DeviceSecret, PIN_Hash)` (DESIGN-03 §5.3).
    pub wrapped_master_pin: Option<WrappedKey>,
    /// Master credential wrapped with `HKDF(DeviceSecret, "cn-v1-biometric")` for biometric unlock.
    pub wrapped_master_biometric: Option<WrappedKey>,
    // Local Authenticator secret wrapped with a dedicated OS keyring-derived key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) authenticator: Option<(WrappedKey, u64)>,
    pub active_workspace_id: Option<String>,
    pub updated_at: i64,
}

impl SecurityMetaPayload {
    pub fn uninitialized(now_ms: i64) -> Self {
        Self {
            format_version: SECURITY_META_FORMAT_VERSION,
            device_id: new_id(),
            initialized: false,
            pin_only: false,
            policy: SecurityPolicy::default(),
            master_verifier: None,
            pin_record: None,
            failed_pin_attempts: 0,
            lockout_until: None,
            pin_disabled_require_master: false,
            wrapped_master_pin: None,
            wrapped_master_biometric: None,
            authenticator: None,
            active_workspace_id: None,
            updated_at: now_ms,
        }
    }
}

/// On-disk HMAC-protected envelope for `security.meta`.
///
/// Storing the exact canonical `payload_json` string authenticated by `hmac_b64` guarantees
/// any single-byte modification (such as resetting `failed_pin_attempts` or `lockout_until`)
/// is immediately caught as [`AppError::CryptoIntegrityFailed`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedSecurityMeta {
    pub format_version: u32,
    pub payload_json: String,
    pub hmac_b64: String,
}

pub fn security_meta_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SECURITY_META_FILENAME)
}

/// Load and HMAC-verify `security.meta` if present. Returns `Ok(None)` if not yet created.
pub fn load_security_meta(
    data_dir: &Path,
    keyring: &dyn CredentialStore,
) -> AppResult<Option<SecurityMetaPayload>> {
    let path = security_meta_path(data_dir);
    if !path.exists() {
        return Ok(None);
    }

    let raw = fs::read(&path)?;
    let envelope: SignedSecurityMeta = serde_json::from_slice(&raw).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("corrupted security.meta envelope: {e}"))
    })?;
    if envelope.format_version != SECURITY_META_FORMAT_VERSION {
        return Err(AppError::CryptoIntegrityFailed(format!(
            "unsupported security.meta version: {}",
            envelope.format_version
        )));
    }

    let hmac_key = keyring.get_secret(ACCOUNT_META_HMAC_KEY)?.ok_or_else(|| {
        AppError::CryptoIntegrityFailed(
            "security.meta HMAC key missing from OS keyring (possible tampering or wipe)"
                .to_string(),
        )
    })?;
    let expected_tag = BASE64.decode(&envelope.hmac_b64).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("invalid security.meta HMAC base64: {e}"))
    })?;

    let mut mac_input = Vec::with_capacity(HMAC_DOMAIN_PREFIX.len() + envelope.payload_json.len());
    mac_input.extend_from_slice(HMAC_DOMAIN_PREFIX);
    mac_input.extend_from_slice(envelope.payload_json.as_bytes());

    if !verify_hmac_sha256(&hmac_key, &mac_input, &expected_tag) {
        return Err(AppError::CryptoIntegrityFailed(
            "security.meta HMAC verification failed (file tampered)".to_string(),
        ));
    }

    let payload: SecurityMetaPayload =
        serde_json::from_str(&envelope.payload_json).map_err(|e| {
            AppError::CryptoIntegrityFailed(format!("invalid security.meta payload JSON: {e}"))
        })?;
    Ok(Some(payload))
}

/// Load `security.meta` ONLY when the OS keyring HMAC key is completely absent (e.g. migrating
/// a vault directory to a new machine or after OS credential store reset).
///
/// Security invariant: NEVER trusts `failed_pin_attempts`, `pin_record`, or wrapped PIN/biometric
/// keys from an unverified file — forces `pin_disabled_require_master = true` and wipes all
/// quick-unlock wrappers so full Argon2id Master Password or 24-word Recovery Kit is mandatory.
pub fn load_security_meta_degraded_without_keyring_key(
    data_dir: &Path,
    keyring: &dyn CredentialStore,
) -> AppResult<Option<SecurityMetaPayload>> {
    if keyring.get_secret(ACCOUNT_META_HMAC_KEY)?.is_some() {
        return Err(AppError::CryptoIntegrityFailed(
            "security.meta HMAC verification failed (file tampered)".to_string(),
        ));
    }
    let path = security_meta_path(data_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&path)?;
    let envelope: SignedSecurityMeta = serde_json::from_slice(&raw).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("corrupted security.meta envelope: {e}"))
    })?;
    if envelope.format_version != SECURITY_META_FORMAT_VERSION {
        return Err(AppError::CryptoIntegrityFailed(format!(
            "unsupported security.meta version: {}",
            envelope.format_version
        )));
    }
    let mut payload: SecurityMetaPayload =
        serde_json::from_str(&envelope.payload_json).map_err(|e| {
            AppError::CryptoIntegrityFailed(format!("invalid security.meta payload JSON: {e}"))
        })?;

    // Fail-safe lockdown: disable PIN & biometric quick-unlock until verified by Master Password
    // or 24-word Recovery Kit (which will re-seal `security.meta` with a fresh OS keyring key).
    payload.pin_disabled_require_master = true;
    payload.policy.pin_enabled = false;
    payload.pin_record = None;
    payload.wrapped_master_pin = None;
    payload.wrapped_master_biometric = None;
    payload.lockout_until = None;
    Ok(Some(payload))
}

/// Sign `payload` with the keyring-backed HMAC key and atomically persist `security.meta`.
pub fn save_security_meta(
    data_dir: &Path,
    payload: &SecurityMetaPayload,
    keyring: &dyn CredentialStore,
) -> AppResult<()> {
    let hmac_key = match keyring.get_secret(ACCOUNT_META_HMAC_KEY)? {
        Some(existing) if existing.len() == 32 => existing,
        _ => {
            let fresh = generate_random_key_32();
            keyring.set_secret(ACCOUNT_META_HMAC_KEY, &*fresh)?;
            Zeroizing::new(fresh.to_vec())
        }
    };

    let payload_json = serde_json::to_string(payload)?;
    let mut mac_input = Vec::with_capacity(HMAC_DOMAIN_PREFIX.len() + payload_json.len());
    mac_input.extend_from_slice(HMAC_DOMAIN_PREFIX);
    mac_input.extend_from_slice(payload_json.as_bytes());

    let tag = hmac_sha256(&hmac_key, &mac_input);
    let envelope = SignedSecurityMeta {
        format_version: SECURITY_META_FORMAT_VERSION,
        payload_json,
        hmac_b64: BASE64.encode(tag),
    };
    let bytes = serde_json::to_vec_pretty(&envelope)?;
    write_bytes_atomic(&security_meta_path(data_dir), &bytes)
}

/// Ensure a 32-byte `DeviceSecret` exists in the OS keyring and return it.
pub fn ensure_device_secret(keyring: &dyn CredentialStore) -> AppResult<Zeroizing<[u8; 32]>> {
    if let Some(existing) = keyring.get_secret(ACCOUNT_DEVICE_SECRET)? {
        if existing.len() == 32 {
            let mut arr = Zeroizing::new([0u8; 32]);
            arr.copy_from_slice(&existing);
            return Ok(arr);
        }
    }
    let fresh = generate_random_key_32();
    keyring.set_secret(ACCOUNT_DEVICE_SECRET, &*fresh)?;
    Ok(fresh)
}

/// Retrieve the 32-byte `DeviceSecret` from the OS keyring if present.
pub fn get_device_secret(keyring: &dyn CredentialStore) -> AppResult<Option<Zeroizing<[u8; 32]>>> {
    match keyring.get_secret(ACCOUNT_DEVICE_SECRET)? {
        Some(bytes) => {
            let arr: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
                AppError::CryptoIntegrityFailed("corrupted DeviceSecret length".to_string())
            })?;
            Ok(Some(Zeroizing::new(arr)))
        }
        None => Ok(None),
    }
}

/// Immediately purge `DeviceSecret` from the OS keyring (used on 10th PIN failure or keychain disable).
pub fn purge_device_secret(keyring: &dyn CredentialStore) -> AppResult<()> {
    keyring.delete_secret(ACCOUNT_DEVICE_SECRET)
}

/// Wrap `master_password` using `HKDF-SHA256(ikm = DeviceSecret, salt = PIN_Hash, info = "cn-v1-pin-kek-wrap")`.
pub fn wrap_master_for_pin(
    device_secret: &[u8; 32],
    pin_hash: &[u8; 32],
    device_id: &str,
    master_password: &str,
) -> AppResult<WrappedKey> {
    let wrap_key = hkdf_sha256_32(device_secret, Some(pin_hash), INFO_PIN_KEK_WRAP)?;
    let aad = format!("cn-v1-keychain-pin:{device_id}");
    wrap_secret_bytes(&wrap_key, master_password.as_bytes(), aad.as_bytes())
}

/// Unwrap `master_password` using `HKDF-SHA256(ikm = DeviceSecret, salt = PIN_Hash, info = "cn-v1-pin-kek-wrap")`.
pub fn unwrap_master_for_pin(
    device_secret: &[u8; 32],
    pin_hash: &[u8; 32],
    device_id: &str,
    wrapped: &WrappedKey,
) -> AppResult<Zeroizing<String>> {
    let wrap_key = hkdf_sha256_32(device_secret, Some(pin_hash), INFO_PIN_KEK_WRAP)?;
    let aad = format!("cn-v1-keychain-pin:{device_id}");
    let raw = unwrap_secret_bytes(&wrap_key, wrapped, aad.as_bytes())?;
    let s = String::from_utf8(raw.to_vec()).map_err(|_| {
        AppError::CryptoIntegrityFailed("unwrapped master secret is not valid UTF-8".to_string())
    })?;
    Ok(Zeroizing::new(s))
}

/// Wrap `master_password` for OS biometric unlock (only unwrapped after OS biometric verification).
pub fn wrap_master_for_biometric(
    device_secret: &[u8; 32],
    device_id: &str,
    master_password: &str,
) -> AppResult<WrappedKey> {
    let wrap_key = hkdf_sha256_32(device_secret, Some(SALT_BIO_KEK_WRAP), INFO_BIO_KEK_WRAP)?;
    let aad = format!("cn-v1-keychain-bio:{device_id}");
    wrap_secret_bytes(&wrap_key, master_password.as_bytes(), aad.as_bytes())
}

/// Unwrap `master_password` after OS biometric verification succeeded.
pub fn unwrap_master_for_biometric(
    device_secret: &[u8; 32],
    device_id: &str,
    wrapped: &WrappedKey,
) -> AppResult<Zeroizing<String>> {
    let wrap_key = hkdf_sha256_32(device_secret, Some(SALT_BIO_KEK_WRAP), INFO_BIO_KEK_WRAP)?;
    let aad = format!("cn-v1-keychain-bio:{device_id}");
    let raw = unwrap_secret_bytes(&wrap_key, wrapped, aad.as_bytes())?;
    let s = String::from_utf8(raw.to_vec()).map_err(|_| {
        AppError::CryptoIntegrityFailed(
            "unwrapped biometric master secret is not valid UTF-8".to_string(),
        )
    })?;
    Ok(Zeroizing::new(s))
}
