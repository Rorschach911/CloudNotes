//! Offline enrollment and one-time code checks shared by the local and web login flows.
use crate::{AppError, AppResult};
use rand::{rngs::OsRng, RngCore};
use std::time::{SystemTime, UNIX_EPOCH};
use totp_rs::{Algorithm, Secret, TOTP};

const STEP: u64 = 30;

fn authenticator(secret: &str, label: &str) -> AppResult<TOTP> {
    let bytes = Secret::Encoded(secret.to_owned())
        .to_bytes()
        .map_err(|_| AppError::CryptoIntegrityFailed("Authenticator 密钥格式异常".into()))?;
    // Check the window explicitly so callers can atomically persist the matched step.
    TOTP::new(
        Algorithm::SHA1,
        6,
        0,
        STEP,
        bytes,
        Some("CloudNotes".into()),
        label.replace(':', "_"),
    )
    .map_err(|_| AppError::InvalidInput("无法创建 Authenticator 配置。".into()))
}

pub fn new_totp(username: &str) -> AppResult<(String, String)> {
    let mut bytes = vec![0; 20];
    OsRng.fill_bytes(&mut bytes);
    let secret = Secret::Raw(bytes).to_encoded().to_string();
    let uri = authenticator(&secret, username)?.get_url();
    Ok((secret, uri))
}

/// Persist the returned step on success. Callers must serialize checks per credential.
pub fn verify_totp(secret: &str, code: &str, last: Option<u64>) -> AppResult<u64> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AppError::InvalidInput("请检查设备时间。".into()))?
        .as_secs();
    let now = timestamp / STEP;
    if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
        let totp = authenticator(secret, "CloudNotes")?;
        for counter in [now, now.saturating_sub(1), now + 1] {
            if totp.check(code, counter * STEP) {
                if last.is_none_or(|used| used < counter) {
                    return Ok(counter);
                }
                break;
            }
        }
    }
    Err(AppError::InvalidInput(
        "动态验证码错误、已过期或已使用，请输入新验证码。".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enroll_and_reject_reused_totp() {
        let (secret, uri) = new_totp("example account").unwrap();
        assert!(uri.starts_with("otpauth://totp/CloudNotes:"));
        let app = TOTP::from_url(uri).unwrap();
        let code = app.generate_current().unwrap();
        let counter = verify_totp(&secret, &code, None).unwrap();
        assert!(verify_totp(&secret, &code, Some(counter)).is_err());
        assert!(verify_totp(&secret, "1234", None).is_err());
    }
}
