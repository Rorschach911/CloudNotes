//! 服务器模式的本机生物认证凭据托管（仅存于 Rust + 系统钥匙串，永不向 WebView 暴露 secret）。
//!
//! 职责：
//! 1. 新设备首次登录后绑定本机生物认证设备（先通过硬件生物认证，再向服务端注册并托管 32 字节密钥）；
//! 2. 再次登录时执行挑战-响应签名，一步完成服务器登录（无需密码/动态码/密钥）；
//! 3. 已登录会话锁定时，执行生物认证挑战-响应直接解除服务端 PIN 锁；
//! 4. 忘记本机绑定或远程吊销失效时，自动清理钥匙串凭据。

use super::{origin, valid_id, RemoteState, Reply, Result, EXPIRED, MISMATCH};
use crate::biometric::{self, BiometricOutcome};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use cn_security::{CredentialStore, OsKeyringStore};
use cn_service::AppCoreService;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::State;
use zeroize::{Zeroize, Zeroizing};

const NO_RECORD: &str = "本机尚未开启此服务器的生物认证，请先使用其他方式登录。";
const CANCELED: &str = "BIOMETRIC_CANCELED";
const INVALIDATED: &str = "检测到系统指纹或面容记录已变更，本机生物认证已自动清除，请用密码登录后重新开启。";

/// 返回给前端的脱敏生物认证绑定元信息（绝不包含 secret）。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RemoteBiometricInfo {
    pub address: String,
    pub device_id: String,
    pub user_id: String,
    pub username: String,
    pub device_name: String,
    pub platform: String,
}

/// 存储在系统钥匙串中的完整生物认证记录。
#[derive(Serialize, Deserialize)]
struct StoredBiometric {
    address: String,
    device_id: String,
    user_id: String,
    username: String,
    device_name: String,
    platform: String,
    secret_hex: String,
    domain_state: Option<String>,
}

impl Drop for StoredBiometric {
    fn drop(&mut self) {
        self.secret_hex.zeroize();
    }
}

impl StoredBiometric {
    fn public_info(&self) -> RemoteBiometricInfo {
        RemoteBiometricInfo {
            address: self.address.clone(),
            device_id: self.device_id.clone(),
            user_id: self.user_id.clone(),
            username: self.username.clone(),
            device_name: self.device_name.clone(),
            platform: self.platform.clone(),
        }
    }
}

