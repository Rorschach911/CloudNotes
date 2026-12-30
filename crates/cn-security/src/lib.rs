//! CloudNotes client PIN lock & defense-in-depth security manager (`cn-security`).
//!
//! Responsible for:
//! - Three-state lock machine: `Unlocked`, `QuickLocked`, `DeepLocked`
//! - Backend `SecurityGuard` enforcement for all protected IPC commands and `cn-blob://`
//! - In-memory `VaultKeys` key ring with immediate zeroize eviction on `DeepLocked` / grace expiry
//! - Stepped anti-brute-force cooldown (5 -> 30s, 8 -> 5m, 10 -> revoke PIN & wipe OS keyring)
//! - HMAC-SHA256 tamper-protected `security.meta`
//! - OS Keyring (`DeviceSecret`) integration and Windows idle/capture/Hello/session-power hooks
//! - Blind Quick Capture encrypted buffer when locked

pub mod blind_capture;
pub mod clock;
pub mod keyring_store;
pub mod manager;
pub mod meta;
pub mod pin;
pub mod windows_native;

pub use blind_capture::{BlindCaptureEntry, BlindCaptureQueue};
pub use clock::{Clock, ManualClock, SystemClock};
pub use cn_core::{AppError, AppResult, LockMode, LockState, PinFormat, SecurityPolicy, SecurityStatus};
pub use keyring_store::{CredentialStore, MemoryKeyringStore, DEFAULT_KEYRING_SERVICE};
#[cfg(feature = "os-keyring")]
pub use keyring_store::OsKeyringStore;
pub use manager::{SecurityGuard, SecurityManager};
pub use meta::{
    load_security_meta, save_security_meta, security_meta_path, SecurityMetaPayload,
    SignedSecurityMeta, ACCOUNT_BLIND_QUEUE_KEY, ACCOUNT_DEVICE_SECRET, ACCOUNT_META_HMAC_KEY,
    SECURITY_META_FILENAME,
};
pub use pin::{
    evaluate_pin_failure, hash_pin, validate_pin_format, Argon2HashRecord, PinFailureAction,
    PinHashRecord, COOLDOWN_TIER1_ATTEMPTS, COOLDOWN_TIER1_SECS, COOLDOWN_TIER2_ATTEMPTS,
    COOLDOWN_TIER2_SECS, PIN_REVOKE_ATTEMPTS,
};
pub use windows_native::{
    classify_win32_message, get_system_idle_secs, is_biometric_available,
    register_native_biometric_verifier, register_session_notification,
    set_window_exclude_from_capture, start_session_monitor, unregister_session_notification,
    verify_windows_hello, BiometricVerifier, MockBiometricVerifier, NativeBiometricVerifier,
    SessionMonitorHandle, SystemLockEvent, PBT_APMSUSPEND, WM_POWERBROADCAST,
    WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_LOGOFF,
};
