//! Local Tauri-only enrollment. HTTP accounts have their own independent second factor.
use super::{verify_secret_argon2, RuntimeState, SecurityManager};
use crate::meta::{save_security_meta, ACCOUNT_META_HMAC_KEY};
use cn_core::{AppError, AppResult, LockState};
use cn_crypto::{hkdf_sha256_32, unwrap_secret_bytes, wrap_secret_bytes};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

impl SecurityManager {
    pub fn authenticator_enabled(&self) -> bool {
        self.state.read().meta.authenticator.is_some()
    }

    fn authenticator_key(&self, device: &str) -> AppResult<Zeroizing<[u8; 32]>> {
        let root = self
            .keyring
            .get_secret(ACCOUNT_META_HMAC_KEY)?
            .filter(|value| value.len() == 32)
            .ok_or_else(|| {
                AppError::InvalidInput("设备密钥丢失，请使用 24 个恢复词解锁。".into())
            })?;
        hkdf_sha256_32(&root, Some(device.as_bytes()), b"cn-v1-local-authenticator")
    }

    fn authorize_change(guard: &RuntimeState, password: &str) -> AppResult<()> {
        if guard.lock_state != LockState::Unlocked {
            return Err(AppError::ClientLocked {
                mode: cn_core::LockMode::Deep,
            });
        }
        let verifier = guard
            .meta
            .master_verifier
            .as_ref()
            .ok_or(AppError::NotInitialized)?;
        if verify_secret_argon2(password, &verifier.kdf, &verifier.hash_b64)?.is_none() {
            return Err(AppError::InvalidInput("主密码错误。".into()));
        }
        Ok(())
    }

    pub fn begin_authenticator(&self) -> AppResult<(String, String)> {
        let mut guard = self.state.write();
        if guard.lock_state != LockState::Unlocked || guard.meta.authenticator.is_some() {
            return Err(AppError::InvalidInput("请先解锁或解除已有绑定。".into()));
        }
        // A mock or unavailable platform keyring cannot preserve a binding across restarts.
        if self
            .keyring
            .get_secret(ACCOUNT_META_HMAC_KEY)?
            .is_none_or(|key| key.len() != 32)
        {
            return Err(AppError::InvalidInput(
                "本机无法使用持久化系统钥匙串，暂时不能绑定 Authenticator。".into(),
            ));
        }
        let (secret, uri) = cn_core::new_totp("本地保险库")?;
        guard.pending_totp = Some((Zeroizing::new(secret.clone()), Instant::now()));
        Ok((secret, uri))
    }

    pub fn bind_authenticator(&self, password: &str, code: &str) -> AppResult<()> {
        let mut guard = self.state.write();
        Self::authorize_change(&guard, password)?;
        let (secret, _) = guard
            .pending_totp
            .as_ref()
            .filter(|(_, time)| {
                time.elapsed() < Duration::from_secs(300) && guard.meta.authenticator.is_none()
            })
            .ok_or_else(|| AppError::InvalidInput("绑定请求无效或已过期，请重新绑定。".into()))?;
        let step = cn_core::verify_totp(secret, code, None)?;
        let device = &guard.meta.device_id;
        let key = self.authenticator_key(device)?;
        let wrapped = wrap_secret_bytes(&key, secret.as_bytes(), device.as_bytes())?;
        let mut meta = guard.meta.clone();
        meta.authenticator = Some((wrapped, step));
        save_security_meta(&self.data_dir, &meta, self.keyring.as_ref())?;
        guard.meta = meta;
        guard.pending_totp = None;
        Ok(())
    }

    /// Verify and consume the step under the same lock, including across a process restart.
    pub fn verify_authenticator(&self, code: &str) -> AppResult<()> {
        self.check_authenticator(code, None)
    }

    pub fn disable_authenticator(&self, password: &str, code: &str) -> AppResult<()> {
        self.check_authenticator(code, Some(password))
    }

    fn check_authenticator(&self, code: &str, disabling: Option<&str>) -> AppResult<()> {
        let mut guard = self.state.write();
        if let Some(password) = disabling {
            Self::authorize_change(&guard, password)?;
        }
        let Some((wrapped, last)) = &guard.meta.authenticator else {
            return Ok(());
        };
        let device = &guard.meta.device_id;
        let key = self.authenticator_key(device)?;
        let raw = unwrap_secret_bytes(&key, wrapped, device.as_bytes())?;
        let secret = std::str::from_utf8(&raw)
            .map_err(|_| AppError::CryptoIntegrityFailed("Authenticator 密钥格式异常".into()))?;
        let step = cn_core::verify_totp(secret, code, Some(*last))?;
        let mut meta = guard.meta.clone();
        meta.authenticator = disabling.is_none().then(|| (wrapped.clone(), step));
        save_security_meta(&self.data_dir, &meta, self.keyring.as_ref())?;
        guard.meta = meta;
        Ok(())
    }
}
