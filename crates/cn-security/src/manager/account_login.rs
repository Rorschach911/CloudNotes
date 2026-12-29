//! Internal server capability. The HTTP and native command surfaces must never
//! accept or return these envelopes. PIN verification remains separate.
use super::*;
use cn_crypto::{hkdf_sha256_32, unwrap_secret_bytes, wrap_secret_bytes, WrappedKey};

impl SecurityManager {
    fn login_binding(
        &self,
        account: &str,
        meta: &SecurityMetaPayload,
    ) -> AppResult<(Zeroizing<[u8; 32]>, String)> {
        if !meta.initialized
            || !meta.pin_only
            || !meta.policy.pin_enabled
            || meta.pin_disabled_require_master
            || !meta.policy.keychain_enabled
        {
            return Err(AppError::PinDisabledRequireMaster);
        }
        let pin = meta
            .wrapped_master_pin
            .as_ref()
            .ok_or(AppError::PinDisabledRequireMaster)?;
        let secret =
            get_device_secret(self.keyring.as_ref())?.ok_or(AppError::PinDisabledRequireMaster)?;
        let key = hkdf_sha256_32(&*secret, Some(account.as_bytes()), b"cn-v1-account-login")?;
        // A new PIN wrapper invalidates every earlier login envelope.
        Ok((
            key,
            format!("cn-v1-login:{}:{}", meta.device_id, pin.nonce_b64),
        ))
    }

    pub fn seal_account_login(&self, account: &str) -> AppResult<WrappedKey> {
        self.require_unlocked()?;
        let state = self.state.read();
        let (key, binding) = self.login_binding(account, &state.meta)?;
        let master = state
            .cached_master_password
            .as_ref()
            .ok_or(AppError::NotInitialized)?;
        wrap_secret_bytes(&key, master.as_bytes(), binding.as_bytes())
    }

    /// Only used when constructing a fresh session after all factors succeed.
    /// Do not reset PIN attempt counters, cooldowns or revocations here.
    pub fn unlock_after_account_login(
        &self,
        account: &str,
        envelope: &WrappedKey,
        metas: &[VaultMeta],
    ) -> AppResult<()> {
        let mut state = self.state.write();
        if let Some(retry_after_sec) =
            remaining_cooldown_secs(state.meta.lockout_until, self.clock.now_ms())
        {
            return Err(AppError::LockoutCooldown { retry_after_sec });
        }
        let (key, binding) = self.login_binding(account, &state.meta)?;
        let bytes = unwrap_secret_bytes(&key, envelope, binding.as_bytes())?;
        let master = std::str::from_utf8(&bytes)
            .map_err(|_| AppError::CryptoIntegrityFailed("invalid login credential".into()))?;
        let keys = unlock_shared_workspaces(master, metas)?;
        state.vault_keys.extend(keys);
        state.cached_master_password = Some(Zeroizing::new(master.into()));
        state.quick_locked_at = None;
        state.lock_state = LockState::Unlocked;
        Ok(())
    }
}
