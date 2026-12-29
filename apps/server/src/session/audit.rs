//! IP counters, server policy and security events share one encrypted snapshot.
//! All writes run under the session server's existing writer lock.
use super::{invalid, now_ms, random_token, AppError, AppResult, HeaderMap, User, USER_AGENT};
use cn_crypto::{decrypt_aead_packed, encrypt_aead_packed, hkdf_sha256_32, write_bytes_atomic};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const FILE: &str = "security-audit.enc";
const DOMAIN: &[u8] = b"cloudnotes-security-audit-v1";
const MAX_EVENTS: usize = 500;
const MAX_PENDING: usize = 4096;

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Password,
    // Shares the password ban counter but does not start the password retry timer.
    KeyOrWords,
    Totp,
    Recovery,
}

fn default_password_retry_seconds() -> u16 {
    5
}

#[derive(Clone, Serialize, Deserialize)]
struct Policy {
    password_limit: u16,
    #[serde(default = "default_password_retry_seconds")]
    password_retry_seconds: u16,
    totp_limit: u16,
    recovery_limit: u16,
    lock_minutes: u16,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            password_limit: 10,
            password_retry_seconds: default_password_retry_seconds(),
            totp_limit: 3,
            recovery_limit: 11,
            lock_minutes: 30,
        }
    }
}

impl Policy {
    fn limit(&self, kind: Kind) -> u16 {
        match kind {
            Kind::Password | Kind::KeyOrWords => self.password_limit,
            Kind::Totp => self.totp_limit,
            Kind::Recovery => self.recovery_limit,
        }
    }