fn slot(address: &str) -> Result<String> {
    let (normalized, _) = origin(address)?;
    let id = cn_crypto::hmac_sha256(b"cn-remote-biometric-v1", normalized.as_bytes());
    Ok(format!("bio-remote-{}", URL_SAFE_NO_PAD.encode(id)))
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn from_hex_32(hex: &str) -> Option<Zeroizing<[u8; 32]>> {
    if hex.len() != 64 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = Zeroizing::new([0u8; 32]);
    for i in 0..32 {
        let hi = (bytes[i * 2] as char).to_digit(16)? as u8;
        let lo = (bytes[i * 2 + 1] as char).to_digit(16)? as u8;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn sign_challenge(
    secret: &[u8; 32],
    purpose: &str,
    user_id: &str,
    device_id: &str,
    challenge: &str,
) -> String {
    let payload = format!("cloudnotes-bio-v1:{purpose}:{user_id}:{device_id}:{challenge}");
    to_hex(&cn_crypto::hmac_sha256(secret, payload.as_bytes()))
}

fn load_stored(store: &dyn CredentialStore, address: &str) -> Result<Option<StoredBiometric>> {
    let key = slot(address)?;
    let Some(bytes) = store
        .get_secret(&key)
        .map_err(|_| "无法访问系统钥匙串中的生物认证凭据。".to_string())?
    else {
        return Ok(None);
    };
    let parsed = serde_json::from_slice::<StoredBiometric>(&bytes).ok();
    if parsed.is_none() {
        let _ = store.delete_secret(&key);
    }
    Ok(parsed)
}

fn save_stored(store: &dyn CredentialStore, record: &StoredBiometric) -> Result<()> {
    let key = slot(&record.address)?;
    let bytes = Zeroizing::new(serde_json::to_vec(record).map_err(|_| MISMATCH.to_string())?);
    store
        .set_secret(&key, &bytes)
        .map_err(|_| "无法将生物认证凭据保存到系统钥匙串。".to_string())
}

fn delete_stored(store: &dyn CredentialStore, address: &str) {
    if let Ok(key) = slot(address) {
        let _ = store.delete_secret(&key);
    }
}

async fn run_biometric(reason: String) -> Result<BiometricOutcome> {
    tauri::async_runtime::spawn_blocking(move || biometric::authenticate(&reason))
        .await
        .map_err(|_| "生物认证线程异常中断。".to_string())
}

/// 查询指定服务器在本机是否已绑定生物认证（仅返回脱敏元信息）。
#[tauri::command]
pub async fn biometric_remote_status(
    core: State<'_, Arc<AppCoreService>>,
    address: String,
) -> Result<Option<RemoteBiometricInfo>> {
    let store = OsKeyringStore::for_data_dir(core.data_dir());
    Ok(load_stored(&store, &address)?.map(|r| r.public_info()))
}

/// 在已登录且保险库已解锁的设备上绑定生物认证登录和解锁。
#[tauri::command]
pub async fn biometric_remote_enroll(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    address: String,
    session: String,
    user_id: String,
    username: String,
    device_name: Option<String>,
) -> Result<RemoteBiometricInfo> {
    let (normalized, _) = origin(&address)?;
    if !valid_id(&user_id) || !valid_id(&session) {
        return Err(EXPIRED.into());
    }
    let endpoint = state.current()?;
    if endpoint.origin != normalized
        || !endpoint
            .session
            .lock()
            .as_ref()
            .is_some_and(|s| s.id == session)
    {
        return Err(EXPIRED.into());
    }

    let cap = biometric::capability();
    if !cap.available {
        return Err("当前设备不支持或未开启指纹 / 面容认证。".into());
    }

    // 绑定前先通过一次本机硬件生物认证，确保机主本人授权
    let reason = format!("验证{}以为账号 {username} 开启生物认证登录与解锁", cap.label);
    let domain_state = match run_biometric(reason).await? {
        BiometricOutcome::Verified { domain_state } => domain_state,
        BiometricOutcome::Canceled => return Err(CANCELED.into()),
        BiometricOutcome::Invalidated => return Err(INVALIDATED.into()),
        BiometricOutcome::Unavailable(msg) | BiometricOutcome::Failed(msg) => return Err(msg),
    };

    let name = device_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(biometric::default_device_name);

    let store = OsKeyringStore::for_data_dir(core.data_dir());
    // 如果本机之前对同一服务器已绑定旧设备记录，先尝试吊销旧设备避免堆积
    if let Ok(Some(old)) = load_stored(&store, &normalized) {
        if old.user_id == user_id {
            let _ = endpoint
                .request(
                    "account/biometric/revoke",
                    Some(json!({ "device_id": old.device_id }).to_string()),
                    Some(&session),
                )
                .await;
        }
    }

    let reply = endpoint
        .request(
            "account/biometric/register",
            Some(json!({ "name": name, "platform": cap.platform }).to_string()),
            Some(&session),
        )
        .await?;
    state.unchanged(&endpoint)?;
    if reply.status != 200 {
        let msg = serde_json::from_str::<Value>(&reply.body)
            .ok()
            .and_then(|v| v["detail"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "服务器暂不支持或拒绝了生物认证绑定，请确认服务端已更新。".into());
        return Err(msg);
    }

    let data: Value = serde_json::from_str(&reply.body).map_err(|_| MISMATCH)?;
    let device_id = data["id"].as_str().ok_or(MISMATCH)?.to_owned();
    let secret_hex = data["secret"].as_str().ok_or(MISMATCH)?.to_owned();
    if from_hex_32(&secret_hex).is_none() {
        return Err(MISMATCH.into());
    }

    let record = StoredBiometric {
        address: normalized.clone(),
        device_id,
        user_id,
        username,
        device_name: data["name"].as_str().unwrap_or(&name).to_owned(),
        platform: cap.platform,
        secret_hex,
        domain_state: domain_state.clone(),
    };
    save_stored(&store, &record)?;

    // 若当前离线加密缓存已打开，同步启用离线缓存的生物认证解封
    let _ = super::offline::sync_offline_biometric_for_current(
        &endpoint,
        &core,
        true,
        domain_state.as_deref(),
    );

    Ok(record.public_info())
}

/// 通过本机生物认证一步完成服务器登录（无需密码/动态码/密钥）。
#[tauri::command]
pub async fn biometric_remote_login(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    address: String,
) -> Result<Reply> {
    let (normalized, _) = origin(&address)?;
    let endpoint = state.current()?;
    if endpoint.origin != normalized {
        return Err(EXPIRED.into());
    }
    let store = OsKeyringStore::for_data_dir(core.data_dir());
    let record = load_stored(&store, &normalized)?.ok_or(NO_RECORD)?;
    let secret = from_hex_32(&record.secret_hex).ok_or_else(|| {
        delete_stored(&store, &normalized);
        NO_RECORD.to_string()
    })?;

    // 先向服务器申请一次性 challenge，若设备已被远程吊销或账号已改密，无需白按指纹
    let start = endpoint
        .request(
            "login/biometric/start",
            Some(json!({ "device_id": record.device_id }).to_string()),
            None,
        )
        .await?;
    state.unchanged(&endpoint)?;
    if start.status != 200 {
        if start.status == 400 || start.status == 401 || start.status == 404 {
            delete_stored(&store, &normalized);
        }
        return Ok(start);
    }

    let start_json: Value = serde_json::from_str(&start.body).map_err(|_| MISMATCH)?;
    let challenge = start_json["challenge"].as_str().ok_or(MISMATCH)?.to_owned();
    let user_id = start_json["user_id"].as_str().ok_or(MISMATCH)?.to_owned();
    if user_id != record.user_id {
        delete_stored(&store, &normalized);
        return Err("生物认证账号信息不匹配，请使用其他方式登录。".into());
    }

    let cap = biometric::capability();
    let label = if cap.label.is_empty() {
        "生物认证".to_string()
    } else {
        cap.label
    };
    let reason = format!("使用{label}登录 {}", record.username);
    match run_biometric(reason).await? {
        BiometricOutcome::Verified { domain_state } => {
            if !biometric::domain_state_matches(
                record.domain_state.as_deref(),
                domain_state.as_deref(),
            ) {
                delete_stored(&store, &normalized);
                return Err(INVALIDATED.into());
            }
        }
        BiometricOutcome::Canceled => return Err(CANCELED.into()),
        BiometricOutcome::Invalidated => {
            delete_stored(&store, &normalized);
            return Err(INVALIDATED.into());
        }
        BiometricOutcome::Unavailable(msg) | BiometricOutcome::Failed(msg) => return Err(msg),
    }

    let signature = sign_challenge(&secret, "login", &user_id, &record.device_id, &challenge);
    let reply = endpoint
        .request(
            "login/biometric",
            Some(
                json!({
                    "device_id": record.device_id,
                    "challenge": challenge,
                    "signature": signature,
                })
                .to_string(),
            ),
            None,
        )
        .await?;
    state.unchanged(&endpoint)?;
    Ok(reply)
}

/// 在已登录但被 PIN 锁定的服务器会话中，使用生物认证直接解除 PIN 锁。
#[tauri::command]
pub async fn biometric_remote_unlock(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    address: String,
    session: String,
) -> Result<Reply> {
    let (normalized, _) = origin(&address)?;
    if !valid_id(&session) {
        return Err(EXPIRED.into());
    }
    let endpoint = state.current()?;
    if endpoint.origin != normalized {
        return Err(EXPIRED.into());
    }
    let store = OsKeyringStore::for_data_dir(core.data_dir());
    let record = load_stored(&store, &normalized)?.ok_or(NO_RECORD)?;
    let secret = from_hex_32(&record.secret_hex).ok_or_else(|| {
        delete_stored(&store, &normalized);
        NO_RECORD.to_string()
    })?;

    let start = endpoint
        .request(
            "account/biometric/unlock/start",
            Some(json!({ "device_id": record.device_id }).to_string()),
            Some(&session),
        )
        .await?;
    state.unchanged(&endpoint)?;
    if start.status != 200 {
        return Ok(start);
    }

    let start_json: Value = serde_json::from_str(&start.body).map_err(|_| MISMATCH)?;
    let challenge = start_json["challenge"].as_str().ok_or(MISMATCH)?.to_owned();
    let user_id = start_json["user_id"].as_str().ok_or(MISMATCH)?.to_owned();

    let cap = biometric::capability();
    let label = if cap.label.is_empty() {
        "生物认证".to_string()
    } else {
        cap.label
    };
    let reason = format!("使用{label}解锁 CloudNotes");
    match run_biometric(reason).await? {
        BiometricOutcome::Verified { domain_state } => {
            if !biometric::domain_state_matches(
                record.domain_state.as_deref(),
                domain_state.as_deref(),
            ) {
                delete_stored(&store, &normalized);
                return Err(INVALIDATED.into());
            }
        }
        BiometricOutcome::Canceled => return Err(CANCELED.into()),
        BiometricOutcome::Invalidated => {
            delete_stored(&store, &normalized);
            return Err(INVALIDATED.into());
        }
        BiometricOutcome::Unavailable(msg) | BiometricOutcome::Failed(msg) => return Err(msg),
    }

    let signature = sign_challenge(&secret, "unlock", &user_id, &record.device_id, &challenge);
    let reply = endpoint
        .request(
            "account/biometric/unlock",
            Some(
                json!({
                    "device_id": record.device_id,
                    "challenge": challenge,
                    "signature": signature,
                })
                .to_string(),
            ),
            Some(&session),
        )
        .await?;
    state.unchanged(&endpoint)?;
    Ok(reply)
}

/// 清除本机对指定服务器的生物认证绑定（可选同步在服务端吊销该设备）。
#[tauri::command]
pub async fn biometric_remote_forget(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    address: String,
    session: Option<String>,
    revoke_on_server: bool,
) -> Result<()> {
    let (normalized, _) = origin(&address)?;
    let store = OsKeyringStore::for_data_dir(core.data_dir());
    let existing = load_stored(&store, &normalized)?;
    delete_stored(&store, &normalized);

    if let Ok(endpoint) = state.current() {
        if endpoint.origin == normalized {
            let _ = super::offline::sync_offline_biometric_for_current(&endpoint, &core, false, None);
            if revoke_on_server {
                if let (Some(record), Some(sid)) = (existing, session.as_deref()) {
                    let _ = endpoint
                        .request(
                            "account/biometric/revoke",
                            Some(json!({ "device_id": record.device_id }).to_string()),
                            Some(sid),
                        )
                        .await;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cn_security::MemoryKeyringStore;

    #[test]
    fn remote_biometric_secret_round_trip_and_signature_format() {
        let store = MemoryKeyringStore::new();
        let secret_hex = "ab".repeat(32);
        let record = StoredBiometric {
            address: "https://notes.example.com".into(),
            device_id: "0123456789abcdef0123456789abcdef".into(),
            user_id: "owner".into(),
            username: "admin".into(),
            device_name: "Mac (macOS)".into(),
            platform: "macos".into(),
            secret_hex: secret_hex.clone(),
            domain_state: Some("state-1".into()),
        };
        save_stored(&store, &record).unwrap();
        let loaded = load_stored(&store, "https://notes.example.com")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.device_id, record.device_id);
        assert_eq!(loaded.username, "admin");
        let secret = from_hex_32(&loaded.secret_hex).unwrap();
        let sig = sign_challenge(&secret, "login", "owner", &loaded.device_id, "ch1");
        assert_eq!(sig.len(), 64);
        assert!(sig.bytes().all(|b| b.is_ascii_hexdigit()));
        delete_stored(&store, "https://notes.example.com");
        assert!(load_stored(&store, "https://notes.example.com")
            .unwrap()
            .is_none());
    }
}
