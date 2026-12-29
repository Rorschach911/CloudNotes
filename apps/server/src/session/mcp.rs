//! Account-scoped MCP grants are independent of interactive sessions. Only the
//! presented bearer and the installation together can open the delegated DB.
//! Never retain a master password, a vault DEK, attachment keys or an unlocked core.
use super::*;
use crate::accounts::Permission;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use cn_crypto::{decrypt_aead_packed, encrypt_aead_packed, hkdf_sha256_32, write_bytes_atomic};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};

mod tools;

const MAX_MINUTES: u32 = 365 * 24 * 60;
const DOMAIN: &[u8] = b"cloudnotes-personal-mcp-v1";
const FILE: &str = "mcp-grants.enc";

#[derive(Clone, Serialize, Deserialize)]
struct Grant {
    digest: [u8; 32],
    workspace: String,
    wrapped_db_key: Vec<u8>,
    permissions: Vec<Permission>,
    issued_at: i64,
    expires_at: i64,
    #[serde(skip)]
    window: Option<Instant>,
    #[serde(skip)]
    calls: u32,
}

impl Grant {
    fn binding(&self, user: &str) -> AppResult<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            user,
            &self.workspace,
            &self.permissions,
            self.issued_at,
            self.expires_at,
        ))?)
    }

    fn open_db(
        &self,
        user: &str,
        bearer: &str,
        accounts: &Accounts,
        write: bool,
    ) -> AppResult<cn_storage::VaultDb> {
        let key = wrapping_key(bearer)?;
        let plain = decrypt_aead_packed(&key, &self.wrapped_db_key, &self.binding(user)?)?;
        let db_key: &[u8; 32] = plain
            .as_slice()
            .try_into()
            .map_err(|_| invalid("授权无效。"))?;
        let path = accounts.mcp_database(user, &self.workspace)?;
        cn_storage::VaultDb::open_existing(
            path,
            &self.workspace,
            db_key,
            write && self.permissions.contains(&Permission::Write),
        )
    }

    fn valid(&self, now: i64) -> bool {
        self.issued_at <= now
            && now < self.expires_at
            && self.expires_at.saturating_sub(self.issued_at) <= i64::from(MAX_MINUTES) * 60_000
            && !self.permissions.is_empty()
    }

    fn allow_call(&mut self) -> bool {
        if self
            .window
            .is_none_or(|start| start.elapsed() >= Duration::from_secs(60))
        {
            self.window = Some(Instant::now());
            self.calls = 0;
        }
        if self.calls >= 60 {
            return false;
        }
        self.calls += 1;
        true
    }
}

// The digest used for lookup and the installation key alone cannot unwrap a DB key.
fn wrapping_key(bearer: &str) -> AppResult<Zeroizing<[u8; 32]>> {
    hkdf_sha256_32(bearer.as_bytes(), None, b"cloudnotes-personal-mcp-db-v1")
}

// Separate from accounts.enc so restoring an old site backup cannot bring
// revoked grants back. The site archive has an explicit file allowlist.
pub(super) struct Grants {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    by_user: HashMap<String, Grant>,
    clock: cn_core::HlcClock,
}

impl Grants {
    pub(super) fn open(root: &Path, key: &[u8; 32]) -> AppResult<Self> {
        let path = root.join(FILE);
        let key = hkdf_sha256_32(key, None, DOMAIN)?;
        let by_user = if path.try_exists()? {
            let bytes = decrypt_aead_packed(&key, &fs::read(&path)?, DOMAIN)?;
            serde_json::from_slice(&bytes)?
        } else {
            HashMap::new()
        };
        let device = hkdf_sha256_32(key.as_slice(), None, b"cloudnotes-personal-mcp-clock-v1")?;
        let clock = cn_core::HlcClock::new(hex::encode(&device[..8]));
        Ok(Self {
            path,
            key,
            by_user,
            clock,
        })
    }

