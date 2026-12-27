//! The same lock covers registry writes, vault operations and backup snapshots.
//! Database handles, unlock state and activity timers belong to one login only.
use crate::{
    accounts::{invalid, random_token, Accounts, Factor, User, MIB, OWNER},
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
mod mcp;
#[cfg(test)]
mod tests;

pub type Shared = Arc<Mutex<Server>>;
const LIFETIME: Duration = Duration::from_secs(12 * 3600);
const CHALLENGE_TTL: Duration = Duration::from_secs(180);

pub struct Server {
    accounts: Accounts,
    grants: mcp::Grants,
    pub backups: Backups,
    pub captcha: CaptchaStore,
    secure_cookie: bool,
    sessions: HashMap<String, Session>,
    pending: HashMap<String, Challenge>,
    limits: HashMap<String, Attempts>,
}
struct Challenge {
    user: String,
    issued: Instant,
    attempts: u8,
}
struct Session {
    id: String,
    user: String,
    issued: Instant,
    active: Instant,
    last_active: i64,
    device: String,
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

#[derive(Deserialize)]
pub struct Login {
    username: String,
    password: String,
    captcha_id: String,
    answer: String,
    code: Option<String>,
}
#[derive(Deserialize)]
pub struct Verify {
    challenge: String,
    code: String,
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
                }
            }
            true
        });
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

    pub fn login(&mut self, h: &HeaderMap, input: Login) -> AppResult<SignIn> {
        if !self.captcha.verify(&input.captcha_id, &input.answer) {
            return Err(invalid("加法验证码错误或已过期，请刷新后重试。"));
        }
        self.credentials(h, &input.username, &input.password, input.code)
    }
    fn credentials(
        &mut self,
        h: &HeaderMap,
        name: &str,
        password: &str,
        code: Option<String>,
    ) -> AppResult<SignIn> {
        let user = self.accounts.by_name(name);
        let limit = self
            .limits
            .entry(user.map_or("", |u| &u.id).into())
            .or_default();
        limit.check()?;
        // Perform the same Argon2 operation even if the account does not exist.
        let check = user.unwrap_or(self.accounts.by_id(OWNER)?).check(password);
        let user = limit.record(
            check.and_then(|_| user.ok_or_else(|| invalid("账号或密码不正确，或账号已停用。"))),
        )?;
        let id = user.id.clone();
        if user.factor.is_none() {
            return self.issue(h, &id);
        }
        if self.pending.len() >= 512 {
            return Err(invalid("登录请求过多，请稍后重试。"));
        }
        let challenge = random_token::<32>();
        self.pending.insert(
            challenge.clone(),
            Challenge {
                user: id,
                issued: Instant::now(),
                attempts: 0,
            },
        );
        match code.filter(|v| !v.is_empty()) {
            None => Ok((None, json!({"challenge":challenge}))),
            Some(code) => self.verify(h, Verify { challenge, code }),
        }
    }

    pub fn verify(&mut self, h: &HeaderMap, input: Verify) -> AppResult<SignIn> {
        let mut pending = self
            .pending
            .remove(&input.challenge)
            .filter(|p| p.issued.elapsed() < CHALLENGE_TTL)
            .ok_or_else(|| invalid("二次验证已过期，请重新登录。"))?;
        let mut user = self.accounts.by_id(&pending.user)?.clone();
        let limit = self.limits.entry(format!("otp:{}", user.id)).or_default();
        limit.check()?;
        let result = limit.record(
            user.factor
                .as_mut()
                .ok_or_else(|| invalid("请重新登录。"))?
                .consume(&input.code),
        );
        if result.is_err() && pending.attempts < 4 {
            pending.attempts += 1;
            self.pending.insert(input.challenge, pending);
        }
        result?;
        self.accounts.save(user.clone())?;
        self.issue(h, &user.id)
    }
    fn issue(&mut self, h: &HeaderMap, user: &str) -> AppResult<SignIn> {
        let mut info = self.accounts.info(self.accounts.by_id(user)?)?;
        if let Some(previous) = self.token(h, false) {
            self.sessions.remove(&previous);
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
                user: user.into(),
                issued: now,
                active: now,
                last_active: now_ms(),
                device,
                core: None,
                binding: None,
            },
        );
        Ok((Some(token), info))
    }

    fn revoke_others(&mut self, user: &str, keep: Option<&str>) {
        self.pending.retain(|_, p| p.user != user);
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
        self.user(token)
            .is_ok_and(|u| !u.disabled && !u.must_change && (!admin || u.admin()))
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
        Ok(session.core.as_ref().unwrap())
    }

    pub fn command(&mut self, token: &str, cmd: &str, args: Value) -> AppResult<Value> {
        let user = self.user(token)?;
        let id = user.id.clone();
        if user.quota_mb > 0
            && (cmd.starts_with("create_")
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
                        | "init_master_security"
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
            if self.accounts.used(&id)?.saturating_add(extra) > user.quota_mb * MIB {
                return Err(invalid("存储配额不足，请清空回收站或联系管理员。"));
            }
        }
        let result = if cmd == "import_transfer" {
            let remaining = if user.quota_mb == 0 { u64::MAX } else {
                (user.quota_mb * MIB).saturating_sub(self.accounts.used(&id)?)
            };
            rpc::import_transfer(self.core(token, true)?, args, remaining)
        } else {
            rpc::dispatch(self.core(token, cmd != "get_security_status")?, cmd, args)
        };
        if matches!(
            cmd,
            "init_master_security"
                | "create_workspace"
                | "import_transfer"
                | "update_workspace"
                | "rotate_master_password"
                | "update_security_policy"
                | "unlock_with_recovery_kit"
        ) && result.is_ok()
            || cmd == "unlock_with_pin" && result.is_err()
        {
            // Other cores cache the registry and security policy. Drop stale keys.
            for (k, s) in &mut self.sessions {
                if k != token && s.user == id {
                    s.core = None;
                }
            }
        }
        if result.is_ok() && matches!(cmd, "rotate_master_password" | "unlock_with_recovery_kit") {
            self.grants.revoke(&id)?;
        }
        result
    }
}
