//! Core three-state lock machine, defense-in-depth `SecurityGuard`, and in-memory `VaultKeys` ring.

mod account_login;
mod authenticator;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use cn_core::{
    AppError, AppResult, KeyMode, LockMode, LockState, PinFormat, RotateMasterPasswordResult,
    SecurityLockChangedEvent, SecurityPolicy, SecurityStatus, UpdateSecurityPolicyInput,
};
use cn_crypto::{generate_recovery_words, KdfParams, VaultKeys, VaultMeta};
use parking_lot::RwLock;
use zeroize::Zeroizing;

use crate::blind_capture::{BlindCaptureEntry, BlindCaptureQueue};
use crate::clock::Clock;
use crate::keyring_store::CredentialStore;
use crate::meta::{
    ensure_device_secret, get_device_secret, load_security_meta, purge_device_secret,
    save_security_meta, unwrap_master_for_biometric, unwrap_master_for_pin,
    wrap_master_for_biometric, wrap_master_for_pin, SecurityMetaPayload,
};
use crate::pin::{
    evaluate_pin_failure, hash_pin, hash_secret_argon2, remaining_cooldown_secs,
    verify_secret_argon2, PinFailureAction,
};
use crate::windows_native::{BiometricVerifier, SystemLockEvent};

type UnlockedVaultsMap = HashMap<String, Arc<VaultKeys>>;
type DeepUnlockPayload = (Zeroizing<String>, UnlockedVaultsMap);

/// Defense-in-depth guard trait enforced at every protected IPC command and `cn-blob://` handler.
pub trait SecurityGuard: Send + Sync {
    /// Rejects unless initialized AND `LockState::Unlocked`.
    fn require_unlocked(&self) -> AppResult<()>;

    /// Rejects unless initialized, `LockState::Unlocked`, AND the specified workspace's `VaultKeys`
    /// are currently loaded in the in-memory key ring.
    fn require_workspace_unlocked(&self, workspace_id: &str) -> AppResult<Arc<VaultKeys>>;
}

struct RuntimeState {
    meta: SecurityMetaPayload,
    pending_totp: Option<(Zeroizing<String>, Instant)>,
    lock_state: LockState,
    quick_locked_at: Option<i64>,
    /// In-memory key ring of unlocked workspaces. Evicted & zeroized immediately on `DeepLocked`.
    vault_keys: HashMap<String, Arc<VaultKeys>>,
    /// Held ONLY while `Unlocked` or `QuickLocked` to allow seamless `SharedMaster` workspace
    /// creation/switching; immediately zeroized and dropped on `DeepLocked`.
    cached_master_password: Option<Zeroizing<String>>,
}

impl RuntimeState {
    /// Immediately purge all in-memory key material (`VaultKeys` + cached master password).
    fn zeroize_and_evict_keys(&mut self) {
        self.vault_keys.clear();
        self.cached_master_password = None;
    }
}

/// Central security coordinator managing the three-state lock machine, PIN anti-brute-force,
/// OS keyring credential wrapping, in-memory `VaultKeys` key ring, and blind quick capture queue.
pub struct SecurityManager {
    data_dir: PathBuf,
    keyring: Arc<dyn CredentialStore>,
    clock: Arc<dyn Clock>,
    biometric: Arc<dyn BiometricVerifier>,
    kdf_override: Option<KdfParams>,
    blind_queue: BlindCaptureQueue,
    state: RwLock<RuntimeState>,
}

impl SecurityManager {
    /// Open or initialize a `SecurityManager` at `data_dir` using the native OS keyring
    /// (scoped per `data_dir`), system clock, native biometric verifier, and production Argon2id
    /// parameters (`64 MiB / 3 / 2`).
    ///
    /// If `security.meta` exists on disk but the OS keyring HMAC key is missing (e.g. migrating
    /// a vault directory to another machine or upgrading from an environment without persistent
    /// OS keyring), safely degrades into `DeepLocked` with PIN disabled so the user must verify
    /// with their Master Password or 24-word Recovery Kit to unlock and re-seal `security.meta`.
    #[cfg(feature = "os-keyring")]
    pub fn open(data_dir: impl AsRef<Path>) -> AppResult<Self> {
        use crate::{
            meta::load_security_meta_degraded_without_keyring_key, NativeBiometricVerifier,
            OsKeyringStore, SystemClock,
        };
        let data_dir = data_dir.as_ref().to_path_buf();
        let keyring: Arc<dyn CredentialStore> = Arc::new(OsKeyringStore::for_data_dir(&data_dir));
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let biometric: Arc<dyn BiometricVerifier> = Arc::new(NativeBiometricVerifier);
        match Self::with_dependencies(
            &data_dir,
            Arc::clone(&keyring),
            Arc::clone(&clock),
            Arc::clone(&biometric),
            None,
        ) {
            Ok(mgr) => Ok(mgr),
            Err(AppError::CryptoIntegrityFailed(msg)) if msg.contains("HMAC key missing") => {
                tracing::warn!(
                    "security.meta HMAC key missing from OS keyring; entering fail-safe DeepLocked master-password recovery mode"
                );
                let meta =
                    load_security_meta_degraded_without_keyring_key(&data_dir, keyring.as_ref())?
                        .unwrap_or_else(|| SecurityMetaPayload::uninitialized(clock.now_ms()));
                let blind_queue = BlindCaptureQueue::new(&data_dir);
                Ok(Self {
                    data_dir,
                    keyring,
                    clock,
                    biometric,
                    kdf_override: None,
                    blind_queue,
                    state: RwLock::new(RuntimeState {
                        meta,
                        pending_totp: None,
                        lock_state: LockState::DeepLocked,
                        quick_locked_at: None,
                        vault_keys: HashMap::new(),
                        cached_master_password: None,
                    }),
                })
            }
            Err(err) => Err(err),
        }
    }