    // Commit atomically under the server writer lock before exposing a new token.
    fn store(&mut self, user: &str, grant: Option<Grant>) -> AppResult<()> {
        let now = now_ms();
        let mut records = self.by_user.clone();
        records.retain(|id, g| id != user && g.valid(now));
        if let Some(g) = grant {
            records.insert(user.into(), g);
        }
        let bytes = Zeroizing::new(serde_json::to_vec(&records)?);
        let encrypted = encrypt_aead_packed(&self.key, &bytes, DOMAIN)?;
        write_bytes_atomic(&self.path, &encrypted)?;
        self.by_user = records;
        Ok(())
    }

    pub(super) fn revoke(&mut self, user: &str) -> AppResult<()> {
        if self.by_user.contains_key(user) {
            self.store(user, None)?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestGrant {
    workspace_id: String,
    // Existing native clients send only the workspace. Preserve their defaults.
    #[serde(default = "default_minutes")]
    ttl_minutes: u32,
    #[serde(default = "default_permissions")]
    permissions: Vec<Permission>,
}

fn default_minutes() -> u32 {
    30
}
fn default_permissions() -> Vec<Permission> {
    vec![Permission::Read]
}

impl RequestGrant {
    fn parse(body: Value) -> AppResult<Self> {
        let req: Self = serde_json::from_value(body)
            .map_err(|_| invalid("请检查授权工作区、有效期和权限。"))?;
        if !(1..=MAX_MINUTES).contains(&req.ttl_minutes) {
            return Err(invalid("令牌有效期须为 1 分钟至 365 天。"));
        }
        if req.permissions.is_empty()
            || req.permissions.len() > 3
            || req
                .permissions
                .iter()
                .enumerate()
                .any(|(i, p)| req.permissions[..i].contains(p))
        {
            return Err(invalid("请至少选择一项权限，每项权限只能选择一次。"));
        }
        Ok(req)
    }
}

impl Session {
    fn permits(&self, ws: &str) -> bool {
        self.issued.elapsed() < LIFETIME
            && self.core.as_ref().is_some_and(|core| {
                let status = core.get_security_status();
                let idle = status.policy.auto_lock_idle_secs;
                status.lock_state == LockState::Unlocked
                    && (idle == 0 || self.active.elapsed() < Duration::from_secs(idle))
                    && core.security().is_workspace_unlocked(ws)
            })
    }
}

impl Server {
    pub(super) fn grant_info(&self, user: &str) -> Value {
        match self.grants.by_user.get(user).filter(|g| g.valid(now_ms())) {
            Some(g) => json!({
                "active":true, "workspace_id":g.workspace, "expires_at":g.expires_at,
                "permissions":g.permissions,
                "ttl_minutes":(g.expires_at-g.issued_at)/60_000,
                "available": self.accounts.mcp_database(user, &g.workspace).is_ok(),
                "max_ttl_minutes":MAX_MINUTES
            }),
            None => json!({"active":false,"max_ttl_minutes":MAX_MINUTES}),
        }
    }

    pub(super) fn enable_mcp(&mut self, token: &str, body: Value) -> AppResult<Value> {
        let request = RequestGrant::parse(body)?;
        let session = self
            .sessions
            .get(token)
            .ok_or_else(|| invalid("登录已失效。"))?;
        if !session.permits(&request.workspace_id) {
            return Err(invalid("请先解锁你要授权的工作区。"));
        }
        let core = session
            .core
            .as_ref()
            .ok_or_else(|| invalid("请先解锁保险库。"))?;
        let (db, keys, _) = core.get_or_open_db(&request.workspace_id)?;
        if db.db_path().canonicalize()?
            != self
                .accounts
                .mcp_database(&session.user, &request.workspace_id)?
        {
            return Err(invalid("请检查授权工作区。"));
        }
        let issued_at = now_ms();
        let secret = Zeroizing::new(random_token::<32>());
        let mut grant = Grant {
            digest: Sha256::digest(secret.as_bytes()).into(),
            workspace: request.workspace_id,
            wrapped_db_key: Vec::new(),
            permissions: request.permissions,
            issued_at,
            expires_at: issued_at + i64::from(request.ttl_minutes) * 60_000,
            window: None,
            calls: 0,
        };
        let key = wrapping_key(&secret)?;
        grant.wrapped_db_key =
            encrypt_aead_packed(&key, &keys.db_key, &grant.binding(&session.user)?)?;
        self.grants.store(&session.user, Some(grant))?;
        let mut info = self.grant_info(&session.user);
        info["token"] = json!(secret.as_str());
        Ok(info)
    }

    pub fn mcp(&mut self, bearer: &str, request: Value) -> Response {
        let digest: [u8; 32] = Sha256::digest(bearer.as_bytes()).into();
        let now = now_ms();
        let Some((user_id, grant)) = self
            .grants
            .by_user
            .iter_mut()
            .find(|(_, g)| g.digest == digest && g.valid(now))
        else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        let Ok(user) = self.accounts.by_id(user_id) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        if user.disabled || user.must_change {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if !grant.allow_call() {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        let id = &request["id"];
        let error = |code: i32, message: &str| {
            Json(json!({"jsonrpc":"2.0","id":id,
            "error":{"code":code,"message":message}}))
            .into_response()
        };
        let method = request["method"].as_str().unwrap_or("");
        if request["jsonrpc"] != "2.0"
            || method.is_empty()
            || request.as_object().is_none_or(|fields| {
                fields
                    .keys()
                    .any(|k| !matches!(k.as_str(), "jsonrpc" | "id" | "method" | "params"))
            })
        {
            return error(-32600, "Invalid request");
        }
        if method == "notifications/initialized" && request.get("id").is_none() {
            return StatusCode::ACCEPTED.into_response();
        }
        if !id.is_string() && !id.is_number() {
            return error(-32600, "Invalid request id");
        }
        let result = match method {
            "initialize" => json!({
                "protocolVersion":"2025-06-18", "capabilities": if grant.permissions.contains(&Permission::Read) {
                    json!({"tools":{}, "prompts":{"listChanged":false}})
                } else { json!({"tools":{}}) },
                "serverInfo":{"name":"CloudNotes", "version":env!("CARGO_PKG_VERSION")}
            }),
            "ping" => json!({}),
            "tools/list" => tools::list(&grant.permissions),
            "prompts/list" if grant.permissions.contains(&Permission::Read) => cn_core::note_prompts(),
            "prompts/get" if grant.permissions.contains(&Permission::Read) => {
                let Some(prompt) = cn_core::note_prompt(&request["params"]) else {
                    return error(-32602, "Invalid prompt or topic");
                };
                prompt
            }
            "tools/call" => {
                let params = &request["params"];
                let write = params["name"].as_str().is_some_and(tools::is_write);
                if write && !grant.permissions.contains(&Permission::Write) {
                    return error(-32602, "Tool not authorized");
                }
                let remaining = if user.quota_mb > 0 && write {
                    let Ok(used) = self.accounts.used(user_id) else {
                        return error(-32603, "Cannot determine remaining storage");
                    };
                    Some((user.quota_mb * MIB).saturating_sub(used))
                } else {
                    None
                };
                let Ok(db) = grant.open_db(user_id, bearer, &self.accounts, write) else {
                    return error(-32603, "Workspace unavailable");
                };
                if let Some(limit) = self.backups.snapshot_limit().filter(|_| write) {
                    if db.set_snapshot_limit(limit, false).is_err() {
                        return error(-32603, "Workspace unavailable");
                    }
                }
                match tools::call(&db, &self.grants.clock, &grant.permissions, params, remaining) {
                    Ok(output) => json!({"content":[{"type":"text","text":output.to_string()}]}),
                    Err(_) => return error(-32602, "Tool not authorized, invalid input, unavailable page or insufficient storage"),
                }
            }
            _ => return error(-32601, "Method not found"),
        };
        Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
    }
}

#[cfg(test)]
mod tests;
