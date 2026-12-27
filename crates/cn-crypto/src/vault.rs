//! Envelope encryption header (`vault.meta`) and instant master password rotation (DESIGN-03 §3.1 & §3.4).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use cn_core::{now_ms, AppError, AppResult, KeyMode};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::aead::{unwrap_key_32, wrap_key_32, WrappedKey};
use crate::kdf::{
    derive_kek_password, generate_random_key_32, KdfParams, SALT_LEN,
};
use crate::keys::VaultKeys;
use crate::recovery::derive_recovery_kek;

pub const VAULT_META_FORMAT_VERSION: u32 = 1;
pub const CIPHER_SUITE_AES_256_GCM: &str = "AES-256-GCM";

/// Workspace encryption header stored as `vault.meta` (DESIGN-03 §3.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultMeta {
    pub format_version: u32,
    pub workspace_id: String,
    pub key_mode: KeyMode,
    pub cipher_suite: String,
    pub kdf: KdfParams,
    pub wrapped_dek_password: WrappedKey,
    pub wrapped_dek_recovery: WrappedKey,
    pub created_at: i64,
    pub password_rotated_at: i64,
    /// Preserves the original salt used for `wrapped_dek_recovery` after `rotate_master_password`
    /// generates a fresh KDF salt without requiring the user's offline 24-word recovery kit.
    /// Omitted from JSON on initial creation so the on-disk format matches DESIGN-03 §3.1 verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_salt_b64: Option<String>,
}

/// AAD binding for password-wrapped DEK: `cn-v1-dek-pw:{workspace_id}`.
pub fn dek_password_aad(workspace_id: &str) -> String {
    format!("cn-v1-dek-pw:{workspace_id}")
}

/// AAD binding for recovery-wrapped DEK: `cn-v1-dek-rk:{workspace_id}`.
pub fn dek_recovery_aad(workspace_id: &str) -> String {
    format!("cn-v1-dek-rk:{workspace_id}")
}

impl VaultMeta {
    /// Create a new encrypted workspace vault header and its derived [`VaultKeys`].
    ///
    /// Uses production Argon2id parameters (`64 MiB / t=3 / p=2`) unless `kdf_override` is supplied.
    pub fn create_new(
        workspace_id: impl Into<String>,
        key_mode: KeyMode,
        master_password: &str,
        recovery_words: &[String],
        kdf_override: Option<KdfParams>,
    ) -> AppResult<(Self, VaultKeys)> {
        let keys = VaultKeys::from_dek(&generate_random_key_32())?;
        let meta = Self::wrap_existing_keys(
            workspace_id, key_mode, master_password, recovery_words, kdf_override, &keys,
        )?;
        Ok((meta, keys))
    }