    fn validate(&self) -> AppResult<()> {
        if self.password_retry_seconds > 3600 {
            return Err(invalid("密码重试等待时间需为 0 至 3600 秒。"));
        }
        if !(1..=100).contains(&self.password_limit)
            || !(1..=100).contains(&self.totp_limit)
            || !(1..=100).contains(&self.recovery_limit)
            || !(1..=1440).contains(&self.lock_minutes)
        {
            return Err(invalid("失败次数需为 1 至 100，封禁分钟数需为 1 至 1440。"));
        }
        Ok(())
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Attempts {
    password: u16,
    #[serde(default)]
    password_retry_until: i64,
    totp: u16,
    recovery: u16,
    last: i64,
    until: i64,
}

impl Attempts {
    fn count(&mut self, kind: Kind) -> &mut u16 {
        match kind {
            Kind::Password | Kind::KeyOrWords => &mut self.password,
            Kind::Totp => &mut self.totp,
            Kind::Recovery => &mut self.recovery,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Event {
    id: String,
    at: i64,
    username: String,
    ip: IpAddr,
    device: String,
    event: String,
    alert: bool,
    success: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    user_id: Option<String>,
    #[serde(default)]
    login: bool,
    read: bool,
    event: Event,
}

#[derive(PartialEq)]
enum Outcome {
    Failure,
    LoginFailure,
    Login,
    Activity,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    policy: Policy,
    attempts: HashMap<IpAddr, Attempts>,
    records: VecDeque<Record>,
}

// The HTTP layer replaces this internal header with the actual client address.
// Never consult forwarded headers or a client-controlled device identifier here.
fn address(h: &HeaderMap) -> IpAddr {
    h.get("x-cn-real-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical())
        .unwrap_or(Ipv4Addr::LOCALHOST.into())
}

impl State {
    fn append(
        &mut self,
        h: &HeaderMap,
        user: Option<&User>,
        event: &str,
        alert: bool,
        outcome: Outcome,
    ) {
        let ip = address(h);
        let device: String = h
            .get(USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("未知设备")
            .chars()
            .take(200)
            .collect();
        let login = outcome == Outcome::Login;
        let user_id = user.map(|u| u.id.clone());
        let new_device = login && {
            let mut previous = self
                .records
                .iter()
                .filter(|r| r.login && r.event.success && r.user_id == user_id)
                .peekable();
            previous.peek().is_some()
                && !previous.any(|r| r.event.ip == ip && r.event.device == device)
        };
        self.records.push_front(Record {
            user_id,
            login: login || outcome == Outcome::LoginFailure,
            read: false,
            event: Event {
                id: random_token::<16>(),
                at: now_ms(),
                username: user.map_or_else(String::new, |u| u.username.clone()),
                ip,
                device,
                event: if new_device {
                    format!("新设备或新 IP · {event}")
                } else {
                    event.into()
                },
                alert: alert || new_device,
                success: !matches!(outcome, Outcome::Failure | Outcome::LoginFailure),
            },
        });
        self.records.truncate(MAX_EVENTS);
    }

    fn attempts(&mut self, ip: IpAddr, now: i64) -> &mut Attempts {
        self.attempts.retain(|_, a| a.until == 0 || a.until > now);
        // Bound stale counters from infrequent failures without evicting any active ban.
        if !self.attempts.contains_key(&ip) && self.attempts.len() >= MAX_PENDING {
            if let Some(oldest) = self
                .attempts
                .iter()
                .filter(|(_, a)| a.until == 0)
                .min_by_key(|(_, a)| (a.password_retry_until > now, a.last))
                .map(|(&ip, _)| ip)
            {
                self.attempts.remove(&oldest);
            }
        }
        self.attempts.entry(ip).or_default()
    }
}

pub(super) struct Audit {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    state: State,
}

impl Audit {
    pub(super) fn open(root: &Path, key: &[u8; 32]) -> AppResult<Self> {
        let path = root.join(FILE);
        let key = hkdf_sha256_32(key, None, DOMAIN)?;
        let state: State = if path.try_exists()? {
            let bytes = decrypt_aead_packed(&key, &fs::read(&path)?, DOMAIN)?;
            serde_json::from_slice(&bytes)?
        } else {
            State::default()
        };
        state.policy.validate()?;
        Ok(Self { path, key, state })
    }

    fn store(&mut self, next: State) -> AppResult<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(&next)?);
        let encrypted = encrypt_aead_packed(&self.key, &bytes, DOMAIN)?;
        write_bytes_atomic(&self.path, &encrypted)?;
        self.state = next;
        Ok(())
    }

    pub(super) fn check(&self, h: &HeaderMap) -> AppResult<()> {
        self.check_login(h, false)
    }

    pub(super) fn check_login(&self, h: &HeaderMap, has_password: bool) -> AppResult<()> {
        if let Some(a) = self.state.attempts.get(&address(h)) {
            let now = now_ms();
            let left = a.until.saturating_sub(now);
            if left > 0 {
                return Err(AppError::LockoutCooldown {
                    retry_after_sec: (left as u64).div_ceil(1000),
                });
            }
            let retry = a.password_retry_until.saturating_sub(now);
            if has_password && retry > 0 {
                return Err(AppError::PasswordRetryCooldown {
                    retry_after_sec: (retry as u64).div_ceil(1000),
                });
            }
        }
        Ok(())
    }

    pub(super) fn failure(
        &mut self,
        h: &HeaderMap,
        kind: Kind,
        user: Option<&User>,
        event: &str,
    ) -> AppResult<()> {
        let password = matches!(kind, Kind::Password);
        self.check_login(h, password)?;
        let now = now_ms();
        let mut next = self.state.clone();
        let limit = next.policy.limit(kind);
        let minutes = next.policy.lock_minutes;
        let retry = next.policy.password_retry_seconds;
        let outcome = if matches!(kind, Kind::Recovery) {
            Outcome::Failure
        } else {
            Outcome::LoginFailure
        };
        let attempts = next.attempts(address(h), now);
        attempts.last = now;
        *attempts.count(kind) += 1;
        if *attempts.count(kind) >= limit {
            attempts.password_retry_until = 0;
            attempts.until = now + i64::from(minutes) * 60_000;
            let message = format!("{event}，IP 已封禁 {minutes} 分钟");
            next.append(h, user, &message, true, outcome);
        } else {
            if password && retry > 0 {
                attempts.password_retry_until = now + i64::from(retry) * 1000;
            }
            next.append(h, user, event, true, outcome);
        }
        self.store(next)?;
        self.check_login(h, password)
    }

    pub(super) fn success(&mut self, h: &HeaderMap, kind: Kind) -> AppResult<()> {
        self.check(h)?;
        let ip = address(h);
        if !self.state.attempts.contains_key(&ip) {
            return Ok(());
        }
        let mut next = self.state.clone();
        if let Some(a) = next.attempts.get_mut(&ip) {
            *a.count(kind) = 0;
            if a.until != 0
                || (a.password == 0
                    && a.totp == 0
                    && a.recovery == 0
                    && a.password_retry_until <= now_ms())
            {
                next.attempts.remove(&ip);
            }
        }
        self.store(next)
    }

    pub(super) fn login(
        &mut self,
        h: &HeaderMap,
        user: &User,
        event: &str,
        recovered: bool,
    ) -> AppResult<()> {
        let mut next = self.state.clone();
        next.append(h, Some(user), event, recovered, Outcome::Login);
        self.store(next)
    }

    pub(super) fn warning(&mut self, h: &HeaderMap, user: &User, event: &str) -> AppResult<()> {
        let mut next = self.state.clone();
        next.append(h, Some(user), event, true, Outcome::Failure);
        self.store(next)
    }

    pub(super) fn log(
        &mut self,
        h: &HeaderMap,
        user: &User,
        event: &str,
        alert: bool,
    ) -> AppResult<()> {
        let mut next = self.state.clone();
        next.append(h, Some(user), event, alert, Outcome::Activity);
        self.store(next)
    }

    pub(super) fn events(&self, user: Option<&User>) -> Value {
        let mut unread = 0;
        let mut events = vec![];
        for record in &self.state.records {
            if user.is_some_and(|u| record.user_id.as_ref() != Some(&u.id)) {
                continue;
            }
            if record.event.alert && !record.read {
                unread += 1;
            }
            let mut event = json!(&record.event);
            event["login"] = json!(record.login);
            events.push(event);
        }
        json!({ "events": events, "unread": unread })
    }

    pub(super) fn read(&mut self, user: &User) -> AppResult<()> {
        let mut next = self.state.clone();
        for record in &mut next.records {
            if record.user_id.as_ref() == Some(&user.id) && record.event.alert {
                record.read = true;
            }
        }
        self.store(next)
    }

    pub(super) fn policy(&self) -> Value {
        json!(self.state.policy)
    }

    pub(super) fn update(&mut self, input: &Value) -> AppResult<Value> {
        let mut policy =
            Policy::deserialize(input).map_err(|_| invalid("请填写完整的 IP 封禁策略。"))?;
        // Clients from before this field was added still submit the other four limits.
        let previous = self.state.policy.password_retry_seconds;
        if input.get("password_retry_seconds").is_none() {
            policy.password_retry_seconds = previous;
        }
        policy.validate()?;
        let mut next = self.state.clone();
        // Recalculate active waits from the time of the original failure.
        // Never reopen a wait that has already ended.
        let now = now_ms();
        let delta = (i64::from(policy.password_retry_seconds) - i64::from(previous)) * 1000;
        for a in next
            .attempts
            .values_mut()
            .filter(|a| a.password_retry_until > now)
        {
            a.password_retry_until += delta;
        }
        next.policy = policy;
        self.store(next)?;
        Ok(self.policy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Accounts;
    use tempfile::tempdir;

    const KEY: [u8; 32] = [15; 32];

    fn headers(ip: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("x-cn-real-ip", ip.parse().unwrap());
        h.insert(USER_AGENT, "test-device".parse().unwrap());
        h
    }

    fn disable_wait(audit: &mut Audit) {
        let mut policy = audit.policy();
        policy["password_retry_seconds"] = json!(0);
        audit.update(&policy).unwrap();
    }

    #[test]
    fn password_wait_survives_restart_without_counting_early_retries() {
        let tmp = tempdir().unwrap();
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        let mut policy = audit.policy();
        policy["password_limit"] = json!(2);
        policy["password_retry_seconds"] = json!(45);
        audit.update(&policy).unwrap();
        let h = headers("192.0.2.5");
        let ip = address(&h);
        assert!(matches!(
            audit.failure(&h, Kind::Password, None, "失败"),
            Err(AppError::PasswordRetryCooldown {
                retry_after_sec: 40..=45
            })
        ));
        let until = audit.state.attempts[&ip].password_retry_until;
        drop(audit);
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        assert!(matches!(
            audit.check_login(&headers("::ffff:192.0.2.5"), true),
            Err(AppError::PasswordRetryCooldown { .. })
        ));
        audit.check_login(&headers("192.0.2.6"), true).unwrap();
        audit.check(&h).unwrap();
        assert!(matches!(
            audit.failure(&h, Kind::Password, None, "失败"),
            Err(AppError::PasswordRetryCooldown { .. })
        ));
        assert_eq!(audit.state.records.len(), 1);
        assert_eq!(audit.state.attempts[&ip].password, 1);
        assert_eq!(audit.state.attempts[&ip].password_retry_until, until);
        audit
            .state
            .attempts
            .get_mut(&ip)
            .unwrap()
            .password_retry_until = now_ms() - 1;
        audit.check_login(&h, true).unwrap();
        assert!(matches!(
            audit.failure(&h, Kind::Password, None, "失败"),
            Err(AppError::LockoutCooldown { .. })
        ));
        disable_wait(&mut audit);
        assert!(matches!(
            audit.check(&h),
            Err(AppError::LockoutCooldown { .. })
        ));
    }

    #[test]
    fn only_password_failures_start_the_wait_and_other_logins_cannot_cancel_it() {
        let tmp = tempdir().unwrap();
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        let h = headers("192.0.2.1");
        for kind in [Kind::KeyOrWords, Kind::Totp, Kind::Recovery] {
            audit.failure(&h, kind, None, "失败").unwrap();
            audit.check_login(&h, true).unwrap();
            audit.success(&h, kind).unwrap();
        }
        assert!(matches!(
            audit.failure(&h, Kind::Password, None, "失败"),
            Err(AppError::PasswordRetryCooldown { .. })
        ));
        audit.success(&h, Kind::KeyOrWords).unwrap();
        assert!(audit.check_login(&h, true).is_err());
        disable_wait(&mut audit);
        audit.check_login(&h, true).unwrap();
        audit.failure(&h, Kind::Password, None, "失败").unwrap();
    }

    #[test]
    fn legacy_state_and_older_admin_clients_preserve_password_retry_policy() {
        let legacy =
            json!({"password_limit":10,"totp_limit":3,"recovery_limit":11,"lock_minutes":30});
        let snapshot: State = serde_json::from_value(json!({
            "policy":legacy, "records":[],
            "attempts":{"192.0.2.1":{"password":1,"totp":0,"recovery":0,"last":10,"until":0}}
        }))
        .unwrap();
        assert_eq!(snapshot.policy.password_retry_seconds, 5);
        assert_eq!(
            snapshot.attempts[&address(&headers("192.0.2.1"))].password_retry_until,
            0
        );
        let tmp = tempdir().unwrap();
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        audit.store(snapshot).unwrap();
        let mut policy = audit.policy();
        policy["password_retry_seconds"] = json!(19);
        audit.update(&policy).unwrap();
        assert_eq!(audit.update(&legacy).unwrap(), policy);
        for bad in [json!(null), json!(1.5), json!("5"), json!(-1), json!(3601)] {
            let mut request = policy.clone();
            request["password_retry_seconds"] = bad;
            assert!(audit.update(&request).is_err());
        }
        assert_eq!(Audit::open(tmp.path(), &KEY).unwrap().policy(), policy);
    }

    #[test]
    fn failures_lock_all_flows_on_the_same_address_even_after_restart() {
        for (kind, threshold) in [(Kind::Password, 10), (Kind::Totp, 3), (Kind::Recovery, 11)] {
            let tmp = tempdir().unwrap();
            let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
            disable_wait(&mut audit);
            let h = headers("192.0.2.6");
            for _ in 1..threshold {
                audit.failure(&h, kind, None, "验证失败").unwrap();
                audit.check(&h).unwrap();
            }
            let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
            assert!(matches!(
                audit.failure(&h, kind, None, "验证失败"),
                Err(AppError::LockoutCooldown {
                    retry_after_sec: 1790..=1800
                })
            ));
            let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
            assert!(audit.check(&headers("::ffff:192.0.2.6")).is_err());
            audit.check(&headers("192.0.2.7")).unwrap();
            for flow in [Kind::Password, Kind::Recovery, Kind::Totp] {
                assert!(audit.success(&h, flow).is_err());
                assert!(audit.failure(&h, flow, None, "验证失败").is_err());
            }
            assert_eq!(audit.state.records.len(), threshold);
            audit.state.attempts.get_mut(&address(&h)).unwrap().until = now_ms() - 1;
            audit.check(&h).unwrap();
            audit.failure(&h, kind, None, "验证失败").unwrap();
            assert_eq!(
                *audit
                    .state
                    .attempts
                    .get_mut(&address(&h))
                    .unwrap()
                    .count(kind),
                1
            );
        }
    }

    #[test]
    fn successful_checks_only_reset_their_own_counter() {
        let tmp = tempdir().unwrap();
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        disable_wait(&mut audit);
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "192.0.2.1".parse().unwrap());
        assert_eq!(address(&h), IpAddr::from(Ipv4Addr::LOCALHOST));
        for _ in 0..2 {
            audit.failure(&h, Kind::Password, None, "失败").unwrap();
            audit.failure(&h, Kind::Totp, None, "失败").unwrap();
        }
        audit.success(&h, Kind::Password).unwrap();
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        assert_eq!(audit.state.attempts[&address(&h)].password, 0);
        assert!(audit.failure(&h, Kind::Totp, None, "失败").is_err());
    }

    #[test]
    fn policy_requires_valid_limits_and_does_not_store_the_confirmation_password() {
        let tmp = tempdir().unwrap();
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        assert!(audit.update(&json!({})).is_err());
        let policy = json!({"password_limit": 1, "password_retry_seconds":3600, "totp_limit": 100, "recovery_limit": 9, "lock_minutes": 1440});
        let mut request = policy.clone();
        request["password"] = json!("test-confirmation");
        assert_eq!(audit.update(&request).unwrap(), policy);
        for (key, bad) in [
            ("password_limit", 0),
            ("totp_limit", 101),
            ("recovery_limit", -1),
            ("lock_minutes", 1441),
        ] {
            let mut request = policy.clone();
            request[key] = json!(bad);
            assert!(audit.update(&request).is_err());
        }
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        assert_eq!(audit.policy(), policy);
        assert!(audit
            .failure(&HeaderMap::new(), Kind::Password, None, "失败")
            .is_err());
        assert!(Audit::open(tmp.path(), &[4; 32]).is_err());
    }

    #[test]
    fn notices_are_private_to_the_account_id_and_persist_read_status() {
        let tmp = tempdir().unwrap();
        let accounts = Accounts::open(tmp.path(), KEY, Some("Example-Pass-42")).unwrap();
        let mut owner = accounts.users[0].clone();
        let mut other = owner.clone();
        other.id = "other-id".into();
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        disable_wait(&mut audit);
        let h = headers("2001:db8::a");
        audit.log(&h, &owner, "登录", false).unwrap();
        audit
            .failure(&h, Kind::Password, Some(&owner), "密码错误")
            .unwrap();
        audit.log(&h, &other, "密钥更新", true).unwrap();
        audit.failure(&h, Kind::Password, None, "未知账号").unwrap();
        owner.username = "renamed".into();
        let events = audit.events(Some(&owner));
        assert_eq!(events["unread"], 1);
        assert_eq!(events["events"].as_array().unwrap().len(), 2);
        let failure = &events["events"][0];
        assert_eq!(failure["alert"], true);
        assert_eq!(failure["success"], false);
        assert_eq!(failure["login"], true);
        assert_eq!(events["events"][1]["login"], false);
        assert_eq!(failure["device"], "test-device");
        assert_eq!(failure["ip"], "2001:db8::a");
        assert!(failure.get("user_id").is_none());
        assert_eq!(audit.events(None)["events"].as_array().unwrap().len(), 4);
        audit.read(&owner).unwrap();
        let audit = Audit::open(tmp.path(), &KEY).unwrap();
        assert_eq!(audit.events(Some(&owner))["unread"], 0);
        assert_eq!(audit.events(Some(&other))["unread"], 1);
        let bytes = fs::read(tmp.path().join(FILE)).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("test-device"));
    }

    #[test]
    fn new_device_or_address_warns_once_and_recovery_always_warns() {
        let tmp = tempdir().unwrap();
        let accounts = Accounts::open(tmp.path(), KEY, Some("Example-Pass-42")).unwrap();
        let owner = &accounts.users[0];
        let known = headers("192.0.2.1");
        let mut other = headers("192.0.2.2");
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        audit.log(&other, owner, "关闭密码登录", false).unwrap();
        audit.login(&known, owner, "验证通过", false).unwrap();
        assert_eq!(audit.events(Some(owner))["unread"], 0);
        let mut audit = Audit::open(tmp.path(), &KEY).unwrap();
        audit.login(&other, owner, "账号登录", false).unwrap();
        audit.login(&other, owner, "账号登录", false).unwrap();
        assert_eq!(audit.events(Some(owner))["unread"], 1);
        other.insert(USER_AGENT, "another-device".parse().unwrap());
        audit.login(&other, owner, "账号登录", false).unwrap();
        assert_eq!(audit.events(Some(owner))["unread"], 2);
        audit.login(&known, owner, "使用恢复词登录", true).unwrap();
        assert_eq!(audit.events(Some(owner))["unread"], 3);
    }

    #[test]
    fn event_history_and_client_device_length_are_bounded() {
        let mut state = State::default();
        let mut h = HeaderMap::new();
        h.insert(USER_AGENT, "x".repeat(500).parse().unwrap());
        for i in 0..=MAX_EVENTS {
            state.append(&h, None, &i.to_string(), false, Outcome::Activity);
        }
        assert_eq!(state.records.len(), MAX_EVENTS);
        assert_eq!(state.records[0].event.event, MAX_EVENTS.to_string());
        assert_eq!(state.records[0].event.device.len(), 200);
        assert_eq!(state.records.back().unwrap().event.event, "1");
    }
}
