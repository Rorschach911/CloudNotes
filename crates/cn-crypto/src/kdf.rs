//! Cryptographic KDF and HKDF primitives for CloudNotes (`cn-crypto`).
//!
//! Production defaults follow DESIGN-03 §2.2:
//! - Algorithm: Argon2id v19 (0x13)
//! - Memory cost: 65,536 KiB (64 MiB)
//! - Time cost: 3 iterations
//! - Parallelism: 2 lanes
//! - Salt: 32 random bytes
//! - Output: 32 bytes (256-bit)

use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use cn_core::{AppError, AppResult};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

pub const DEFAULT_ARGON2_ALGORITHM: &str = "argon2id";
pub const DEFAULT_ARGON2_VERSION: u32 = 19;
pub const DEFAULT_M_COST_KIB: u32 = 65_536;
pub const DEFAULT_T_COST: u32 = 3;
pub const DEFAULT_P_COST: u32 = 2;
pub const SALT_LEN: usize = 32;

const RECOVERY_KEK_INFO: &[u8] = b"cn-v1-recovery-kek";

/// Argon2id KDF parameters serialized inside `vault.meta` (DESIGN-03 §3.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub algorithm: String,
    pub version: u32,
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub salt_b64: String,
}

impl KdfParams {
    /// Production Argon2id defaults (64 MiB / 3 iterations / 2 lanes) with a fresh 32-byte salt.
    pub fn default_with_random_salt() -> Self {
        Self::new(DEFAULT_M_COST_KIB, DEFAULT_T_COST, DEFAULT_P_COST)
    }

    /// Create `KdfParams` with custom Argon2id costs and a fresh 32-byte random salt.
    pub fn new(m_cost_kib: u32, t_cost: u32, p_cost: u32) -> Self {
        let salt = generate_random_salt();
        Self::with_salt(m_cost_kib, t_cost, p_cost, &salt)
    }

    /// Create `KdfParams` with explicit costs and salt.
    pub fn with_salt(m_cost_kib: u32, t_cost: u32, p_cost: u32, salt: &[u8; SALT_LEN]) -> Self {
        Self {
            algorithm: DEFAULT_ARGON2_ALGORITHM.to_string(),
            version: DEFAULT_ARGON2_VERSION,
            m_cost_kib,
            t_cost,
            p_cost,
            salt_b64: BASE64.encode(salt),
        }
    }

    /// Fast Argon2id parameters intended ONLY for unit/integration tests.
    /// Production code must always use [`KdfParams::default_with_random_salt`].
    pub fn fast_for_tests() -> Self {
        Self::new(4096, 1, 1)
    }

    /// Clone costs from `self` but generate a brand new 32-byte random salt.
    pub fn with_fresh_salt(&self) -> Self {
        Self::new(self.m_cost_kib, self.t_cost, self.p_cost)
    }

    /// Decode and validate the 32-byte salt.
    pub fn salt_bytes(&self) -> AppResult<[u8; SALT_LEN]> {
        let decoded = BASE64
            .decode(&self.salt_b64)
            .map_err(|e| AppError::CryptoIntegrityFailed(format!("invalid salt base64: {e}")))?;
        let arr: [u8; SALT_LEN] = decoded.try_into().map_err(|_| {
            AppError::CryptoIntegrityFailed(format!(
                "invalid salt length: expected {SALT_LEN} bytes"
            ))
        })?;
        Ok(arr)
    }

    /// Validate algorithm, version, cost parameters, and salt length.
    pub fn validate(&self) -> AppResult<()> {
        if self.algorithm != DEFAULT_ARGON2_ALGORITHM {
            return Err(AppError::CryptoIntegrityFailed(format!(
                "unsupported KDF algorithm: {}",
                self.algorithm
            )));
        }
        if self.version != DEFAULT_ARGON2_VERSION {
            return Err(AppError::CryptoIntegrityFailed(format!(
                "unsupported Argon2 version: {}",
                self.version
            )));
        }
        let _ = self.salt_bytes()?;
        Params::new(self.m_cost_kib, self.t_cost, self.p_cost, Some(32))
            .map_err(|e| AppError::CryptoIntegrityFailed(format!("invalid Argon2 params: {e}")))?;
        Ok(())
    }
}

/// Generate a cryptographically secure 32-byte random salt.
pub fn generate_random_salt() -> [u8; SALT_LEN] {
    let mut salt = [0u8; SALT_LEN];
    OsRng.fill_bytes(&mut salt);
    salt
}

/// Generate a cryptographically secure 32-byte random secret wrapped in `Zeroizing`.
pub fn generate_random_key_32() -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *key);
    key
}

/// Derive a 256-bit KEK (or hash) from a password/PIN using Argon2id.
pub fn derive_kek_password(password: &[u8], params: &KdfParams) -> AppResult<Zeroizing<[u8; 32]>> {
    params.validate()?;
    let salt = params.salt_bytes()?;
    let argon_params = Params::new(params.m_cost_kib, params.t_cost, params.p_cost, Some(32))
        .map_err(|e| AppError::CryptoIntegrityFailed(format!("invalid Argon2 params: {e}")))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params);

    let mut out = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(password, &salt, &mut *out)
        .map_err(|e| AppError::CryptoIntegrityFailed(format!("Argon2id derivation failed: {e}")))?;
    Ok(out)
}

/// Derive a 256-bit recovery KEK from 256-bit BIP-39 entropy and vault salt via HKDF-SHA256.
pub fn derive_kek_from_recovery_entropy(
    entropy: &[u8; 32],
    salt: &[u8; SALT_LEN],
) -> AppResult<Zeroizing<[u8; 32]>> {
    hkdf_sha256_32(entropy, Some(salt), RECOVERY_KEK_INFO)
}

/// Domain-separated HKDF-SHA256 derivation producing a 32-byte `Zeroizing` key.
pub fn hkdf_sha256_32(
    ikm: &[u8],
    salt: Option<&[u8]>,
    info: &[u8],
) -> AppResult<Zeroizing<[u8; 32]>> {
    let hk = Hkdf::<Sha256>::new(salt, ikm);
    let mut okm = Zeroizing::new([0u8; 32]);
    hk.expand(info, &mut *okm)
        .map_err(|e| AppError::CryptoIntegrityFailed(format!("HKDF-SHA256 expand failed: {e}")))?;
    Ok(okm)
}
