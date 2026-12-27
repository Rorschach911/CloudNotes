use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LockState {
    Unlocked,
    QuickLocked,
    DeepLocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PinFormat {
    Digits4,
    Digits6,
    Alphanumeric,
}

impl Default for PinFormat {
    fn default() -> Self {
        Self::Digits6
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SecurityPolicy {
    pub pin_enabled: bool,
    pub pin_format: PinFormat,
    /// Idle timeout in seconds (0 = never).
    pub auto_lock_idle_secs: u64,
    /// Grace period in seconds before QuickLocked escalates to DeepLocked (default 900s = 15m).
    pub deep_lock_grace_secs: u64,
    pub lock_on_startup: bool,
    pub lock_on_minimize: bool,
    pub lock_on_system_sleep: bool,
    pub immediate_deep_lock: bool,
    pub clear_clipboard_on_lock: bool,
    pub exclude_from_capture: bool,
    pub blind_quick_capture_when_locked: bool,
    pub biometric_enabled: bool,
    pub keychain_enabled: bool,
    pub mobile_background_grace_secs: u64,
    pub android_flag_secure: bool,
}

impl Default for SecurityPolicy {
    fn default() -> Self {
        Self {
            pin_enabled: false,
            pin_format: PinFormat::Digits6,
            auto_lock_idle_secs: 300,
            deep_lock_grace_secs: 900,
            lock_on_startup: true,
            lock_on_minimize: false,
            lock_on_system_sleep: true,
            immediate_deep_lock: false,
            clear_clipboard_on_lock: true,
            exclude_from_capture: false,
            blind_quick_capture_when_locked: false,
            biometric_enabled: false,
            keychain_enabled: true,
            mobile_background_grace_secs: 30,
            android_flag_secure: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SecurityStatus {
    #[serde(default)]
    pub pin_only: bool,
    pub initialized: bool,
    pub lock_state: LockState,
    pub pin_enabled: bool,
    pub pin_format: PinFormat,
    pub biometric_available: bool,
    pub lockout_until: Option<i64>,
    pub failed_pin_attempts: u8,
    pub pin_disabled_require_master: bool,
    pub active_workspace_id: Option<String>,
    pub policy: SecurityPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct InitMasterSecurityInput {
    pub master_password: String,
    pub pin_code: Option<String>,
    pub pin_format: Option<PinFormat>,
    pub enable_biometric: bool,
    pub enable_keychain: bool,
    pub initial_workspace_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct InitMasterSecurityResult {
    pub recovery_words: Vec<String>,
    pub default_workspace_id: String,
    pub status: SecurityStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UnlockRecoveryInput {
    pub mnemonic_words: Vec<String>,
    pub new_master_password: String,
    pub new_pin: Option<String>,
    pub new_pin_format: Option<PinFormat>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UpdateSecurityPolicyInput {
    pub new_pin: Option<String>,
    pub clear_pin: Option<bool>,
    pub current_master_password: Option<String>,
    pub policy: SecurityPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RotateMasterPasswordInput {
    pub current_master_password: String,
    pub new_master_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RotateMasterPasswordResult {
    pub workspaces_rotated: u32,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct InitPinInput {
    pub pin: String,
    pub initial_workspace_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct MigratePinInput {
    pub master_password: String,
    pub pin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct RecoverPinInput {
    pub mnemonic_words: Vec<String>,
    pub pin: String,
}
