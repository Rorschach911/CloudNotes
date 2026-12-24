//! PIN format validation, Argon2id hashing/verification, and stepped anti-brute-force rules.

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use cn_core::{AppError, AppResult, PinFormat};
use cn_crypto::{derive_kek_password, KdfParams};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Number of consecutive failed PIN attempts before 30s cooldown begins (5..=7).
pub const COOLDOWN_TIER1_ATTEMPTS: u8 = 5;
pub const COOLDOWN_TIER1_SECS: u64 = 30;

/// Number of consecutive failed PIN attempts before 5m cooldown begins (8..=9).
pub const COOLDOWN_TIER2_ATTEMPTS: u8 = 8;
pub const COOLDOWN_TIER2_SECS: u64 = 300;

/// Number of consecutive failed PIN attempts that permanently revokes PIN & purges keyring.
pub const PIN_REVOKE_ATTEMPTS: u8 = 10;

/// Persisted Argon2id verification hash for either the client PIN or master password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Argon2HashRecord {
    pub kdf: KdfParams,
    pub hash_b64: String,
}

/// Persisted PIN credential record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinHashRecord {
    pub format: PinFormat,
    pub kdf: KdfParams,
    pub hash_b64: String,
}

/// Outcome of applying stepped anti-brute-force accounting to a failed PIN attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinFailureAction {
    /// Attempts 1..=4: allow immediate retry.
    AllowRetry { remaining_attempts: u8 },
    /// Attempts 5..=7 (30s) and 8..=9 (5m): enforce cooldown until `lockout_until_ms`.
    Cooldown {
        retry_after_sec: u64,
        lockout_until_ms: i64,
    },
    /// Attempt 10+: revoke PIN and immediately purge OS keyring `DeviceSecret`.
    RevokePinAndPurgeKeyring,
}

/// Validate a PIN string against the configured [`PinFormat`] (DESIGN-03 §5.5).
pub fn validate_pin_format(pin: &str, format: PinFormat) -> AppResult<()> {
    match format {
        PinFormat::Digits4 => {
            if pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()) {
                return Err(AppError::InvalidInput(
                    "PIN must be exactly 4 numeric digits".to_string(),
                ));
            }
        }
        PinFormat::Digits6 => {
            if pin.len() != 6 || !pin.bytes().all(|b| b.is_ascii_digit()) {
                return Err(AppError::InvalidInput(
                    "PIN must be exactly 6 numeric digits".to_string(),
                ));
            }
        }
        PinFormat::Alphanumeric => {
            if !(6..=16).contains(&pin.len()) || !pin.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(AppError::InvalidInput(
                    "Alphanumeric PIN must be 6-16 ASCII letters or digits".to_string(),
                ));
            }
        }
    }
    Ok(())
}

/// Hash a secret (PIN or master password) with Argon2id, returning the serialized record and raw 32-byte digest.
pub fn hash_secret_argon2(
    secret: &str,
    kdf_override: Option<KdfParams>,
) -> AppResult<(Argon2HashRecord, Zeroizing<[u8; 32]>)> {
    let kdf = kdf_override
        .map(|k| k.with_fresh_salt())
        .unwrap_or_else(KdfParams::default_with_random_salt);
    let digest = derive_kek_password(secret.as_bytes(), &kdf)?;
    let record = Argon2HashRecord {
        kdf,
        hash_b64: BASE64.encode(*digest),
    };
    Ok((record, digest))
}

/// Hash a validated PIN into a [`PinHashRecord`] and return the raw 32-byte `PIN_Hash`
/// (used for `HKDF(DeviceSecret, PIN_Hash)` key wrapping).
pub fn hash_pin(
    pin: &str,
    format: PinFormat,
    kdf_override: Option<KdfParams>,
) -> AppResult<(PinHashRecord, Zeroizing<[u8; 32]>)> {
    validate_pin_format(pin, format)?;
    let (rec, digest) = hash_secret_argon2(pin, kdf_override)?;
    Ok((
        PinHashRecord {
            format,
            kdf: rec.kdf,
            hash_b64: rec.hash_b64,
        },
        digest,
    ))
}

/// Verify a candidate secret against an Argon2id hash in constant time.
/// Returns `Ok(Some(digest))` on match, or `Ok(None)` on mismatch.
pub fn verify_secret_argon2(
    secret: &str,
    kdf: &KdfParams,
    expected_hash_b64: &str,
) -> AppResult<Option<Zeroizing<[u8; 32]>>> {
    let expected = BASE64.decode(expected_hash_b64).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("invalid stored Argon2 hash base64: {e}"))
    })?;
    if expected.len() != 32 {
        return Err(AppError::CryptoIntegrityFailed(
            "stored Argon2 hash is not 32 bytes".to_string(),
        ));
    }
    let computed = derive_kek_password(secret.as_bytes(), kdf)?;
    if bool::from(computed.as_slice().ct_eq(expected.as_slice())) {
        Ok(Some(computed))
    } else {
        Ok(None)
    }
}

/// Compute the stepped anti-brute-force action for a given post-increment `failed_attempts` count.
pub fn evaluate_pin_failure(failed_attempts: u8, now_ms: i64) -> PinFailureAction {
    if failed_attempts >= PIN_REVOKE_ATTEMPTS {
        PinFailureAction::RevokePinAndPurgeKeyring
    } else if failed_attempts >= COOLDOWN_TIER2_ATTEMPTS {
        PinFailureAction::Cooldown {
            retry_after_sec: COOLDOWN_TIER2_SECS,
            lockout_until_ms: now_ms + (COOLDOWN_TIER2_SECS as i64) * 1000,
        }
    } else if failed_attempts >= COOLDOWN_TIER1_ATTEMPTS {
        PinFailureAction::Cooldown {
            retry_after_sec: COOLDOWN_TIER1_SECS,
            lockout_until_ms: now_ms + (COOLDOWN_TIER1_SECS as i64) * 1000,
        }
    } else {
        PinFailureAction::AllowRetry {
            remaining_attempts: PIN_REVOKE_ATTEMPTS.saturating_sub(failed_attempts),
        }
    }
}

/// Compute remaining cooldown seconds if `lockout_until_ms` is still in the future.
pub fn remaining_cooldown_secs(lockout_until_ms: Option<i64>, now_ms: i64) -> Option<u64> {
    let until = lockout_until_ms?;
    if now_ms < until {
        let diff_ms = (until - now_ms) as u64;
        Some(diff_ms.div_ceil(1000).max(1))
    } else {
        None
    }
}
