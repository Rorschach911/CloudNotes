use std::sync::Arc;

use cn_core::{
    AppError, AppResult, BackgroundRunConfig, InitMasterSecurityResult, InitPinInput,
    MigratePinInput, RecoverPinInput, SecurityLockChangedEvent, SecurityStatus,
    UpdateSecurityPolicyInput, EVENT_SECURITY_LOCK_CHANGED,
};
use tauri::{AppHandle, Emitter, Manager, State};
use zeroize::Zeroizing;

use super::native_login::{NativeLogin, NativeVerification};
use crate::biometric::{self, BiometricCapability, BiometricOutcome};
use crate::desktop_native::{
    apply_lock_side_effects, mark_user_active_unlock, sync_window_privacy,
};
use crate::state::AppCoreService;

/// 返回当前设备的原生生物认证能力（macOS 触控 ID / iOS 面容与触控 ID / Android 指纹等）。
#[tauri::command]
pub fn biometric_capability() -> BiometricCapability {
    biometric::capability()
}

/// 判断主窗口当前是否处于前台可见且聚焦状态，避免应用在后台、最小化或隐藏到菜单栏托盘时自动拉起系统生物认证框。
#[tauri::command]
pub fn biometric_window_active(app: AppHandle) -> bool {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = app;
        true
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let Some(window) = app.get_webview_window("main") else {
            return false;
        };
        let visible = window.is_visible().unwrap_or(false);
        let minimized = window.is_minimized().unwrap_or(false);
        let focused = window.is_focused().unwrap_or(false);
        visible && !minimized && focused
    }
}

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
pub async fn unlock_with_biometric(
    app: AppHandle,
    core: State<'_, Arc<AppCoreService>>,
    reason: Option<String>,
) -> AppResult<SecurityStatus> {
    let core_arc = Arc::clone(&*core);
    let cap = biometric::capability();
    let label = if cap.label.is_empty() {
        "生物认证".to_string()
    } else {
        cap.label
    };
    let prompt = reason.unwrap_or_else(|| format!("使用{label}解锁 CloudNotes 加密笔记库"));
    // 在后台阻塞线程拉起系统生物认证，避免阻塞 macOS/iOS 主线程事件循环
    let status = tauri::async_runtime::spawn_blocking(move || {
        mark_user_active_unlock();
        core_arc.unlock_with_biometric(&prompt)
    })
    .await
    .map_err(|_| AppError::IoError("生物认证线程异常中断。".into()))??;
    notify_unlock(&app, &core, &status, "biometric_unlock");
    Ok(status)
}

#[tauri::command]
pub async fn set_local_biometric(
    core: State<'_, Arc<AppCoreService>>,
    enabled: bool,
) -> AppResult<SecurityStatus> {
    if enabled {
        let cap = biometric::capability();
        if !cap.available {
            return Err(AppError::InvalidInput(
                "当前设备不支持或未开启生物认证。".into(),
            ));
        }
        let reason = format!("验证{}以在本机开启生物认证解锁 PIN 码", cap.label);
        let outcome = tauri::async_runtime::spawn_blocking(move || biometric::authenticate(&reason))
            .await
            .map_err(|_| AppError::IoError("生物认证线程异常中断。".into()))?;
        let domain_state = match outcome {
            BiometricOutcome::Verified { domain_state } => domain_state,
            BiometricOutcome::Canceled => {
                return Err(AppError::InvalidInput("BIOMETRIC_CANCELED".into()))
            }
            BiometricOutcome::Invalidated => {
                return Err(AppError::InvalidInput("系统生物特征记录已变更，请重试。".into()))
            }
            BiometricOutcome::Unavailable(msg) | BiometricOutcome::Failed(msg) => {
                return Err(AppError::InvalidInput(msg))
            }
        };
        biometric::save_local_domain_state(core.data_dir(), domain_state.as_deref())?;
        core.set_biometric_enabled(true)
    } else {
        biometric::clear_local_domain_state(core.data_dir());
        core.set_biometric_enabled(false)
    }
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
