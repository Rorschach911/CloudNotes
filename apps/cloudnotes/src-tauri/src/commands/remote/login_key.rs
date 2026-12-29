//! Only the selected endpoint can use its saved credential. Never return it to the WebView.
use super::{origin, valid_id, RemoteState, Result, EXPIRED};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use cn_security::{CredentialStore, OsKeyringStore};
use cn_service::AppCoreService;
use serde_json::Value;
use std::sync::Arc;
use tauri::State;
use zeroize::Zeroizing;

const UNAVAILABLE: &str = "无法访问本机登录密钥，请重新导入或检查系统钥匙串。";

fn slot(address: &str, user: &str) -> Result<String> {
    if !valid_id(user) || origin(address)?.0 != address {
        return Err(EXPIRED.into());
    }
    // Keep the platform account name short even for long server addresses.
    let id = cn_crypto::hmac_sha256(b"cn-login-key-v1", format!("{address}\0{user}").as_bytes());
    Ok(format!("login-{}", URL_SAFE_NO_PAD.encode(id)))
}

fn valid_key(key: &str) -> bool {
    key.strip_prefix("cnk1_").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

#[tauri::command]
pub async fn remote_update_login_key(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    address: String,
    user: String,
    session: Option<String>,
    key: Option<String>,
) -> Result<()> {
    let store = OsKeyringStore::for_data_dir(core.data_dir());
    let account = slot(&address, &user)?;
    if let Some(key) = key {
        let key = Zeroizing::new(key);
        let endpoint = state.current()?;
        if endpoint.origin != address
            || !valid_key(&key)
            || !endpoint
                .session
                .lock()
                .as_ref()
                .is_some_and(|s| Some(&s.id) == session.as_ref())
        {
            return Err(EXPIRED.into());
        }
        store.set_secret(&account, key.as_bytes())
    } else {
        // A server may also be removed from the chooser while disconnected.
        store.delete_secret(&account)
    }
    .map_err(|_| UNAVAILABLE.into())
}

pub(super) fn login_body(
    store: &dyn CredentialStore,
    address: &str,
    user: &str,
    path: &str,
    body: Option<&str>,
) -> Result<String> {
    let input: Value = serde_json::from_str(body.ok_or(EXPIRED)?).map_err(|_| EXPIRED)?;
    let challenge = match path {
        "login" if input["username"] == "" => None,
        "login/verify" => Some(
            input["challenge"]
                .as_str()
                .filter(|c| !c.is_empty())
                .ok_or(EXPIRED)?,
        ),
        _ => return Err(EXPIRED.into()),
    };
    let bytes = store
        .get_secret(&slot(address, user)?)
        .map_err(|_| UNAVAILABLE)?
        .ok_or(UNAVAILABLE)?;
    let key = std::str::from_utf8(&bytes)
        .ok()
        .filter(|k| valid_key(k))
        .ok_or(UNAVAILABLE)?;
    // Construct the exact single-factor request, dropping any other fields.
    let step = challenge.map_or(("username", ""), |value| ("challenge", value));
    serde_json::to_string(&std::collections::BTreeMap::from([step, ("key", key)]))
        .map_err(|_| EXPIRED.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cn_security::MemoryKeyringStore;

    #[test]
    fn key_is_scoped_and_only_attached_to_one_login_step() {
        let store = MemoryKeyringStore::new();
        let address = "https://notes.example.com";
        let account = slot(address, "alice").unwrap();
        let key = format!("cnk1_{}", "a".repeat(64));
        store.set_secret(&account, key.as_bytes()).unwrap();
        let request =
            |address, user, path, body| login_body(&store, address, user, path, Some(body));
        let first = r#"{"username":"","password":"ignored"}"#;
        let payload = request(address, "alice", "login", first).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&payload).unwrap(),
            serde_json::json!({"username":"","key": key})
        );
        let payload = request(address, "alice", "login/verify", r#"{"challenge":"abc"}"#).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&payload).unwrap(),
            serde_json::json!({"challenge":"abc","key": key})
        );
        assert!(request(address, "alice", "account/key/create", first).is_err());
        assert!(request(address, "alice", "login/verify", first).is_err());
        assert!(request(address, "bob", "login", first).is_err());
        assert!(request("https://other.example.com", "alice", "login", first).is_err());
        store.delete_secret(&account).unwrap();
        assert!(request(address, "alice", "login", first).is_err());
    }
}