    /// Construct a `SecurityManager` with custom injectable dependencies (ideal for tests and custom storage).
    pub fn with_dependencies(
        data_dir: impl AsRef<Path>,
        keyring: Arc<dyn CredentialStore>,
        clock: Arc<dyn Clock>,
        biometric: Arc<dyn BiometricVerifier>,
        kdf_override: Option<KdfParams>,
    ) -> AppResult<Self> {
        let data_dir = data_dir.as_ref().to_path_buf();
        let now = clock.now_ms();
        let meta = match load_security_meta(&data_dir, keyring.as_ref())? {
            Some(existing) => existing,
            None => SecurityMetaPayload::uninitialized(now),
        };

        // Cold startup ALWAYS starts DeepLocked with zero keys in memory (DESIGN-03 §5.1).
        let runtime = RuntimeState {
            meta,
            pending_totp: None,
            lock_state: LockState::DeepLocked,
            quick_locked_at: None,
            vault_keys: HashMap::new(),
            cached_master_password: None,
        };

        let blind_queue = BlindCaptureQueue::new(&data_dir);
        Ok(Self {
            data_dir,
            keyring,
            clock,
            biometric,
            kdf_override,
            blind_queue,
            state: RwLock::new(runtime),
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn keyring(&self) -> &dyn CredentialStore {
        self.keyring.as_ref()
    }

    /// First-run security initialization (DESIGN-04 `init_master_security`).
    ///
    /// Sets master password, optional PIN, optional OS keyring/biometric wrapping, generates
    /// 24-word BIP-39 recovery kit, persists HMAC-signed `security.meta`, and enters `Unlocked`.
    pub fn init_master_security(
        &self,
        master_password: &str,
        pin_code: Option<&str>,
        pin_format: PinFormat,
        enable_biometric: bool,
        enable_keychain: bool,
    ) -> AppResult<(Vec<String>, SecurityStatus)> {
        self.init_security(
            master_password,
            pin_code,
            pin_format,
            enable_biometric,
            enable_keychain,
            false,
        )
    }

    pub fn init_security(
        &self,
        master_password: &str,
        pin_code: Option<&str>,
        pin_format: PinFormat,
        enable_biometric: bool,
        enable_keychain: bool,
        pin_only: bool,
    ) -> AppResult<(Vec<String>, SecurityStatus)> {
        if pin_only && (pin_code.is_none() || enable_biometric || !enable_keychain) {
            return Err(AppError::InvalidInput("必须配置 PIN 和设备密钥。".into()));
        }
        cn_core::validate_password(master_password)?;

        let recovery_words = generate_recovery_words()?;
        let master_verifier = if pin_only {
            None
        } else {
            Some(hash_secret_argon2(master_password, self.kdf_override.clone())?.0)
        };

        let (pin_record, pin_hash_opt) = match pin_code {
            Some(pin) => {
                let (mut rec, digest) = hash_pin(pin, pin_format, self.kdf_override.clone())?;
                if pin_only {
                    rec.hash_b64 = crate::pin::pin_verifier(&digest);
                }
                (Some(rec), Some(digest))
            }
            None => (None, None),
        };

        let now = self.clock.now_ms();
        let mut guard = self.state.write();
        if guard.meta.initialized {
            return Err(AppError::InvalidInput(
                "application security is already initialized".to_string(),
            ));
        }

        let device_id = guard.meta.device_id.clone();
        let pin_enabled = pin_record.is_some();

        let (wrapped_master_pin, wrapped_master_biometric) =
            if enable_keychain && (pin_enabled || enable_biometric) {
                let device_secret = ensure_device_secret(self.keyring.as_ref())?;
                let wrapped_pin = match &pin_hash_opt {
                    Some(pin_hash) => Some(wrap_master_for_pin(
                        &device_secret,
                        pin_hash,
                        &device_id,
                        master_password,
                    )?),
                    None => None,
                };
                let wrapped_bio = if enable_biometric {
                    Some(wrap_master_for_biometric(
                        &device_secret,
                        &device_id,
                        master_password,
                    )?)
                } else {
                    None
                };
                (wrapped_pin, wrapped_bio)
            } else {
                purge_device_secret(self.keyring.as_ref())?;
                (None, None)
            };

        let policy = SecurityPolicy {
            pin_enabled,
            pin_format: PinFormat::Digits6,
            biometric_enabled: enable_biometric,
            keychain_enabled: enable_keychain,
            ..Default::default()
        };

        guard.meta.pin_only = pin_only;
        guard.meta.initialized = true;
        guard.meta.policy = policy;
        guard.meta.master_verifier = master_verifier;
        guard.meta.pin_record = pin_record;
        guard.meta.failed_pin_attempts = 0;
        guard.meta.lockout_until = None;
        guard.meta.pin_disabled_require_master = false;
        guard.meta.wrapped_master_pin = wrapped_master_pin;
        guard.meta.wrapped_master_biometric = wrapped_master_biometric;
        guard.meta.updated_at = now;

        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;

        guard.lock_state = LockState::Unlocked;
        guard.quick_locked_at = None;
        guard.cached_master_password = Some(Zeroizing::new(master_password.to_string()));

        let status = self.build_status_locked(&guard);
        Ok((recovery_words, status))
    }

    /// Return current [`SecurityStatus`] after checking grace-period escalation.
    pub fn get_security_status(&self) -> SecurityStatus {
        let _ = self.check_grace_escalation();
        let guard = self.state.read();
        self.build_status_locked(&guard)
    }

    /// Return current lock state after checking grace-period escalation.
    pub fn lock_state(&self) -> LockState {
        let _ = self.check_grace_escalation();
        self.state.read().lock_state
    }

    /// Return how many workspaces currently have unlocked `VaultKeys` loaded in memory.
    pub fn unlocked_workspace_count(&self) -> usize {
        self.state.read().vault_keys.len()
    }

    /// Check whether a specific workspace currently has keys loaded in memory.
    pub fn is_workspace_unlocked(&self, workspace_id: &str) -> bool {
        let _ = self.check_grace_escalation();
        let guard = self.state.read();
        guard.lock_state == LockState::Unlocked && guard.vault_keys.contains_key(workspace_id)
    }

    /// Set the active workspace id (persisted in `security.meta` when initialized).
    pub fn set_active_workspace_id(&self, workspace_id: Option<String>) -> AppResult<()> {
        self.require_unlocked()?;
        let mut guard = self.state.write();
        guard.meta.active_workspace_id = workspace_id;
        guard.meta.updated_at = self.clock.now_ms();
        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())
    }

    /// Register freshly created or unlocked `VaultKeys` into the in-memory key ring.
    pub fn register_workspace_keys(
        &self,
        workspace_id: impl Into<String>,
        keys: VaultKeys,
    ) -> AppResult<Arc<VaultKeys>> {
        self.require_unlocked()?;
        let arc = Arc::new(keys);
        self.state
            .write()
            .vault_keys
            .insert(workspace_id.into(), Arc::clone(&arc));
        Ok(arc)
    }

    /// Evict and zeroize a single workspace's `VaultKeys` (e.g. when leaving an independent-password vault).
    pub fn evict_workspace_keys(&self, workspace_id: &str) {
        self.state.write().vault_keys.remove(workspace_id);
    }

    /// Unlock an independent high-security workspace and add its `VaultKeys` to the key ring.
    pub fn unlock_independent_workspace(
        &self,
        workspace_meta: &VaultMeta,
        password: &str,
    ) -> AppResult<Arc<VaultKeys>> {
        self.require_unlocked()?;
        let keys = workspace_meta.unlock_with_password(password)?;
        self.register_workspace_keys(workspace_meta.workspace_id.clone(), keys)
    }

    /// Return a clone of the cached master password while unlocked (for creating new `SharedMaster` workspaces).
    pub fn get_cached_master_password(&self) -> AppResult<Zeroizing<String>> {
        self.require_unlocked()?;
        let guard = self.state.read();
        guard
            .cached_master_password
            .clone()
            .ok_or(AppError::ClientLocked {
                mode: LockMode::Deep,
            })
    }

    /// Transition the client into `QuickLocked` or `DeepLocked` (DESIGN-03 §5.1).
    ///
    /// When `deep == true`, `policy.immediate_deep_lock == true`, or PIN is not enabled/available,
    /// immediately evicts and zeroizes all in-memory `VaultKeys` and enters `DeepLocked`.
    pub fn lock_client(&self, deep: bool, reason: impl Into<String>) -> SecurityLockChangedEvent {
        let reason = reason.into();
        let now = self.clock.now_ms();
        let mut guard = self.state.write();

        guard.pending_totp = None;
        let force_deep = deep
            || !guard.meta.initialized
            || guard.meta.policy.immediate_deep_lock
            || !guard.meta.policy.pin_enabled
            || guard.meta.pin_disabled_require_master;

        if force_deep {
            guard.zeroize_and_evict_keys();
            guard.lock_state = LockState::DeepLocked;
            guard.quick_locked_at = None;
        } else if guard.lock_state != LockState::DeepLocked {
            guard.lock_state = LockState::QuickLocked;
            if guard.quick_locked_at.is_none() {
                guard.quick_locked_at = Some(now);
            }
        }

        SecurityLockChangedEvent {
            lock_state: guard.lock_state,
            reason,
            lockout_until: guard.meta.lockout_until,
        }
    }

    /// Escalate `QuickLocked` -> `DeepLocked` once `deep_lock_grace_secs` has elapsed,
    /// immediately evicting and zeroizing all in-memory `VaultKeys`.
    pub fn check_grace_escalation(&self) -> Option<SecurityLockChangedEvent> {
        let now = self.clock.now_ms();
        let mut guard = self.state.write();
        if guard.lock_state != LockState::QuickLocked {
            return None;
        }
        let locked_at = guard.quick_locked_at?;
        let grace_ms = (guard.meta.policy.deep_lock_grace_secs as i64).saturating_mul(1000);
        if now.saturating_sub(locked_at) >= grace_ms {
            guard.zeroize_and_evict_keys();
            guard.lock_state = LockState::DeepLocked;
            guard.quick_locked_at = None;
            return Some(SecurityLockChangedEvent {
                lock_state: LockState::DeepLocked,
                reason: "grace_period_expired".to_string(),
                lockout_until: guard.meta.lockout_until,
            });
        }
        None
    }

    /// Translate a native [`SystemLockEvent`] (e.g. `Win+L`, sleep, idle, minimize) into a lock transition.
    pub fn handle_system_event(&self, event: SystemLockEvent) -> Option<SecurityLockChangedEvent> {
        let policy = self.state.read().meta.policy.clone();
        if !self.state.read().meta.initialized {
            return None;
        }
        match event {
            SystemLockEvent::SessionLock => {
                if policy.lock_on_system_sleep {
                    Some(self.lock_client(true, "os_session_lock"))
                } else {
                    None
                }
            }
            SystemLockEvent::SessionLogoff => Some(self.lock_client(true, "os_session_logoff")),
            SystemLockEvent::PowerSuspend => {
                if policy.lock_on_system_sleep {
                    Some(self.lock_client(true, "os_power_suspend"))
                } else {
                    None
                }
            }
            SystemLockEvent::IdleTimeout => {
                if policy.auto_lock_idle_secs > 0 {
                    Some(self.lock_client(policy.immediate_deep_lock, "idle_timeout"))
                } else {
                    None
                }
            }
            SystemLockEvent::Minimize => {
                if policy.lock_on_minimize {
                    Some(self.lock_client(policy.immediate_deep_lock, "window_minimized"))
                } else {
                    None
                }
            }
            SystemLockEvent::Manual => Some(self.lock_client(policy.immediate_deep_lock, "manual")),
        }
    }

    /// Unlock using the client PIN with stepped anti-brute-force enforcement (DESIGN-03 §5.3 & §5.5).
    ///
    /// - From `QuickLocked`: millisecond resume without touching Argon2id on vaults.
    /// - From `DeepLocked`: unwraps master credential via `HKDF(DeviceSecret, PIN_Hash)` (when
    ///   `keychain_enabled == true`) and unlocks all `SharedMaster` workspaces in `workspace_metas`.
    pub fn unlock_with_pin(
        &self,
        pin: &str,
        workspace_metas: &[VaultMeta],
    ) -> AppResult<SecurityStatus> {
        let _ = self.check_grace_escalation();
        let now = self.clock.now_ms();

        // Snapshot metadata for verification without holding the write lock across Argon2id.
        let (pin_record, current_lock_state, device_id, policy, wrapped_pin, pin_only) = {
            let guard = self.state.read();
            if !guard.meta.initialized {
                return Err(AppError::NotInitialized);
            }
            if guard.meta.pin_disabled_require_master {
                return Err(AppError::PinDisabledRequireMaster);
            }
            if let Some(retry_after_sec) = remaining_cooldown_secs(guard.meta.lockout_until, now) {
                return Err(AppError::LockoutCooldown { retry_after_sec });
            }
            let pin_record =
                guard.meta.pin_record.clone().ok_or_else(|| {
                    AppError::InvalidInput("PIN lock is not configured".to_string())
                })?;
            if !guard.meta.policy.pin_enabled {
                return Err(AppError::InvalidInput("PIN lock is disabled".to_string()));
            }
            (
                pin_record,
                guard.lock_state,
                guard.meta.device_id.clone(),
                guard.meta.policy.clone(),
                guard.meta.wrapped_master_pin.clone(),
                guard.meta.pin_only,
            )
        };

        // Verify PIN with Argon2id (outside lock).
        let verified_pin_hash = if pin_only {
            crate::pin::verify_pin_only(pin, &pin_record)?
        } else {
            verify_secret_argon2(pin, &pin_record.kdf, &pin_record.hash_b64)?
        };

        let pin_hash = match verified_pin_hash {
            Some(hash) => hash,
            None => {
                // Apply stepped anti-brute-force accounting.
                let mut guard = self.state.write();
                guard.meta.failed_pin_attempts = guard.meta.failed_pin_attempts.saturating_add(1);
                guard.meta.updated_at = now;
                let action = evaluate_pin_failure(guard.meta.failed_pin_attempts, now);

                match action {
                    PinFailureAction::AllowRetry { remaining_attempts } => {
                        guard.meta.lockout_until = None;
                        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;
                        return Err(AppError::InvalidCredentials { remaining_attempts });
                    }
                    PinFailureAction::Cooldown {
                        retry_after_sec,
                        lockout_until_ms,
                    } => {
                        guard.meta.lockout_until = Some(lockout_until_ms);
                        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;
                        return Err(AppError::LockoutCooldown { retry_after_sec });
                    }
                    PinFailureAction::RevokePinAndPurgeKeyring => {
                        guard.meta.pin_disabled_require_master = true;
                        guard.meta.lockout_until = None;
                        guard.meta.pin_record = None;
                        guard.meta.policy.pin_enabled = false;
                        guard.meta.wrapped_master_pin = None;
                        guard.meta.wrapped_master_biometric = None;
                        // IMMEDIATELY purge OS keyring DeviceSecret & drop all in-memory VaultKeys!
                        purge_device_secret(self.keyring.as_ref())?;
                        guard.zeroize_and_evict_keys();
                        guard.lock_state = LockState::DeepLocked;
                        guard.quick_locked_at = None;
                        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;
                        return Err(AppError::PinDisabledRequireMaster);
                    }
                }
            }
        };

        // PIN matched! Determine whether we need to unwrap vaults from DeepLocked.
        let mut unlocked_map: Option<DeepUnlockPayload> = None;
        if current_lock_state == LockState::DeepLocked {
            if !policy.keychain_enabled {
                return Err(AppError::ClientLocked {
                    mode: LockMode::Deep,
                });
            }
            let wrapped = wrapped_pin.ok_or(AppError::ClientLocked {
                mode: LockMode::Deep,
            })?;
            let device_secret =
                get_device_secret(self.keyring.as_ref())?.ok_or(AppError::ClientLocked {
                    mode: LockMode::Deep,
                })?;
            let master_password =
                unwrap_master_for_pin(&device_secret, &pin_hash, &device_id, &wrapped)?;
            let map = unlock_shared_workspaces(&master_password, workspace_metas)?;
            unlocked_map = Some((master_password, map));
        }

        let mut guard = self.state.write();
        guard.meta.failed_pin_attempts = 0;
        guard.meta.lockout_until = None;
        guard.meta.updated_at = now;
        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;

        if let Some((master_password, map)) = unlocked_map {
            guard.vault_keys.extend(map);
            guard.cached_master_password = Some(master_password);
        }
        guard.lock_state = LockState::Unlocked;
        guard.quick_locked_at = None;

        Ok(self.build_status_locked(&guard))
    }

    /// Unlock the client and all `SharedMaster` workspaces with the full master password.
    ///
    /// Also clears any PIN lockout cooldown or 10-failure PIN revocation flag.
    pub fn unlock_with_password(
        &self,
        master_password: &str,
        workspace_metas: &[VaultMeta],
    ) -> AppResult<SecurityStatus> {
        let now = self.clock.now_ms();
        let (verifier, device_id, policy, pin_record_exists) = {
            let guard = self.state.read();
            if !guard.meta.initialized {
                return Err(AppError::NotInitialized);
            }
            (
                guard.meta.master_verifier.clone(),
                guard.meta.device_id.clone(),
                guard.meta.policy.clone(),
                guard.meta.pin_record.is_some(),
            )
        };

        if self.state.read().meta.pin_only {
            return Err(AppError::InvalidInput("请使用 PIN 解锁。".into()));
        }
        // Verify against `master_verifier` when present.
        if let Some(rec) = verifier {
            if verify_secret_argon2(master_password, &rec.kdf, &rec.hash_b64)?.is_none() {
                return Err(AppError::InvalidCredentials {
                    remaining_attempts: u8::MAX,
                });
            }
        }

        // Unlock all `SharedMaster` workspaces.
        let unlocked_map = unlock_shared_workspaces(master_password, workspace_metas)?;

        let mut guard = self.state.write();
        guard.meta.failed_pin_attempts = 0;
        guard.meta.lockout_until = None;
        guard.meta.pin_disabled_require_master = false;
        guard.meta.updated_at = now;

        // If biometric + keychain is enabled and biometric envelope was purged after 10th fail,
        // re-provision biometric envelope (PIN envelope will be re-provisioned once user re-enters/sets PIN).
        if policy.keychain_enabled
            && policy.biometric_enabled
            && guard.meta.wrapped_master_biometric.is_none()
        {
            let device_secret = ensure_device_secret(self.keyring.as_ref())?;
            guard.meta.wrapped_master_biometric = Some(wrap_master_for_biometric(
                &device_secret,
                &device_id,
                master_password,
            )?);
        }
        let _ = pin_record_exists;

        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;

        guard.vault_keys.extend(unlocked_map);
        guard.cached_master_password = Some(Zeroizing::new(master_password.to_string()));
        guard.lock_state = LockState::Unlocked;
        guard.quick_locked_at = None;

        Ok(self.build_status_locked(&guard))
    }

    /// Unlock via platform biometric verification (e.g. Windows Hello).
    pub fn unlock_with_biometric(
        &self,
        reason: &str,
        workspace_metas: &[VaultMeta],
    ) -> AppResult<SecurityStatus> {
        let _ = self.check_grace_escalation();
        let now = self.clock.now_ms();

        let (current_lock_state, device_id, policy, wrapped_bio) = {
            let guard = self.state.read();
            if !guard.meta.initialized {
                return Err(AppError::NotInitialized);
            }
            if guard.meta.pin_disabled_require_master {
                return Err(AppError::PinDisabledRequireMaster);
            }
            if !guard.meta.policy.biometric_enabled {
                return Err(AppError::InvalidInput(
                    "biometric unlock is not enabled".to_string(),
                ));
            }
            (
                guard.lock_state,
                guard.meta.device_id.clone(),
                guard.meta.policy.clone(),
                guard.meta.wrapped_master_biometric.clone(),
            )
        };

        if !self.biometric.is_available() {
            return Err(AppError::InvalidInput(
                "biometric hardware/Windows Hello is not available".to_string(),
            ));
        }
        let ok = self.biometric.verify(reason)?;
        if !ok {
            return Err(AppError::InvalidCredentials {
                remaining_attempts: u8::MAX,
            });
        }

        let mut unlocked_map: Option<DeepUnlockPayload> = None;
        if current_lock_state == LockState::DeepLocked {
            if !policy.keychain_enabled {
                return Err(AppError::ClientLocked {
                    mode: LockMode::Deep,
                });
            }
            let wrapped = wrapped_bio.ok_or(AppError::ClientLocked {
                mode: LockMode::Deep,
            })?;
            let device_secret =
                get_device_secret(self.keyring.as_ref())?.ok_or(AppError::ClientLocked {
                    mode: LockMode::Deep,
                })?;
            let master_password =
                unwrap_master_for_biometric(&device_secret, &device_id, &wrapped)?;
            let map = unlock_shared_workspaces(&master_password, workspace_metas)?;
            unlocked_map = Some((master_password, map));
        }

        let mut guard = self.state.write();
        guard.meta.failed_pin_attempts = 0;
        guard.meta.lockout_until = None;
        guard.meta.updated_at = now;
        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;

        if let Some((master_password, map)) = unlocked_map {
            guard.vault_keys.extend(map);
            guard.cached_master_password = Some(master_password);
        }
        guard.lock_state = LockState::Unlocked;
        guard.quick_locked_at = None;

        Ok(self.build_status_locked(&guard))
    }

    /// Unlock all `SharedMaster` workspaces with the 24-word BIP-39 recovery kit,
    /// reset the master password (and optional new PIN), and return the updated `VaultMeta` list.
    pub fn unlock_with_recovery_kit(
        &self,
        recovery_words: &[String],
        new_master_password: &str,
        new_pin: Option<&str>,
        new_pin_format: Option<PinFormat>,
        workspace_metas: &[VaultMeta],
    ) -> AppResult<(Vec<VaultMeta>, SecurityStatus)> {
        self.recover_security(
            recovery_words,
            new_master_password,
            new_pin,
            new_pin_format,
            workspace_metas,
            false,
        )
    }

    pub fn recover_security(
        &self,
        recovery_words: &[String],
        new_master_password: &str,
        new_pin: Option<&str>,
        new_pin_format: Option<PinFormat>,
        workspace_metas: &[VaultMeta],
        pin_only: bool,
    ) -> AppResult<(Vec<VaultMeta>, SecurityStatus)> {
        if pin_only && new_pin.is_none() || !pin_only && self.state.read().meta.pin_only {
            return Err(AppError::InvalidInput("恢复时需设置 PIN。".into()));
        }
        cn_core::validate_password(new_master_password)?;
        if !self.state.read().meta.initialized {
            return Err(AppError::NotInitialized);
        }

        // A valid BIP-39 checksum alone never proves ownership of this installation.
        if !workspace_metas
            .iter()
            .any(|m| m.key_mode == KeyMode::SharedMaster)
        {
            return Err(AppError::InvalidInput(
                "找不到可验证恢复词的共享主密码保险库。".into(),
            ));
        }
        let _ = cn_crypto::validate_recovery_words(recovery_words)?;

        let mut updated_metas = Vec::with_capacity(workspace_metas.len());
        let mut unlocked_keys = HashMap::new();
        for meta in workspace_metas {
            if meta.key_mode == KeyMode::SharedMaster {
                let (updated, keys) = meta.reset_password_with_recovery(
                    recovery_words,
                    new_master_password,
                    self.kdf_override.clone(),
                )?;
                unlocked_keys.insert(updated.workspace_id.clone(), Arc::new(keys));
                updated_metas.push(updated);
            } else {
                updated_metas.push(meta.clone());
            }
        }

        let master_verifier = if pin_only {
            None
        } else {
            Some(hash_secret_argon2(new_master_password, self.kdf_override.clone())?.0)
        };

        let now = self.clock.now_ms();
        let mut guard = self.state.write();
        let device_id = guard.meta.device_id.clone();

        let pin_fmt = new_pin_format.unwrap_or(PinFormat::Digits6);
        let (pin_record, pin_hash_opt) = match new_pin {
            Some(pin) => {
                let (mut rec, digest) = hash_pin(pin, pin_fmt, self.kdf_override.clone())?;
                if pin_only {
                    rec.hash_b64 = crate::pin::pin_verifier(&digest);
                    guard.meta.policy.biometric_enabled = false;
                    guard.meta.policy.keychain_enabled = true;
                }
                guard.meta.policy.pin_enabled = true;
                guard.meta.policy.pin_format = pin_fmt;
                (Some(rec), Some(digest))
            }
            None => {
                guard.meta.policy.pin_enabled = false;
                (None, None)
            }
        };

        let keychain_enabled = guard.meta.policy.keychain_enabled;
        let bio_enabled = guard.meta.policy.biometric_enabled;
        if keychain_enabled && (pin_hash_opt.is_some() || bio_enabled) {
            let device_secret = ensure_device_secret(self.keyring.as_ref())?;
            guard.meta.wrapped_master_pin = match &pin_hash_opt {
                Some(pin_hash) => Some(wrap_master_for_pin(
                    &device_secret,
                    pin_hash,
                    &device_id,
                    new_master_password,
                )?),
                None => None,
            };
            guard.meta.wrapped_master_biometric = if bio_enabled {
                Some(wrap_master_for_biometric(
                    &device_secret,
                    &device_id,
                    new_master_password,
                )?)
            } else {
                None
            };
        } else {
            purge_device_secret(self.keyring.as_ref())?;
            guard.meta.wrapped_master_pin = None;
            guard.meta.wrapped_master_biometric = None;
        }

        let mut recovered = guard.meta.clone();
        recovered.pin_only = pin_only;
        recovered.master_verifier = master_verifier;
        recovered.pin_record = pin_record;
        recovered.failed_pin_attempts = 0;
        recovered.lockout_until = None;
        recovered.pin_disabled_require_master = false;
        recovered.authenticator = None;
        recovered.updated_at = now;
        save_security_meta(&self.data_dir, &recovered, self.keyring.as_ref())?;
        guard.meta = recovered;
        guard.pending_totp = None;
        guard.vault_keys.extend(unlocked_keys);
        guard.cached_master_password = Some(Zeroizing::new(new_master_password.to_string()));
        guard.lock_state = LockState::Unlocked;
        guard.quick_locked_at = None;

        let status = self.build_status_locked(&guard);
        Ok((updated_metas, status))
    }

    /// Instant envelope master password rotation (DESIGN-03 §3.4).
    /// Re-wraps each `SharedMaster` workspace's DEK without touching databases or `.cnblob` files.
    pub fn rotate_master_password(
        &self,
        current_master_password: &str,
        new_master_password: &str,
        workspace_metas: &[VaultMeta],
    ) -> AppResult<(Vec<VaultMeta>, RotateMasterPasswordResult)> {
        self.require_unlocked()?;
        cn_core::validate_password(new_master_password)?;

        if self.state.read().meta.pin_only {
            return Err(AppError::InvalidInput("当前保险库仅使用 PIN。".into()));
        }
        let started = Instant::now();
        let verifier = self.state.read().meta.master_verifier.clone();
        if let Some(rec) = verifier {
            if verify_secret_argon2(current_master_password, &rec.kdf, &rec.hash_b64)?.is_none() {
                return Err(AppError::InvalidCredentials {
                    remaining_attempts: u8::MAX,
                });
            }
        }

        let mut rotated_metas = Vec::with_capacity(workspace_metas.len());
        let mut rotated_count: u32 = 0;
        for meta in workspace_metas {
            if meta.key_mode == KeyMode::SharedMaster {
                let updated = meta.rotate_master_password(
                    current_master_password,
                    new_master_password,
                    self.kdf_override.clone(),
                )?;
                rotated_metas.push(updated);
                rotated_count += 1;
            } else {
                rotated_metas.push(meta.clone());
            }
        }

        let (new_verifier, _) = hash_secret_argon2(new_master_password, self.kdf_override.clone())?;
        let now = self.clock.now_ms();
        let mut guard = self.state.write();
        let device_id = guard.meta.device_id.clone();

        guard.meta.master_verifier = Some(new_verifier);
        // Re-wrap biometric envelope if active; PIN envelope needs PIN hash so if PIN was set,
        // re-wrap using stored PIN hash bytes directly!
        if guard.meta.policy.keychain_enabled {
            let device_secret = ensure_device_secret(self.keyring.as_ref())?;
            if let Some(ref pin_rec) = guard.meta.pin_record {
                if let Ok(pin_hash_vec) = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    &pin_rec.hash_b64,
                ) {
                    if let Ok(pin_hash) = <[u8; 32]>::try_from(pin_hash_vec.as_slice()) {
                        guard.meta.wrapped_master_pin = Some(wrap_master_for_pin(
                            &device_secret,
                            &pin_hash,
                            &device_id,
                            new_master_password,
                        )?);
                    }
                }
            }
            if guard.meta.policy.biometric_enabled {
                guard.meta.wrapped_master_biometric = Some(wrap_master_for_biometric(
                    &device_secret,
                    &device_id,
                    new_master_password,
                )?);
            }
        }

        guard.meta.updated_at = now;
        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;
        guard.cached_master_password = Some(Zeroizing::new(new_master_password.to_string()));

        let elapsed_ms = started.elapsed().as_millis() as u64;
        Ok((
            rotated_metas,
            RotateMasterPasswordResult {
                workspaces_rotated: rotated_count,
                elapsed_ms,
            },
        ))
    }

    /// Update security policy, change/clear PIN, or toggle keychain/biometric托管 (DESIGN-04).
    pub fn update_security_policy(
        &self,
        input: UpdateSecurityPolicyInput,
    ) -> AppResult<SecurityStatus> {
        self.require_unlocked()?;
        let now = self.clock.now_ms();

        let pin_only = self.state.read().meta.pin_only;
        if pin_only
            && (input.clear_pin.unwrap_or(false)
                || !input.policy.pin_enabled
                || !input.policy.keychain_enabled
                || input.current_master_password.is_some())
        {
            return Err(AppError::InvalidInput(
                "PIN 模式不能关闭设备密钥或 PIN 解锁。".into(),
            ));
        }
        // Prepare new PIN hash outside write lock if requested.
        let new_pin_hashed = match input.new_pin.as_deref() {
            Some(pin) => {
                let (mut rec, digest) =
                    hash_pin(pin, input.policy.pin_format, self.kdf_override.clone())?;
                if pin_only {
                    rec.hash_b64 = crate::pin::pin_verifier(&digest);
                }
                Some((rec, digest))
            }
            None => None,
        };

        let mut guard = self.state.write();
        let device_id = guard.meta.device_id.clone();

        // Never wrap an unverified password, which would break the next keychain unlock.
        if let (Some(password), Some(verifier)) = (
            input.current_master_password.as_deref(),
            guard.meta.master_verifier.as_ref(),
        ) {
            if verify_secret_argon2(password, &verifier.kdf, &verifier.hash_b64)?.is_none() {
                return Err(AppError::InvalidInput("主密码错误。".into()));
            }
        }
        let master_pw: Option<Zeroizing<String>> = input
            .current_master_password
            .map(Zeroizing::new)
            .or_else(|| guard.cached_master_password.clone());

        guard.meta.policy = input.policy;
        // Retain the format needed to unlock with an existing PIN until it is replaced.
        guard.meta.policy.pin_format =
            if new_pin_hashed.is_none() && !input.clear_pin.unwrap_or(false) {
                guard
                    .meta
                    .pin_record
                    .as_ref()
                    .map(|p| p.format)
                    .unwrap_or(PinFormat::Digits6)
            } else {
                PinFormat::Digits6
            };

        if input.clear_pin.unwrap_or(false) {
            guard.meta.pin_record = None;
            guard.meta.wrapped_master_pin = None;
            guard.meta.policy.pin_enabled = false;
            guard.meta.failed_pin_attempts = 0;
            guard.meta.lockout_until = None;
            guard.meta.pin_disabled_require_master = false;
        } else if let Some((rec, pin_hash)) = new_pin_hashed {
            guard.meta.pin_record = Some(rec);
            guard.meta.policy.pin_enabled = true;
            guard.meta.failed_pin_attempts = 0;
            guard.meta.lockout_until = None;
            guard.meta.pin_disabled_require_master = false;
            if guard.meta.policy.keychain_enabled {
                if let Some(ref pw) = master_pw {
                    let device_secret = ensure_device_secret(self.keyring.as_ref())?;
                    guard.meta.wrapped_master_pin = Some(wrap_master_for_pin(
                        &device_secret,
                        &pin_hash,
                        &device_id,
                        pw,
                    )?);
                }
            }
        } else if guard.meta.pin_record.is_none() {
            guard.meta.policy.pin_enabled = false;
        }

        if guard.meta.policy.keychain_enabled {
            if let Some(ref pw) = master_pw {
                let need_pin_wrap = guard.meta.policy.pin_enabled
                    && guard.meta.wrapped_master_pin.is_none()
                    && guard.meta.pin_record.is_some();
                let need_bio_wrap = guard.meta.policy.biometric_enabled
                    && guard.meta.wrapped_master_biometric.is_none();

                if need_pin_wrap || need_bio_wrap {
                    let device_secret = ensure_device_secret(self.keyring.as_ref())?;
                    if need_pin_wrap {
                        if let Some(ref pin_rec) = guard.meta.pin_record {
                            if let Ok(pin_hash_vec) = base64::Engine::decode(
                                &base64::engine::general_purpose::STANDARD,
                                &pin_rec.hash_b64,
                            ) {
                                if let Ok(pin_hash) = <[u8; 32]>::try_from(pin_hash_vec.as_slice())
                                {
                                    guard.meta.wrapped_master_pin = Some(wrap_master_for_pin(
                                        &device_secret,
                                        &pin_hash,
                                        &device_id,
                                        pw,
                                    )?);
                                }
                            }
                        }
                    }
                    if need_bio_wrap {
                        guard.meta.wrapped_master_biometric =
                            Some(wrap_master_for_biometric(&device_secret, &device_id, pw)?);
                    }
                }
            }
            if !guard.meta.policy.biometric_enabled {
                guard.meta.wrapped_master_biometric = None;
            }
        } else {
            purge_device_secret(self.keyring.as_ref())?;
            guard.meta.wrapped_master_pin = None;
            guard.meta.wrapped_master_biometric = None;
        }

        guard.meta.updated_at = now;
        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;
        Ok(self.build_status_locked(&guard))
    }

    /// 独立开启或关闭本地保险库的生物认证解锁（仅解锁态可用，自动封装或清除生物认证密钥）。
    pub fn set_biometric_enabled(&self, enabled: bool) -> AppResult<SecurityStatus> {
        self.require_unlocked()?;
        let now = self.clock.now_ms();
        let mut guard = self.state.write();
        if !guard.meta.policy.keychain_enabled && enabled {
            return Err(AppError::InvalidInput(
                "请先启用系统钥匙串托管后再开启生物认证解锁。".into(),
            ));
        }
        guard.meta.policy.biometric_enabled = enabled;
        if enabled {
            let pw = guard
                .cached_master_password
                .clone()
                .ok_or(AppError::ClientLocked {
                    mode: LockMode::Deep,
                })?;
            let device_id = guard.meta.device_id.clone();
            let device_secret = ensure_device_secret(self.keyring.as_ref())?;
            guard.meta.wrapped_master_biometric =
                Some(wrap_master_for_biometric(&device_secret, &device_id, &pw)?);
        } else {
            guard.meta.wrapped_master_biometric = None;
        }
        guard.meta.updated_at = now;
        save_security_meta(&self.data_dir, &guard.meta, self.keyring.as_ref())?;
        Ok(self.build_status_locked(&guard))
    }

    /// Enqueue a quick capture while locked if `blind_quick_capture_when_locked` is enabled.
    ///
    /// Rejects with `AppError::ClientLocked` when locked and blind capture is disabled.
    /// Never exposes any existing notes or previously queued captures.
    pub fn enqueue_blind_capture(&self, content: &str, tags: Vec<String>) -> AppResult<String> {
        let _ = self.check_grace_escalation();
        let now = self.clock.now_ms();
        {
            let guard = self.state.read();
            if !guard.meta.initialized {
                return Err(AppError::NotInitialized);
            }
            match guard.lock_state {
                LockState::Unlocked => {}
                LockState::QuickLocked => {
                    if !guard.meta.policy.blind_quick_capture_when_locked {
                        return Err(AppError::ClientLocked {
                            mode: LockMode::Quick,
                        });
                    }
                }
                LockState::DeepLocked => {
                    if !guard.meta.policy.blind_quick_capture_when_locked {
                        return Err(AppError::ClientLocked {
                            mode: LockMode::Deep,
                        });
                    }
                }
            }
        }
        self.blind_queue
            .enqueue(self.keyring.as_ref(), content, tags, now)
    }

    /// Decrypt and drain all queued blind quick captures (requires `Unlocked` via `SecurityGuard`).
    pub fn drain_blind_captures(&self) -> AppResult<Vec<BlindCaptureEntry>> {
        self.require_unlocked()?;
        self.blind_queue.drain(self.keyring.as_ref())
    }

    /// Count encrypted blind captures waiting to be drained on unlock.
    pub fn pending_blind_capture_count(&self) -> usize {
        self.blind_queue.pending_count()
    }

    fn build_status_locked(&self, guard: &RuntimeState) -> SecurityStatus {
        let now = self.clock.now_ms();
        let active_lockout = guard.meta.lockout_until.filter(|&until| until > now);
        SecurityStatus {
            initialized: guard.meta.initialized,
            pin_only: guard.meta.pin_only,
            lock_state: guard.lock_state,
            pin_enabled: guard.meta.policy.pin_enabled && guard.meta.pin_record.is_some(),
            pin_format: guard.meta.policy.pin_format,
            biometric_available: self.biometric.is_available(),
            lockout_until: active_lockout,
            failed_pin_attempts: guard.meta.failed_pin_attempts,
            pin_disabled_require_master: guard.meta.pin_disabled_require_master,
            active_workspace_id: guard.meta.active_workspace_id.clone(),
            policy: guard.meta.policy.clone(),
        }
    }
}

impl SecurityGuard for SecurityManager {
    fn require_unlocked(&self) -> AppResult<()> {
        let _ = self.check_grace_escalation();
        let guard = self.state.read();
        if !guard.meta.initialized {
            return Err(AppError::NotInitialized);
        }
        match guard.lock_state {
            LockState::Unlocked => Ok(()),
            LockState::QuickLocked => Err(AppError::ClientLocked {
                mode: LockMode::Quick,
            }),
            LockState::DeepLocked => Err(AppError::ClientLocked {
                mode: LockMode::Deep,
            }),
        }
    }

    fn require_workspace_unlocked(&self, workspace_id: &str) -> AppResult<Arc<VaultKeys>> {
        self.require_unlocked()?;
        let guard = self.state.read();
        guard
            .vault_keys
            .get(workspace_id)
            .cloned()
            .ok_or_else(|| AppError::WorkspaceLocked {
                workspace_id: workspace_id.to_string(),
            })
    }
}

fn unlock_shared_workspaces(
    master_password: &str,
    workspace_metas: &[VaultMeta],
) -> AppResult<HashMap<String, Arc<VaultKeys>>> {
    let mut map = HashMap::new();
    for meta in workspace_metas {
        if meta.key_mode == KeyMode::SharedMaster {
            let keys = meta.unlock_with_password(master_password).map_err(|_| {
                AppError::InvalidCredentials {
                    remaining_attempts: u8::MAX,
                }
            })?;
            map.insert(meta.workspace_id.clone(), Arc::new(keys));
        }
    }
    Ok(map)
}