    /// Bind an unlocked workspace to this installation's credentials while
    /// preserving the existing keys for its encrypted database and remote.
    pub fn wrap_existing_keys(
        workspace_id: impl Into<String>,
        key_mode: KeyMode,
        master_password: &str,
        recovery_words: &[String],
        kdf_override: Option<KdfParams>,
        keys: &VaultKeys,
    ) -> AppResult<Self> {
        let workspace_id = workspace_id.into();
        if workspace_id.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "workspace_id must not be empty".to_string(),
            ));
        }
        if master_password.is_empty() {
            return Err(AppError::InvalidInput(
                "master password must not be empty".to_string(),
            ));
        }

        let kdf = kdf_override.unwrap_or_else(KdfParams::default_with_random_salt);
        kdf.validate()?;
        let salt = kdf.salt_bytes()?;

        let kek_pw = derive_kek_password(master_password.as_bytes(), &kdf)?;
        let kek_rk = derive_recovery_kek(recovery_words, &salt)?;

        let pw_aad = dek_password_aad(&workspace_id);
        let rk_aad = dek_recovery_aad(&workspace_id);

        let wrapped_dek_password = wrap_key_32(&kek_pw, &keys.dek, pw_aad.as_bytes())?;
        let wrapped_dek_recovery = wrap_key_32(&kek_rk, &keys.dek, rk_aad.as_bytes())?;

        let now = now_ms();
        let meta = Self {
            format_version: VAULT_META_FORMAT_VERSION,
            workspace_id,
            key_mode,
            cipher_suite: CIPHER_SUITE_AES_256_GCM.to_string(),
            kdf,
            wrapped_dek_password,
            wrapped_dek_recovery,
            created_at: now,
            password_rotated_at: now,
            recovery_salt_b64: None,
        };
        Ok(meta)
    }

    /// Validate metadata version, cipher suite, and KDF parameters.
    pub fn validate(&self) -> AppResult<()> {
        if self.format_version != VAULT_META_FORMAT_VERSION {
            return Err(AppError::CryptoIntegrityFailed(format!(
                "unsupported vault.meta format_version: {}",
                self.format_version
            )));
        }
        if self.cipher_suite != CIPHER_SUITE_AES_256_GCM {
            return Err(AppError::CryptoIntegrityFailed(format!(
                "unsupported cipher_suite: {}",
                self.cipher_suite
            )));
        }
        if self.workspace_id.trim().is_empty() {
            return Err(AppError::CryptoIntegrityFailed(
                "vault.meta missing workspace_id".to_string(),
            ));
        }
        self.kdf.validate()?;
        let _ = self.recovery_salt_bytes()?;
        Ok(())
    }

    /// Resolve the 32-byte salt used to derive `KEK_recovery`.
    pub fn recovery_salt_bytes(&self) -> AppResult<[u8; SALT_LEN]> {
        match &self.recovery_salt_b64 {
            Some(b64) => {
                let decoded = BASE64.decode(b64).map_err(|e| {
                    AppError::CryptoIntegrityFailed(format!("invalid recovery_salt_b64: {e}"))
                })?;
                decoded.try_into().map_err(|_| {
                    AppError::CryptoIntegrityFailed("invalid recovery salt length".to_string())
                })
            }
            None => self.kdf.salt_bytes(),
        }
    }

    /// Unlock the vault using the master (or independent workspace) password.
    pub fn unlock_with_password(&self, password: &str) -> AppResult<VaultKeys> {
        let (keys, _kek) = self.unlock_with_password_and_kek(password)?;
        Ok(keys)
    }

    /// Unlock the vault with password and also return the derived `KEK_password`.
    pub fn unlock_with_password_and_kek(
        &self,
        password: &str,
    ) -> AppResult<(VaultKeys, Zeroizing<[u8; 32]>)> {
        self.validate()?;
        let kek_pw = derive_kek_password(password.as_bytes(), &self.kdf)?;
        let keys = self.unlock_with_kek(&kek_pw)?;
        Ok((keys, kek_pw))
    }

    /// Unlock the vault directly using a pre-derived / keychain-unwrapped `KEK_password`.
    pub fn unlock_with_kek(&self, kek_password: &[u8; 32]) -> AppResult<VaultKeys> {
        self.validate()?;
        let aad = dek_password_aad(&self.workspace_id);
        let dek = unwrap_key_32(kek_password, &self.wrapped_dek_password, aad.as_bytes())?;
        VaultKeys::from_dek(&dek)
    }

    /// Unlock the vault using the 24-word BIP-39 offline recovery kit.
    pub fn unlock_with_recovery(&self, recovery_words: &[String]) -> AppResult<VaultKeys> {
        self.validate()?;
        let salt = self.recovery_salt_bytes()?;
        let kek_rk = derive_recovery_kek(recovery_words, &salt)?;
        let aad = dek_recovery_aad(&self.workspace_id);
        let dek = unwrap_key_32(&kek_rk, &self.wrapped_dek_recovery, aad.as_bytes())?;
        VaultKeys::from_dek(&dek)
    }

    /// Instant master password rotation (DESIGN-03 §3.4):
    /// unwraps DEK with `old_password`, generates a fresh 32-byte salt, re-wraps DEK with `new_password`,
    /// and preserves `wrapped_dek_recovery` solvability without touching SQLCipher or `.cnblob` files.
    pub fn rotate_master_password(
        &self,
        old_password: &str,
        new_password: &str,
        new_kdf_override: Option<KdfParams>,
    ) -> AppResult<Self> {
        if new_password.is_empty() {
            return Err(AppError::InvalidInput(
                "new master password must not be empty".to_string(),
            ));
        }
        let keys = self.unlock_with_password(old_password)?;
        let new_kdf = new_kdf_override.unwrap_or_else(|| self.kdf.with_fresh_salt());
        new_kdf.validate()?;

        let new_kek_pw = derive_kek_password(new_password.as_bytes(), &new_kdf)?;
        let pw_aad = dek_password_aad(&self.workspace_id);
        let new_wrapped_pw = wrap_key_32(&new_kek_pw, &keys.dek, pw_aad.as_bytes())?;

        // Preserve original recovery salt so the offline 24-word kit keeps working after rotation.
        let preserved_recovery_salt = self
            .recovery_salt_b64
            .clone()
            .or_else(|| Some(self.kdf.salt_b64.clone()));

        Ok(Self {
            format_version: self.format_version,
            workspace_id: self.workspace_id.clone(),
            key_mode: self.key_mode,
            cipher_suite: self.cipher_suite.clone(),
            kdf: new_kdf,
            wrapped_dek_password: new_wrapped_pw,
            wrapped_dek_recovery: self.wrapped_dek_recovery.clone(),
            created_at: self.created_at,
            password_rotated_at: now_ms(),
            recovery_salt_b64: preserved_recovery_salt,
        })
    }

    /// Recover a vault using the 24-word recovery kit and set a new master password.
    /// Re-wraps both password and recovery envelopes under a fresh 32-byte salt.
    pub fn reset_password_with_recovery(
        &self,
        recovery_words: &[String],
        new_password: &str,
        new_kdf_override: Option<KdfParams>,
    ) -> AppResult<(Self, VaultKeys)> {
        if new_password.is_empty() {
            return Err(AppError::InvalidInput(
                "new master password must not be empty".to_string(),
            ));
        }
        let keys = self.unlock_with_recovery(recovery_words)?;
        let new_kdf = new_kdf_override.unwrap_or_else(|| self.kdf.with_fresh_salt());
        new_kdf.validate()?;
        let new_salt = new_kdf.salt_bytes()?;

        let new_kek_pw = derive_kek_password(new_password.as_bytes(), &new_kdf)?;
        let new_kek_rk = derive_recovery_kek(recovery_words, &new_salt)?;

        let pw_aad = dek_password_aad(&self.workspace_id);
        let rk_aad = dek_recovery_aad(&self.workspace_id);

        let wrapped_dek_password = wrap_key_32(&new_kek_pw, &keys.dek, pw_aad.as_bytes())?;
        let wrapped_dek_recovery = wrap_key_32(&new_kek_rk, &keys.dek, rk_aad.as_bytes())?;

        let updated = Self {
            format_version: self.format_version,
            workspace_id: self.workspace_id.clone(),
            key_mode: self.key_mode,
            cipher_suite: self.cipher_suite.clone(),
            kdf: new_kdf,
            wrapped_dek_password,
            wrapped_dek_recovery,
            created_at: self.created_at,
            password_rotated_at: now_ms(),
            recovery_salt_b64: None,
        };
        Ok((updated, keys))
    }

    /// Atomically write `vault.meta` via `<path>.tmp` + `sync_all` + rename.
    pub fn save_atomic(&self, path: impl AsRef<Path>) -> AppResult<()> {
        self.validate()?;
        let path = path.as_ref();
        let json = serde_json::to_vec_pretty(self)?;
        write_bytes_atomic(path, &json)
    }

    /// Load and validate `vault.meta` from disk.
    pub fn load(path: impl AsRef<Path>) -> AppResult<Self> {
        let path = path.as_ref();
        if !path.exists() {
            return Err(AppError::NotFound(format!(
                "vault.meta not found at {}",
                path.display()
            )));
        }
        let bytes = fs::read(path)?;
        let meta: Self = serde_json::from_slice(&bytes).map_err(|e| {
            AppError::CryptoIntegrityFailed(format!("failed to parse vault.meta: {e}"))
        })?;
        meta.validate()?;
        Ok(meta)
    }
}

/// Atomically persist bytes to `target` using `<target>.tmp` + `sync_all()` + rename.
pub fn write_bytes_atomic(target: &Path, data: &[u8]) -> AppResult<()> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let tmp_path = temp_sibling_path(target);
    {
        let mut file = File::create(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
    }

    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::IoError(format!(
            "atomic rename {} -> {} failed: {err}",
            tmp_path.display(),
            target.display()
        )));
    }
    Ok(())
}

fn temp_sibling_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}
