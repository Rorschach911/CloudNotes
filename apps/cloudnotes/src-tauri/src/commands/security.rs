use std::sync::Arc;

use cn_core::{
    AppResult, BackgroundRunConfig, InitMasterSecurityInput, InitMasterSecurityResult, LockState,
    RotateMasterPasswordInput, RotateMasterPasswordResult, SecurityLockChangedEvent,
    SecurityStatus, UnlockRecoveryInput, UpdateSecurityPolicyInput, EVENT_SECURITY_LOCK_CHANGED,
};
use tauri::{AppHandle, Emitter, State};

use crate::desktop_native::{
    apply_lock_side_effects, mark_user_active_unlock, sync_window_privacy,
};
use crate::state::AppCoreService;
use super::native_login::{NativeLogin, NativeVerification};

#[tauri::command]
pub fn get_security_status(core: State<'_, Arc<AppCoreService>>) -> AppResult<SecurityStatus> {
    Ok(core.get_security_status())
}

#[tauri::command]
pub fn init_master_security(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: InitMasterSecurityInput,
) -> AppResult<InitMasterSecurityResult> {
    mark_user_active_unlock();
    let result = core.init_master_security(input)?;
    mark_user_active_unlock();
    sync_window_privacy(&app, &core);
    let _ = app.emit(
        EVENT_SECURITY_LOCK_CHANGED,
        SecurityLockChangedEvent {
            lock_state: LockState::Unlocked,
            reason: "initialized".to_string(),
            lockout_until: None,
        },
    );
    Ok(result)
}

#[tauri::command]
pub fn lock_client(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    deep: bool,
) -> AppResult<SecurityStatus> {
    let (ev, status) = core.lock_client(deep, "manual");
    apply_lock_side_effects(&app, &core, &ev);
    Ok(status)
}

#[tauri::command]
pub fn unlock_with_pin(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    pin: String,
    login: State<'_, NativeLogin>,
    verification: NativeVerification,
) -> AppResult<SecurityStatus> {
    login.verify(&core, verification, false)?;
    mark_user_active_unlock();
    let status = core.unlock_with_pin(&pin)?;
    mark_user_active_unlock();
    sync_window_privacy(&app, &core);
    let _ = app.emit(
        EVENT_SECURITY_LOCK_CHANGED,
        SecurityLockChangedEvent {
            lock_state: LockState::Unlocked,
            reason: "pin_unlock".to_string(),
            lockout_until: None,
        },
    );
    Ok(status)
}

#[tauri::command]
pub fn unlock_with_password(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    master_password: String,
    login: State<'_, NativeLogin>,
    verification: NativeVerification,
) -> AppResult<SecurityStatus> {
    login.verify(&core, verification, false)?;
    mark_user_active_unlock();
    let status = core.unlock_with_password(&master_password)?;
    mark_user_active_unlock();
    sync_window_privacy(&app, &core);
    let _ = app.emit(
        EVENT_SECURITY_LOCK_CHANGED,
        SecurityLockChangedEvent {
            lock_state: LockState::Unlocked,
            reason: "password_unlock".to_string(),
            lockout_until: None,
        },
    );
    Ok(status)
}

#[tauri::command]
pub fn unlock_with_biometric(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    reason: Option<String>,
    login: State<'_, NativeLogin>,
    verification: NativeVerification,
) -> AppResult<SecurityStatus> {
    login.verify(&core, verification, false)?;
    mark_user_active_unlock();
    let prompt = reason
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("解锁 CloudNotes 加密笔记库");
    let status = core.unlock_with_biometric(prompt)?;
    mark_user_active_unlock();
    sync_window_privacy(&app, &core);
    let _ = app.emit(
        EVENT_SECURITY_LOCK_CHANGED,
        SecurityLockChangedEvent {
            lock_state: LockState::Unlocked,
            reason: "biometric_unlock".to_string(),
            lockout_until: None,
        },
    );
    Ok(status)
}

#[tauri::command]
pub fn unlock_with_recovery_kit(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: UnlockRecoveryInput,
    login: State<'_, NativeLogin>,
    verification: NativeVerification,
) -> AppResult<SecurityStatus> {
    login.verify(&core, verification, true)?;
    mark_user_active_unlock();
    let status = core.unlock_with_recovery_kit(input)?;
    mark_user_active_unlock();
    sync_window_privacy(&app, &core);
    let _ = app.emit(
        EVENT_SECURITY_LOCK_CHANGED,
        SecurityLockChangedEvent {
            lock_state: LockState::Unlocked,
            reason: "recovery_kit_unlock".to_string(),
            lockout_until: None,
        },
    );
    Ok(status)
}

#[tauri::command]
pub fn update_security_policy(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: UpdateSecurityPolicyInput,
) -> AppResult<SecurityStatus> {
    let status = core.update_security_policy(input)?;
    sync_window_privacy(&app, &core);
    Ok(status)
}

#[tauri::command]
pub fn get_background_config(core: State<'_, Arc<AppCoreService>>) -> AppResult<BackgroundRunConfig> {
    Ok(core.get_background_config())
}

#[tauri::command]
pub fn update_background_config(
    core: State<'_, Arc<AppCoreService>>,
    input: BackgroundRunConfig,
) -> AppResult<BackgroundRunConfig> {
    core.update_background_config(input, true)
}

#[tauri::command]
pub fn rotate_master_password(
    core: State<'_, Arc<AppCoreService>>,
    input: RotateMasterPasswordInput,
) -> AppResult<RotateMasterPasswordResult> {
    core.rotate_master_password(input)
}
