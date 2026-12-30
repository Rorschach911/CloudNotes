//! The same lock covers registry writes, vault operations and backup snapshots.
//! Database handles, unlock state and activity timers belong to one login only.
use crate::{
    accounts::{invalid, random_token, Accounts, BiometricDevice, Factor, User, MIB, OWNER},
    backup::Backups,
    rpc,
};
use axum::http::{
    header::{COOKIE, USER_AGENT},
    HeaderMap,
};
use cn_core::{now_ms, AppError, AppResult, CaptchaStore, LockState};
use cn_service::AppCoreService;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

mod actions;
mod audit;
mod auth;
mod devices;
pub(crate) mod mail;
use audit::{Audit, Kind};
mod mcp;
#[cfg(test)]
mod tests;

pub type Shared = Arc<Mutex<Server>>;
const LIFETIME: Duration = Duration::from_secs(12 * 3600);
const CHALLENGE_TTL: Duration = Duration::from_secs(180);

pub struct Server {
    accounts: Accounts,
    audit: Audit,
    devices: devices::DeviceHistory,
    mail: mail::MailState,
    word_challenges: HashMap<String, auth::WordChallenge>,
    biometric_challenges: HashMap<String, auth::BiometricChallenge>,
    grants: mcp::Grants,
    pub backups: Backups,
    pub captcha: CaptchaStore,
    secure_cookie: bool,
    sessions: HashMap<String, Session>,
    pending: HashMap<String, Challenge>,
    limits: HashMap<String, Attempts>,
}
struct Challenge {
    next_method: String,
    user: String,
    issued: Instant,
    ip: String,
}
struct Session {
    id: String,
    device_id: String,
    user: String,
    issued: Instant,
    active: Instant,
    last_active: i64,
    device: String,
    recovered: bool,
    core: Option<AppCoreService>,
    binding: Option<(Instant, Zeroizing<String>)>,
}
impl Session {
    fn touch(&mut self) {
        self.active = Instant::now();
        self.last_active = now_ms();
    }
}
#[derive(Default)]
struct Attempts {
    failures: u8,
    last: Option<Instant>,
}
impl Attempts {
    fn check(&mut self) -> AppResult<()> {
        if let Some(last) = self.last {
            let elapsed = last.elapsed().as_secs();
            if elapsed >= 30 {
                self.failures = 0;
            } else if self.failures >= 5 {
                return Err(AppError::LockoutCooldown {
                    retry_after_sec: 30 - elapsed,
                });
            }
        }
        Ok(())
    }
    fn record<T>(&mut self, result: AppResult<T>) -> AppResult<T> {
        if result.is_err() {
            self.last = Some(Instant::now());
            self.failures = self.failures.saturating_add(1)
        } else {
            *self = Self::default()
        }
        result
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Login {
    username: String,
    password: String,
    captcha_id: String,
    answer: String,
    code: Option<String>,
    key: Option<String>,
}
#[derive(Deserialize, Default)]
pub struct Verify {
    challenge: String,
    #[serde(default)]
    code: String,
    #[serde(default)]
    password: String,
    key: Option<String>,
}
pub type SignIn = (Option<String>, Value);

impl Server {
    pub fn open(
        root: &Path,
        key: [u8; 32],
        password: Option<&str>,
        secure_cookie: bool,
    ) -> AppResult<Self> {
        Ok(Self {
            accounts: Accounts::open(root, key, password)?,
            audit: Audit::open(root, &key)?,
            devices: devices::DeviceHistory::open(root, &key)?,
            mail: mail::MailState::open(root, &key)?,
            word_challenges: HashMap::new(),
            biometric_challenges: HashMap::new(),
            grants: mcp::Grants::open(root, &key)?,
            backups: Backups::open(root, key)?,
            secure_cookie,
            captcha: CaptchaStore::default(),
            sessions: HashMap::new(),
            pending: HashMap::new(),
            limits: HashMap::new(),
        })
    }

    pub fn expire(&mut self) {
        self.mail.expire();
        self.word_challenges
            .retain(|_, p| p.issued.elapsed() < CHALLENGE_TTL);
        self.biometric_challenges
            .retain(|_, p| p.issued.elapsed() < CHALLENGE_TTL);
        self.pending
            .retain(|_, v| v.issued.elapsed() < CHALLENGE_TTL);
        self.sessions.retain(|_, s| {
            if s.issued.elapsed() >= LIFETIME {
                return false;
            }
            if s.binding
                .as_ref()
                .is_some_and(|(since, _)| since.elapsed() >= Duration::from_secs(300))
            {
                s.binding = None
            }
            if let Some(core) = &s.core {
                let status = core.get_security_status();
                let idle = status.policy.auto_lock_idle_secs;
                if status.lock_state == LockState::Unlocked
                    && idle > 0
                    && s.active.elapsed() >= Duration::from_secs(idle)
                {
                    core.lock_client(false, "web_idle");
                } else {
                    core.sweep_trash_if_due();
                }
            }
            true
        });
        let active: std::collections::HashSet<(String, String)> = self
            .sessions
            .values()
            .map(|s| (s.user.clone(), s.device_id.clone()))
            .collect();
        let _ = self.devices.prune(now_ms(), &active);
    }

    pub fn token(&self, h: &HeaderMap, require_id: bool) -> Option<String> {
        let token = h
            .get_all(COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .find_map(|s| s.trim().strip_prefix("cn_session="))?;
        let s = self.sessions.get(token)?;
        if s.issued.elapsed() >= LIFETIME
            || require_id && h.get("x-cloudnotes-session")?.to_str().ok()? != s.id
        {
            return None;
        }
        Some(token.into())
    }

    pub fn cookie(&self, token: &str) -> String {
        let age = if token.is_empty() {
            0
        } else {
            LIFETIME.as_secs()
        };
        let secure = if self.secure_cookie { "; Secure" } else { "" };
        format!("cn_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={age}{secure}")
    }

    fn issue(&mut self, h: &HeaderMap, user: &str) -> AppResult<SignIn> {
        let mut info = self.accounts.info(self.accounts.by_id(user)?)?;
        if let Some(previous) = self.token(h, false) {
            self.sessions.remove(&previous);
        }
        let client_dev = devices::client_device_id(h);
        // 携带持久化设备 ID 时，同账号同一设备重新登录替换旧在线会话，避免产生重复在线条目
        if let Some(ref cid) = client_dev {
            self.sessions
                .retain(|_, s| !(s.user == user && s.device_id == *cid));
        }
        // Bound in-memory cores without displacing other accounts.
        let devices = self.sessions.iter().filter(|(_, s)| s.user == user);
        if devices.clone().count() >= 24 {
            if let Some((token, _)) = devices.min_by_key(|(_, s)| s.active) {
                self.sessions.remove(&token.clone());
            }
        }
        let token = random_token::<32>();
        let id = random_token::<16>();
        let device_id = client_dev.unwrap_or_else(|| id.clone());
        info["session_id"] = json!(id);
        let now = Instant::now();
        let device = h
            .get(USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("未知设备")
            .chars()
            .take(200)
            .collect();
        self.sessions.insert(
            token.clone(),
            Session {
                id,
                device_id,
                user: user.into(),
                issued: now,
                active: now,
                last_active: now_ms(),
                device,
                recovered: false,
                core: None,
                binding: None,
            },
        );
        Ok((Some(token), info))
    }

    fn revoke_others(&mut self, user: &str, keep: Option<&str>) {
        self.pending.retain(|_, p| p.user != user);
        self.word_challenges
            .retain(|_, p| p.user.as_deref() != Some(user));
        self.biometric_challenges.retain(|_, p| p.user != user);
        self.sessions
            .retain(|k, s| s.user != user || Some(k.as_str()) == keep);
        if let Some(s) = keep.and_then(|k| self.sessions.get_mut(k)) {
            s.binding = None
        }
    }
    fn user(&self, token: &str) -> AppResult<&User> {
        let s = self
            .sessions
            .get(token)
            .ok_or_else(|| invalid("会话已结束。"))?;
        self.accounts.by_id(&s.user)
    }
    pub fn ready(&self, token: &str, admin: bool) -> bool {
        self.user(token).is_ok_and(|u| {
            !u.disabled
                && (!u.must_change || self.sessions[token].recovered)
                && (!admin || u.admin())
        })
    }
    pub fn logout(&mut self, token: &str) {
        self.sessions.remove(token);
    }

    pub fn core(&mut self, token: &str, touch: bool) -> AppResult<&AppCoreService> {
        if !self.ready(token, false) {
            return Err(invalid("请先修改初始密码。"));
        }
        let session = self.sessions.get_mut(token).unwrap();
        if touch {
            session.touch()
        }
        if session.core.is_none() {
            session.core = Some(self.accounts.core(&session.user)?);
        }
        let core = session.core.as_ref().unwrap();
        if let Some(limit) = self.backups.snapshot_limit() {
            core.set_snapshot_limit(limit)?;
        }
        Ok(core)
    }

    #[cfg(test)]
    pub fn command(&mut self, token: &str, cmd: &str, args: Value) -> AppResult<Value> {
        self.command_request(&HeaderMap::new(), token, cmd, args)
    }

    pub fn command_request(
        &mut self,
        h: &HeaderMap,
        token: &str,
        cmd: &str,
        args: Value,
    ) -> AppResult<Value> {
        let user = self.user(token)?;
        let id = user.id.clone();
        let quota_mb = user.quota_mb;
        if quota_mb > 0
            && ((cmd == "offline_history" && !args["request"]["upload"].is_null())
                || (cmd == "offline_sync" && args["request"]["ops"].as_array().is_some_and(|ops| !ops.is_empty()))
                || cmd.starts_with("create_")
                || cmd.starts_with("update_")
                || matches!(
                    cmd,
                    "apply_block_mutations"
                        | "apply_checked_block_mutations"
                        | "save_page_draft"
                        | "change_page_tag"
                        | "set_page_tags"
                        | "upsert_tag"
                        | "quick_capture_append"
                        | "move_page_cross_workspace"
                        | "restore_page_snapshot"
                        | "ingest_attachment_bytes"
                        | "init_pin_security"
                ))
            && cmd != "update_security_policy"
        {
            let extra = args
                .pointer("/input/bytes_base64")
                .and_then(Value::as_str)
                .map_or_else(
                    || serde_json::to_vec(&args).map_or(0, |b| b.len() as u64),
                    |b| (b.len() as u64).div_ceil(4) * 3,
                );
            if self.accounts.used(&id)?.saturating_add(extra) > quota_mb * MIB {
                return Err(invalid("存储配额不足，请清空回收站或联系管理员。"));
            }
        }
        let resets_pin = matches!(cmd, "recover_pin" | "migrate_pin_security");
        let limit_key = format!("recover-pin:{id}");
        if resets_pin {
            self.limits.entry(limit_key.clone()).or_default().check()?;
        }
        let result = if matches!(cmd, "import_transfer" | "offline_blob_upload") {
            let remaining = if quota_mb == 0 {
                u64::MAX
            } else {
                (quota_mb * MIB).saturating_sub(self.accounts.used(&id)?)
            };
            if cmd == "offline_blob_upload" {
                rpc::upload_offline_blob(self.core(token, false)?, args, remaining)
            } else {
                rpc::import_transfer(self.core(token, true)?, args, remaining)
            }
        } else {
            rpc::dispatch(self.core(token, cmd != "get_security_status" && !cmd.starts_with("offline_"))?, cmd, args)
        };
        if matches!(
            cmd,
            "init_pin_security"
                | "create_workspace"
                | "import_transfer"
                | "update_workspace"
                | "change_pin"
                | "update_security_policy"
                | "recover_pin"
                | "migrate_pin_security"
        ) && result.is_ok()
            || matches!(cmd, "unlock_with_pin" | "change_pin") && result.is_err()
        {
            // Other cores cache the registry and security policy. Drop stale keys.
            for (k, s) in &mut self.sessions {
                if k != token && s.user == id {
                    s.core = None;
                }
            }
        }
        if result.is_err()
            && matches!(
                cmd,
                "change_pin" | "recover_pin" | "unlock_with_pin" | "migrate_pin_security"
            )
        {
            self.audit
                .warning(h, self.accounts.by_id(&id)?, "PIN 解锁、恢复或修改失败")?;
        }
        let result = if resets_pin {
            self.limits.entry(limit_key).or_default().record(result)
        } else {
            result
        }?;
        if matches!(cmd, "change_pin" | "recover_pin" | "migrate_pin_security") {
            self.grants.revoke(&id)?;
            self.revoke_others(&id, Some(token));
            self.audit
                .log(h, self.accounts.by_id(&id)?, "已修改或重置 PIN", true)?;
        }
        let account = self.accounts.by_id(&id)?;
        if resets_pin
            || matches!(cmd, "init_pin_security" | "change_pin")
            || cmd == "unlock_with_pin"
                && (account.login_envelope.is_none() || account.recovery_proofs.is_empty())
        {
            let mut user = account.clone();
            let core = self.sessions[token].core.as_ref().unwrap();
            if resets_pin || user.recovery_proofs.is_empty() {
                user.recovery_proofs =
                    core.recovery_login_proofs(|pos, word| self.accounts.word_proof(&id, pos, word))?;
            }
            if resets_pin {
                // 使用 24 词恢复或迁移 PIN 后自动吊销已绑定的生物认证设备
                user.biometric_devices.clear();
            }
            user.login_envelope = Some(core.security().seal_account_login(&id)?);
            self.accounts.save(user)?;
        }
        Ok(result)
    }
}
