//! Native IPC boundary. The browser uses a separate HTTP account login.
use crate::state::AppCoreService;
use cn_core::{AppError, AppResult, CaptchaChallenge, CaptchaStore, KeyMode};
use parking_lot::Mutex;
use serde::Deserialize;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::State;

#[derive(Default)]
pub struct NativeLogin {
    challenges: Mutex<CaptchaStore>,
    attempts: Mutex<(u8, Option<Instant>)>,
}

#[derive(Deserialize, specta::Type)]
pub struct NativeVerification {
    id: String,
    answer: String,
    code: String,
}

impl NativeLogin {
    fn check_factor(&self, check: impl FnOnce() -> AppResult<()>) -> AppResult<()> {
        let mut attempts = self.attempts.lock();
        if let Some(until) = attempts.1 {
            if let Some(left) = until.checked_duration_since(Instant::now()) {
                return Err(AppError::LockoutCooldown {
                    retry_after_sec: left.as_secs() + 1,
                });
            }
            *attempts = (0, None);
        }
        let result = check();
        if result.is_ok() {
            *attempts = (0, None);
        } else {
            attempts.0 += 1;
            if attempts.0 >= 5 {
                attempts.1 = Some(Instant::now() + Duration::from_secs(30));
            }
        }
        result
    }

    pub fn verify(
        &self,
        core: &AppCoreService,
        response: NativeVerification,
        recovery: bool,
    ) -> AppResult<()> {
        if !self
            .challenges
            .lock()
            .verify(&response.id, &response.answer)
        {
            return Err(AppError::InvalidInput(
                "图片验证码错误或已过期，请重新计算。".into(),
            ));
        }
        if recovery {
            // SecurityManager validates recovery words against a real shared vault before resetting TOTP.
            return Ok(());
        }
        self.check_factor(|| core.security().verify_authenticator(&response.code))
    }
}

#[tauri::command]
pub fn login_challenge(login: State<'_, NativeLogin>) -> AppResult<CaptchaChallenge> {
    login.challenges.lock().issue()
}

#[tauri::command]
pub fn authenticator_status(core: State<'_, Arc<AppCoreService>>) -> bool {
    core.security().authenticator_enabled()
}

#[tauri::command]
pub fn begin_authenticator(core: State<'_, Arc<AppCoreService>>) -> AppResult<(String, String)> {
    if !core
        .load_all_vault_metas()
        .iter()
        .any(|m| m.key_mode == KeyMode::SharedMaster)
    {
        return Err(AppError::InvalidInput(
            "请先创建使用主密码的共享保险库，以便使用恢复词找回访问权限。".into(),
        ));
    }
    core.security().begin_authenticator()
}

#[tauri::command]
pub fn bind_authenticator(
    core: State<'_, Arc<AppCoreService>>,
    login: State<'_, NativeLogin>,
    master_password: String,
    code: String,
) -> AppResult<()> {
    login.check_factor(|| core.security().bind_authenticator(&master_password, &code))
}

#[tauri::command]
pub fn disable_authenticator(
    core: State<'_, Arc<AppCoreService>>,
    login: State<'_, NativeLogin>,
    master_password: String,
    code: String,
) -> AppResult<()> {
    login.check_factor(|| {
        core.security()
            .disable_authenticator(&master_password, &code)
    })
}
