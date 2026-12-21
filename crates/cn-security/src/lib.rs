//! CloudNotes client PIN lock & defense-in-depth security manager (`cn-security`).
//!
//! Responsible for:
//! - Three-state lock machine: `Unlocked`, `QuickLocked`, `DeepLocked`
//! - Backend `SecurityGuard` enforcement for all protected IPC commands and `cn-blob://`
//! - Stepped anti-brute-force cooldown (5 -> 30s, 8 -> 5m, 10 -> revoke PIN & wipe keychain)
//! - OS Keyring (`DeviceSecret`) integration and Windows idle/session/power monitoring

pub use cn_core::{AppError, AppResult, LockMode, LockState};
