use std::sync::Arc;

use cn_core::{
    AppError, AppResult, BackgroundRunConfig, InitMasterSecurityResult, InitPinInput,
    MigratePinInput, RecoverPinInput, SecurityLockChangedEvent, SecurityStatus,
    UpdateSecurityPolicyInput, EVENT_SECURITY_LOCK_CHANGED,
};
use tauri::{AppHandle, Emitter, State};
use zeroize::Zeroizing;

use super::native_login::{NativeLogin, NativeVerification};
use crate::desktop_native::{
    apply_lock_side_effects, mark_user_active_unlock, sync_window_privacy,
};
use crate::state::AppCoreService;

#[tauri::command]
pub fn get_security_status(core: State<'_, Arc<AppCoreService>>) -> AppResult<SecurityStatus> {
    Ok(core.get_security_status())
}

fn notify_unlock(app: &AppHandle, core: &AppCoreService, status: &SecurityStatus, reason: &str) {
    mark_user_active_unlock();
    sync_window_privacy(app, core);
    let _ = app.emit(
        EVENT_SECURITY_LOCK_CHANGED,
        SecurityLockChangedEvent {
            lock_state: status.lock_state,
            reason: reason.to_owned(),
            lockout_until: status.lockout_until,
        },
    );
}

#[tauri::command]
pub fn init_pin_security(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: InitPinInput,
) -> AppResult<InitMasterSecurityResult> {
    mark_user_active_unlock();
    let result = core.init_pin_security(input)?;
    notify_unlock(&app, &core, &result.status, "initialized");
    Ok(result)
}

// The legacy CAPTCHA and Authenticator checks belong to migration only.
#[tauri::command]
pub fn migrate_pin_security(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: MigratePinInput,
    login: State<'_, NativeLogin>,
    verification: NativeVerification,
) -> AppResult<SecurityStatus> {
    let before = core.get_security_status();
    if !before.initialized || before.pin_only {
        return Err(AppError::InvalidInput("当前保险库无需迁移。".into()));
    }
    login.verify(&core, verification, false)?;
    mark_user_active_unlock();
    let status = core.migrate_pin_security(input)?;
    notify_unlock(&app, &core, &status, "pin_migrated");
    Ok(status)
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

fn require_pin_security(core: &AppCoreService) -> AppResult<()> {
    if !core.get_security_status().pin_only {
        return Err(AppError::InvalidInput("请先为保险库设置 PIN。".into()));
    }
    Ok(())
}

fn on_pin_error(app: &AppHandle, core: &AppCoreService, error: &AppError) {
    if matches!(error, AppError::PinDisabledRequireMaster) {
        let status = core.get_security_status();
        apply_lock_side_effects(
            app,
            core,
            &SecurityLockChangedEvent {
                lock_state: status.lock_state,
                reason: "pin_disabled".to_owned(),
                lockout_until: status.lockout_until,
            },
        );
    }
}

#[tauri::command]
pub fn unlock_with_pin(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    pin: String,
) -> AppResult<SecurityStatus> {
    let pin = Zeroizing::new(pin);
    require_pin_security(&core)?;
    mark_user_active_unlock();
    let status = core
        .unlock_with_pin(&pin)
        .inspect_err(|e| on_pin_error(&app, &core, e))?;
    notify_unlock(&app, &core, &status, "pin_unlock");
    Ok(status)
}

#[tauri::command]
pub fn recover_pin(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    input: RecoverPinInput,
) -> AppResult<SecurityStatus> {
    if input.mnemonic_words.len() != cn_crypto::RECOVERY_WORD_COUNT {
        return Err(AppError::InvalidInput(
            "恢复 PIN 需要完整的 24 个恢复词。".into(),
        ));
    }
    mark_user_active_unlock();
    let status = core.recover_pin(input)?;
    notify_unlock(&app, &core, &status, "pin_recovered");
    Ok(status)
}

#[tauri::command]
pub fn change_pin(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    current_pin: String,
    new_pin: String,
) -> AppResult<SecurityStatus> {
    let current_pin = Zeroizing::new(current_pin);
    let new_pin = Zeroizing::new(new_pin);
    require_pin_security(&core)?;
    core.change_pin(&current_pin, &new_pin)
        .inspect_err(|e| on_pin_error(&app, &core, e))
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
pub fn get_background_config(
    core: State<'_, Arc<AppCoreService>>,
) -> AppResult<BackgroundRunConfig> {
    Ok(core.get_background_config())
}

#[tauri::command]
pub fn update_background_config(
    core: State<'_, Arc<AppCoreService>>,
    input: BackgroundRunConfig,
) -> AppResult<BackgroundRunConfig> {
    core.update_background_config(input, true)
}
