//! All public sign-in paths use the same IP ban.
//! Account policy is authoritative even if a client submits fewer factors.
use super::*;
use rand::{rngs::OsRng, seq::index};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub(super) struct WordChallenge {
    pub(super) user: Option<String>,
    pub(super) issued: Instant,
    ip: String,
    positions: Vec<usize>,
}

/// 生物认证挑战-响应状态（一次性有效，绑定用户、设备、用途与来源 IP）。
pub(super) struct BiometricChallenge {
    pub(super) user: String,
    pub(super) device_id: String,
    purpose: String,
    session_id: Option<String>,
    pub(super) issued: Instant,
    ip: String,
}

/// 计算生物认证挑战的 HMAC-SHA256 签名，全程不传输密钥明文。
fn biometric_mac(
    secret: &[u8; 32],
    purpose: &str,
    user_id: &str,
    device_id: &str,
    challenge: &str,
) -> [u8; 32] {
    let payload = format!("cloudnotes-bio-v1:{purpose}:{user_id}:{device_id}:{challenge}");
    cn_crypto::hmac_sha256(secret, payload.as_bytes())
}

fn valid_device_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn ip(h: &HeaderMap) -> String {
    h.get("x-cn-real-ip")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1")
        .into()
}

fn login_error() -> AppError {
    invalid("账号、登录方式或凭据不正确，或账号已停用。")
}

impl Server {
    pub fn login(&mut self, h: &HeaderMap, input: Login) -> AppResult<SignIn> {
        // A premature retry must not consume a fresh captcha.
        self.audit.check_login(h, !input.password.is_empty())?;
        let key_only = input.key.is_some() && input.password.is_empty() && input.code.is_none();
        if !key_only && !self.captcha.verify(&input.captcha_id, &input.answer) {
            return Err(invalid("加法验证码错误或已过期，请刷新后重试。"));
        }
        self.authenticate(h, input)
    }

    #[cfg(test)]
    pub(crate) fn credentials(
        &mut self,
        h: &HeaderMap,
        name: &str,
        password: &str,
        code: Option<String>,
    ) -> AppResult<SignIn> {
        self.authenticate(
            h,
            Login {
                username: name.into(),
                password: password.into(),
                code,
                ..Default::default()
            },
        )
    }

    fn authenticate(&mut self, h: &HeaderMap, input: Login) -> AppResult<SignIn> {
        self.check_factors(h, input, None)
    }

    pub fn verify(&mut self, h: &HeaderMap, input: Verify) -> AppResult<SignIn> {
        self.audit.check(h)?;
        let pending = self
            .pending
            .get(&input.challenge)
            .filter(|p| p.issued.elapsed() < CHALLENGE_TTL && p.ip == ip(h))
            .ok_or_else(|| invalid("二次验证已过期，请重新登录。"))?;
        let expected = (pending.user.clone(), pending.next_method.clone());
        let credentials = Login {
            password: input.password,
            code: Some(input.code).filter(|c| !c.is_empty()),
            key: input.key,
            ..Default::default()
        };
        let result = self.check_factors(h, credentials, Some(expected));
        if result.is_ok() || matches!(result, Err(AppError::LockoutCooldown { .. })) {
            self.pending.remove(&input.challenge);
        }
        result
    }

    // The server chooses the remaining factor. A second request cannot select
    // another account, repeat the first factor, or start a new challenge.
    fn check_factors(
        &mut self,
        h: &HeaderMap,
        input: Login,
        second: Option<(String, String)>,
    ) -> AppResult<SignIn> {
        let has_password = !input.password.is_empty();
        self.audit.check_login(h, has_password)?;
        let name = input.username.trim().to_lowercase();
        let key_hash: Option<[u8; 32]> = input
            .key
            .as_ref()
            .map(|key| Sha256::digest(key.trim()).into());
        let key_matches = |u: &User| {
            u.key_hash
                .zip(key_hash)
                .is_some_and(|(a, b)| bool::from(a.ct_eq(&b)))
        };
        let user = self.accounts.users.iter().find(|u| {
            if let Some((id, _)) = &second {
                u.id == *id
            } else if name.is_empty() {
                key_matches(u)
            } else {
                u.username.to_lowercase() == name || u.email.as_deref() == Some(name.as_str())
            }
        });
        let methods = user.map(User::methods).unwrap_or_default();
        let wants = |v: &str| methods.iter().any(|s| s == v);
        let code = input.code.as_deref().filter(|v| !v.is_empty());
        let supplied: Vec<_> = [
            has_password.then_some("password"),
            key_hash.map(|_| "key"),
            code.map(|_| "totp"),
        ]
        .into_iter()
        .flatten()
        .collect();
        // Use the same Argon2 verifier for an unknown username.
        let password_ok = !has_password
            || user
                .unwrap_or(self.accounts.by_id(OWNER)?)
                .check(&input.password)
                .is_ok();
        let valid = user.is_some_and(|u| {
            !u.disabled
                && password_ok
                && (!wants("password") || u.password_expires_at.is_none_or(|t| t > now_ms()))
                && (!wants("key") || u.key_active())
                && (key_hash.is_none() || key_matches(u))
                && (1..=2).contains(&methods.len())
                && !supplied.is_empty()
                && supplied.iter().all(|m| wants(m))
                && second.as_ref().is_none_or(|(_, expected)| {
                    methods.len() == 2 && supplied.as_slice() == [expected.as_str()]
                })
        });
        if !valid {
            let kind = if has_password {
                Kind::Password
            } else if supplied == ["totp"] {
                Kind::Totp
            } else {
                Kind::KeyOrWords
            };
            self.audit
                .failure(h, kind, user, "账号、凭据或登录方式错误")?;
            return Err(login_error());
        }
        let mut user = user.unwrap().clone();
        if let Some(code) = code {
            // Consume a first-step TOTP immediately. A backup code is only
            // valid when the password has already been verified.
            let allow_backup = wants("password") && (has_password || second.is_some());
            if !user.factor.as_mut().is_some_and(|factor| {
                if allow_backup {
                    factor.consume(code)
                } else {
                    factor.consume_totp(code)
                }
                .is_ok()
            }) {
                self.audit
                    .failure(h, Kind::Totp, Some(&user), "Authenticator 验证失败")?;
                return Err(login_error());
            }
            self.accounts.save(user.clone())?;
        }
        if second.is_none() {
            if let Some(next) = methods.iter().find(|m| !supplied.contains(&m.as_str())) {
                if self.pending.len() >= 512 {
                    return Err(invalid("登录请求过多，请稍后重试。"));
                }
                let challenge = random_token::<32>();
                self.pending.insert(
                    challenge.clone(),
                    Challenge {
                        user: user.id,
                        next_method: next.clone(),
                        issued: Instant::now(),
                        ip: ip(h),
                    },
                );
                return Ok((None, json!({"challenge":challenge,"next_method":next})));
            }
        }
        if wants("password") || wants("key") {
            self.audit.success(h, Kind::Password)?;
        }
        if wants("totp") {
            self.audit.success(h, Kind::Totp)?;
        }
        let event = match (wants("password"), wants("totp"), wants("key")) {
            (true, true, _) => "密码 + Authenticator 登录",
            (true, _, true) => "密码 + 密钥登录",
            (_, true, true) => "Authenticator + 密钥登录",
            (_, true, _) => "Authenticator 登录",
            (_, _, true) => "密钥登录",
            _ => "密码登录",
        };
        self.finish_login(h, &user, event, false)
    }

    fn finish_login(
        &mut self,
        h: &HeaderMap,
        user: &User,
        event: &str,
        recovery: bool,
    ) -> AppResult<SignIn> {
        // Only the login that verified every factor gets a fresh open core.
        // Polls and cached cookies can never re-open a locked session.
        let mut opened = None;
        if !recovery && !user.must_change {
            if let Some(envelope) = &user.login_envelope {
                let core = self.accounts.core(&user.id)?;
                if let Some(limit) = self.backups.snapshot_limit() {
                    core.set_snapshot_limit(limit)?;
                }
                match core.unlock_after_account_login(&user.id, envelope) {
                    Ok(()) => opened = Some(core),
                    Err(AppError::LockoutCooldown { .. }) => (),
                    Err(_) => {
                        // A stale envelope after an interrupted PIN change
                        // will be refreshed on the next successful unlock.
                        let mut stale = user.clone();
                        stale.login_envelope = None;
                        self.accounts.save(stale)?;
                    }
                }
            }
        }
        self.audit.login(h, user, event, recovery)?;
        let (token, mut info) = self.issue(h, &user.id)?;
        let token_str = token.as_ref().unwrap().clone();
        let (device_id, device_name, login_at) = {
            let session = self.sessions.get_mut(&token_str).unwrap();
            session.core = opened;
            if recovery {
                // This session still has to unlock with the PIN. Never clear a
                // temporary-password requirement for other sessions.
                session.recovered = true;
                info["must_change"] = json!(false);
            }
            (
                session.device_id.clone(),
                session.device.clone(),
                session.last_active,
            )
        };
        // 将本次登录归并记录到该设备的持久化档案中（最长保留 180 天）
        let client_ip = devices::client_ip_str(h);
        self.devices.record_login(
            &user.id,
            &device_id,
            &device_name,
            &client_ip,
            event,
            login_at,
        )?;
        Ok((token, info))
    }

    pub fn challenge_words(&mut self, h: &HeaderMap, body: Value) -> AppResult<Value> {
        self.audit.check(h)?;
        let name = body["username"].as_str().unwrap_or_default().trim();
        if name.is_empty() || self.word_challenges.len() >= 512 {
            return Err(invalid("请检查用户名，稍后重试。"));
        }
        let user = self.accounts.by_name(name).map(|u| u.id.clone());
        let mut positions: Vec<_> = index::sample(&mut OsRng, 24, 3)
            .iter()
            .map(|i| i + 1)
            .collect();
        positions.sort_unstable();
        let challenge = random_token::<32>();
        self.word_challenges.insert(
            challenge.clone(),
            WordChallenge {
                user,
                issued: Instant::now(),
                positions: positions.clone(),
                ip: ip(h),
            },
        );
        Ok(json!({"challenge":challenge,"positions":positions}))
    }

    pub fn login_words(&mut self, h: &HeaderMap, body: Value) -> AppResult<SignIn> {
        self.audit.check(h)?;
        let user = self
            .accounts
            .by_name(body["username"].as_str().unwrap_or_default());
        let challenge = self
            .word_challenges
            .remove(body["challenge"].as_str().unwrap_or_default());
        let valid = if let (Some(u), Some(c), Some(words)) =
            (user, challenge, body["words"].as_array())
        {
            if !u.disabled
                && u.recovery_proofs.len() == 24
                && words.len() == 3
                && c.issued.elapsed() < CHALLENGE_TTL
                && c.ip == ip(h)
                && c.user.as_deref() == Some(&u.id)
            {
                let mut valid = true;
                for (pos, word) in c.positions.iter().zip(words) {
                    let proof =
                        self.accounts
                            .word_proof(&u.id, *pos, word.as_str().unwrap_or_default());
                    valid &= bool::from(proof.ct_eq(&u.recovery_proofs[pos - 1]));
                }
                valid
            } else {
                false
            }
        } else {
            false
        };
        if !valid {
            self.audit
                .failure(h, Kind::KeyOrWords, user, "恢复词登录失败")?;
            return Err(invalid("用户名、恢复词位置或单词不匹配，请重新获取题目。"));
        }
        let user = user.unwrap().clone();
        self.audit.success(h, Kind::KeyOrWords)?;
        self.finish_login(h, &user, "使用恢复词登录", true)
    }

    /// 发起生物认证登录：校验设备已绑定后下发一次性随机挑战。
    pub fn start_biometric_login(&mut self, h: &HeaderMap, body: Value) -> AppResult<Value> {
        self.audit.check(h)?;
        let device_id = body["device_id"].as_str().unwrap_or_default().trim();
        if !valid_device_id(device_id) || self.biometric_challenges.len() >= 512 {
            return Err(invalid("本机生物认证绑定无效或已失效，请使用其他方式登录。"));
        }
        let user = self
            .accounts
            .users
            .iter()
            .find(|u| {
                !u.disabled
                    && !u.must_change
                    && u.biometric_devices.iter().any(|d| d.id == device_id)
            })
            .ok_or_else(|| invalid("本机生物认证绑定已失效或被吊销，请使用其他方式登录。"))?;
        let challenge = random_token::<32>();
        let user_id = user.id.clone();
        self.biometric_challenges.insert(
            challenge.clone(),
            BiometricChallenge {
                user: user_id.clone(),
                device_id: device_id.to_owned(),
                purpose: "login".into(),
                session_id: None,
                issued: Instant::now(),
                ip: ip(h),
            },
        );
        Ok(json!({ "challenge": challenge, "user_id": user_id }))
    }

    /// 完成生物认证登录：验签通过后一步签发新会话并直接解锁服务端保险库。
    pub fn login_biometric(&mut self, h: &HeaderMap, body: Value) -> AppResult<SignIn> {
        self.audit.check(h)?;
        let device_id = body["device_id"].as_str().unwrap_or_default().trim();
        let challenge_id = body["challenge"].as_str().unwrap_or_default().trim();
        let sig_hex = body["signature"].as_str().unwrap_or_default().trim();
        let pending = self.biometric_challenges.remove(challenge_id);
        let sig_bytes: Option<[u8; 32]> = hex::decode(sig_hex)
            .ok()
            .and_then(|v| v.try_into().ok());

        let matched_user = pending
            .as_ref()
            .and_then(|c| self.accounts.by_id(&c.user).ok())
            .cloned();

        let valid = if let (Some(c), Some(sig), Some(u)) = (&pending, sig_bytes, &matched_user) {
            if !u.disabled
                && !u.must_change
                && c.purpose == "login"
                && c.device_id == device_id
                && c.issued.elapsed() < CHALLENGE_TTL
                && c.ip == ip(h)
            {
                u.biometric_devices
                    .iter()
                    .find(|d| d.id == device_id)
                    .is_some_and(|dev| {
                        let expected =
                            biometric_mac(&dev.secret, "login", &u.id, device_id, challenge_id);
                        bool::from(expected.ct_eq(&sig))
                    })
            } else {
                false
            }
        } else {
            false
        };

        if !valid {
            self.audit.failure(
                h,
                Kind::KeyOrWords,
                matched_user.as_ref(),
                "生物认证登录失败",
            )?;
            return Err(invalid("生物认证验证失败或已失效，请使用密码或其他方式登录。"));
        }

        let mut user = matched_user.unwrap();
        if let Some(dev) = user
            .biometric_devices
            .iter_mut()
            .find(|d| d.id == device_id)
        {
            dev.last_used_at = Some(now_ms());
        }
        self.accounts.save(user.clone())?;
        self.audit.success(h, Kind::KeyOrWords)?;
        self.finish_login(h, &user, "生物认证登录", false)
    }

    /// 发起已登录会话内的生物认证解 PIN 挑战（锁定态也可调用）。
    pub fn start_biometric_unlock(
        &mut self,
        h: &HeaderMap,
        token: &str,
        body: Value,
    ) -> AppResult<Value> {
        if !self.ready(token, false) {
            return Err(invalid("会话不可用，请重新登录。"));
        }
        let device_id = body["device_id"].as_str().unwrap_or_default().trim();
        let user = self.user(token)?.clone();
        if !valid_device_id(device_id)
            || !user.biometric_devices.iter().any(|d| d.id == device_id)
        {
            return Err(invalid("当前设备未绑定生物认证或已被吊销，请使用 PIN 解锁。"));
        }
        if self.sessions[token].recovered || user.login_envelope.is_none() {
            return Err(invalid("请先输入一次 PIN 码解锁以刷新安全信封。"));
        }
        if self.biometric_challenges.len() >= 512 {
            return Err(invalid("请求过多，请稍后重试。"));
        }
        let challenge = random_token::<32>();
        let session_id = self.sessions[token].id.clone();
        self.biometric_challenges.insert(
            challenge.clone(),
            BiometricChallenge {
                user: user.id.clone(),
                device_id: device_id.to_owned(),
                purpose: "unlock".into(),
                session_id: Some(session_id),
                issued: Instant::now(),
                ip: ip(h),
            },
        );
        Ok(json!({ "challenge": challenge, "user_id": user.id }))
    }

    /// 完成已登录会话内的生物认证解 PIN，直接恢复保险库解锁状态。
    pub fn unlock_biometric(
        &mut self,
        h: &HeaderMap,
        token: &str,
        body: Value,
    ) -> AppResult<Value> {
        if !self.ready(token, false) {
            return Err(invalid("会话不可用，请重新登录。"));
        }
        let device_id = body["device_id"].as_str().unwrap_or_default().trim();
        let challenge_id = body["challenge"].as_str().unwrap_or_default().trim();
        let sig_hex = body["signature"].as_str().unwrap_or_default().trim();
        let pending = self.biometric_challenges.remove(challenge_id);
        let sig_bytes: Option<[u8; 32]> = hex::decode(sig_hex)
            .ok()
            .and_then(|v| v.try_into().ok());

        let mut user = self.user(token)?.clone();
        let session_id = self.sessions[token].id.clone();
        let recovered = self.sessions[token].recovered;
        let valid = if let (Some(c), Some(sig)) = (&pending, sig_bytes) {
            c.purpose == "unlock"
                && c.user == user.id
                && c.device_id == device_id
                && c.session_id.as_deref() == Some(session_id.as_str())
                && c.issued.elapsed() < CHALLENGE_TTL
                && c.ip == ip(h)
                && user
                    .biometric_devices
                    .iter()
                    .find(|d| d.id == device_id)
                    .is_some_and(|dev| {
                        let expected =
                            biometric_mac(&dev.secret, "unlock", &user.id, device_id, challenge_id);
                        bool::from(expected.ct_eq(&sig))
                    })
        } else {
            false
        };

        if !valid {
            self.audit.warning(h, &user, "生物认证解锁 PIN 失败")?;
            return Err(invalid("生物认证解锁失败，请使用 PIN 码解锁。"));
        }
        if recovered {
            return Err(invalid("恢复登录会话需先输入一次 PIN 码解锁。"));
        }
        let envelope = user
            .login_envelope
            .clone()
            .ok_or_else(|| invalid("请先输入一次 PIN 码解锁以刷新安全信封。"))?;

        let status = {
            let core = self.core(token, true)?;
            core.unlock_after_account_login(&user.id, &envelope)?;
            core.get_security_status()
        };
        if let Some(dev) = user
            .biometric_devices
            .iter_mut()
            .find(|d| d.id == device_id)
        {
            dev.last_used_at = Some(now_ms());
        }
        self.accounts.save(user)?;
        Ok(serde_json::to_value(status)?)
    }

    pub(crate) fn reset_delivery(
        &mut self,
        h: &HeaderMap,
        body: &Value,
        finish: bool,
    ) -> AppResult<mail::Delivery> {
        self.audit.check(h)?;
        let delivery = if finish {
            self.prepare_reset_finish(body)?
        } else {
            self.prepare_reset(body)?
        };
        let user = self
            .accounts
            .by_name(body["username"].as_str().unwrap_or_default());
        match delivery {
            None => {
                self.audit
                    .failure(h, Kind::Recovery, user, "找回密码验证失败")?;
                Err(invalid("用户名、邮箱或验证码不匹配，或验证码已失效。"))
            }
            Some(item) => {
                let event = if finish {
                    "已通过找回密码验证"
                } else {
                    "已申请找回密码"
                };
                self.audit
                    .log(h, user.ok_or_else(login_error)?, event, true)?;
                if finish {
                    self.audit.success(h, Kind::Recovery)?;
                }
                Ok(item)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use totp_rs::TOTP;

    const PASSWORD: &str = "OwnerLogin-2026";
    const KEY: [u8; 32] = [73; 32];

    fn sign_in(s: &mut Server) -> String {
        s.credentials(&HeaderMap::new(), "admin", PASSWORD, None)
            .unwrap()
            .0
            .unwrap()
    }

    fn key_input(key: &str) -> Login {
        Login {
            key: Some(key.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn login_policy_is_enforced_across_devices_and_email_aliases() {
        let tmp = tempdir().unwrap();
        let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
        let h = HeaderMap::new();
        let mut user = s.accounts.by_id(OWNER).unwrap().clone();
        user.email = Some("bound@example.test".into());
        s.accounts.save(user).unwrap();
        let token = s
            .credentials(&h, "BOUND@EXAMPLE.TEST", PASSWORD, None)
            .unwrap()
            .0
            .unwrap();
        let generated = s
            .write(&token, "account/key/create", json!({"password":PASSWORD}))
            .unwrap();
        let key = generated["key"].as_str().unwrap();
        assert!(key.starts_with("cnk1_"));
        assert!(s.login(&h, key_input(key)).is_err());
        for methods in [
            json!([]),
            json!(["key", "key"]),
            json!(["totp"]),
            json!(["key", "password", "totp"]),
        ] {
            assert!(s
                .write(
                    &token,
                    "account/login-methods",
                    json!({"password":PASSWORD,"methods":methods})
                )
                .is_err());
        }
        s.write(
            &token,
            "account/login-methods",
            json!({"password":PASSWORD,"methods":["password","key"]}),
        )
        .unwrap();
        let (cookie, step) = s.login(&h, key_input(key)).unwrap();
        assert!(cookie.is_none());
        assert_eq!(step["next_method"], "password");
        let password = || Verify {
            challenge: step["challenge"].as_str().unwrap().into(),
            password: PASSWORD.into(),
            ..Default::default()
        };
        let mut other_ip = HeaderMap::new();
        other_ip.insert("x-cn-real-ip", "192.0.2.2".parse().unwrap());
        assert!(s.verify(&other_ip, password()).is_err());
        assert!(s
            .verify(
                &h,
                Verify {
                    key: Some(key.into()),
                    password: String::new(),
                    ..password()
                }
            )
            .is_err());
        let (token2, _) = s.verify(&h, password()).unwrap();
        assert!(s.require_unlocked(&token2.unwrap()).is_err());
        assert!(s.verify(&h, password()).is_err());
        let (cookie, step) = s.credentials(&h, "admin", PASSWORD, None).unwrap();
        assert!(cookie.is_none());
        assert_eq!(step["next_method"], "key");
        let response = || Verify {
            challenge: step["challenge"].as_str().unwrap().into(),
            key: Some(key.into()),
            ..Default::default()
        };
        assert!(s
            .verify(
                &h,
                Verify {
                    key: Some("wrong".into()),
                    ..response()
                }
            )
            .is_err());
        assert!(s.verify(&h, response()).unwrap().0.is_some());
        let both = Login {
            username: "admin".into(),
            password: PASSWORD.into(),
            ..key_input(key)
        };
        let other = s.authenticate(&h, both).unwrap().0.unwrap();
        s.write(
            &other,
            "account/login-methods",
            json!({"password":PASSWORD,"methods":["key"]}),
        )
        .unwrap();
        assert!(!s.sessions.contains_key(&token));
        assert!(s
            .write(&other, "account/key/revoke", json!({"password":PASSWORD}))
            .is_err());
        drop(s);
        let mut s = Server::open(tmp.path(), KEY, None, true).unwrap();
        assert!(s.credentials(&h, "admin", PASSWORD, None).is_err());
        let (token, info) = s.login(&h, key_input(key)).unwrap();
        assert!(info.get("key").is_none());
        let token = token.unwrap();
        let log = s.read(&token, "account/security").unwrap();
        assert!(!log.to_string().contains(key));
        assert!(!log.to_string().contains(PASSWORD));
        assert!(log["unread"].as_u64().unwrap() > 0);
        s.write(&token, "account/security/read", json!({})).unwrap();
        assert_eq!(s.read(&token, "account/security").unwrap()["unread"], 0);
        s.write(&token, "account/key/create", json!({"password":PASSWORD}))
            .unwrap();
        assert!(s.login(&h, key_input(key)).is_err());
    }

    #[test]
    fn key_expiry_is_persistent_and_enforced_at_both_steps() {
        let tmp = tempdir().unwrap();
        let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
        let token = sign_in(&mut s);
        let h = HeaderMap::new();
        for bad in [json!(now_ms() - 1), json!("tomorrow"), json!(-1)] {
            assert!(s
                .write(
                    &token,
                    "account/key/create",
                    json!({"password":PASSWORD,"expires_at":bad})
                )
                .is_err());
        }
        let until = now_ms() + 86400000;
        let data = s
            .write(
                &token,
                "account/key/create",
                json!({"password":PASSWORD,"expires_at":until}),
            )
            .unwrap();
        let key = data["key"].as_str().unwrap();
        assert_eq!(data["key_expires_at"], until);
        drop(s);
        let mut s = Server::open(tmp.path(), KEY, None, true).unwrap();
        let token = sign_in(&mut s);
        assert_eq!(s.read(&token, "session").unwrap()["key_expires_at"], until);
        assert!(s
            .write(&token, "account/key/expiry", json!({"password":PASSWORD}))
            .is_err());
        let info = s
            .write(
                &token,
                "account/key/expiry",
                json!({"password":PASSWORD,"expires_at":null}),
            )
            .unwrap();
        assert!(info["key_expires_at"].is_null());
        assert!(info.get("key").is_none());
        let enable = json!({"password":PASSWORD,"methods":["key","password"]});
        s.write(&token, "account/login-methods", enable.clone())
            .unwrap();
        let (_, step) = s.login(&h, key_input(key)).unwrap();
        let verify = |step: &Value| Verify {
            challenge: step["challenge"].as_str().unwrap().into(),
            password: PASSWORD.into(),
            ..Default::default()
        };
        s.write(
            &token,
            "account/key/expiry",
            json!({"password":PASSWORD,"expires_at":until}),
        )
        .unwrap();
        assert!(s.verify(&h, verify(&step)).is_err());
        let (_, step) = s.login(&h, key_input(key)).unwrap();
        let mut user = s.accounts.by_id(OWNER).unwrap().clone();
        user.key_expires_at = Some(now_ms() - 1);
        s.accounts.save(user).unwrap();
        assert!(s.verify(&h, verify(&step)).is_err());
        assert!(s.login(&h, key_input(key)).is_err());
        assert!(s.credentials(&h, "admin", PASSWORD, None).is_err());
        assert!(s.write(&token, "account/login-methods", enable).is_err());
        assert!(s
            .write(
                &token,
                "account/key/expiry",
                json!({"password":PASSWORD,"expires_at":null})
            )
            .is_err());
        let data = s
            .write(&token, "account/key/create", json!({"password":PASSWORD}))
            .unwrap();
        assert!(data["key_expires_at"].is_null());
        assert!(s
            .login(&h, key_input(data["key"].as_str().unwrap()))
            .is_ok());
    }

    #[test]
    fn three_words_are_position_bound_one_use_and_never_replace_the_pin() {
        let tmp = tempdir().unwrap();
        let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
        let token = sign_in(&mut s);
        let first = s
            .command(
                &token,
                "init_pin_security",
                json!({"input":{"pin":"023459"}}),
            )
            .unwrap();
        let words = first["recovery_words"].as_array().unwrap();
        assert_eq!(words.len(), 24);
        assert!(s
            .command(
                &token,
                "init_pin_security",
                json!({"input":{"pin":"023459"}})
            )
            .is_err());
        drop(s);
        let mut s = Server::open(tmp.path(), KEY, None, true).unwrap();
        let h = HeaderMap::new();
        let challenge = |s: &mut Server| {
            let question = s.challenge_words(&h, json!({"username":"admin"})).unwrap();
            let positions = question["positions"].as_array().unwrap();
            assert_eq!(positions.len(), 3);
            assert!(positions.windows(2).all(|w| w[0].as_u64() < w[1].as_u64()));
            let answer: Vec<_> = positions
                .iter()
                .map(|p| words[p.as_u64().unwrap() as usize - 1].clone())
                .collect();
            json!({"username":"admin","challenge":question["challenge"],"words":answer})
        };
        let valid = challenge(&mut s);
        let mut wrong = valid.clone();
        wrong["words"][1] = json!("invalid-word");
        assert!(s.login_words(&h, wrong).is_err());
        assert!(s.login_words(&h, valid).is_err());
        let valid = challenge(&mut s);
        let (token, info) = s.login_words(&h, valid.clone()).unwrap();
        assert!(s.login_words(&h, valid.clone()).is_err());
        assert!(info.get("recovery_words").is_none());
        let token = token.unwrap();
        assert!(s.require_unlocked(&token).is_err());
        assert!(s.command(&token, "list_workspaces", json!({})).is_err());
        let status = s
            .command(&token, "unlock_with_pin", json!({"pin":"023459"}))
            .unwrap();
        assert!(status.get("recovery_words").is_none());
        s.require_unlocked(&token).unwrap();
        s.command(&token, "lock_client", json!({"deep":true}))
            .unwrap();
        assert!(s
            .command(
                &token,
                "recover_pin",
                json!({"input":{"pin":"956843","mnemonic_words":valid["words"]}})
            )
            .is_err());
        s.command(
            &token,
            "recover_pin",
            json!({"input":{"pin":"956843","mnemonic_words":words}}),
        )
        .unwrap();
        s.command(&token, "lock_client", json!({"deep":true}))
            .unwrap();
        s.command(&token, "unlock_with_pin", json!({"pin":"956843"}))
            .unwrap();
        assert_eq!(
            s.command(&token, "list_workspaces", json!({})).unwrap()[0]["id"],
            first["default_workspace_id"]
        );
    }

    #[test]
    fn authenticator_only_and_key_plus_authenticator_reject_missing_and_replayed_codes() {
        let tmp = tempdir().unwrap();
        let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
        let h = HeaderMap::new();
        let token = sign_in(&mut s);
        let key = s
            .write(&token, "account/key/create", json!({"password":PASSWORD}))
            .unwrap()["key"]
            .as_str()
            .unwrap()
            .to_string();
        let (secret, uri) = cn_core::new_totp("admin").unwrap();
        let generator = TOTP::from_url(&uri).unwrap();
        let now = now_ms() as u64 / 1000;
        let (factor, backup) = Factor::bind(secret, &generator.generate(now - 30)).unwrap();
        let mut user = s.accounts.by_id(OWNER).unwrap().clone();
        user.factor = Some(factor);
        s.accounts.save(user).unwrap();
        s.write(
            &token,
            "account/login-methods",
            json!({"password":PASSWORD,"methods":["totp"]}),
        )
        .unwrap();
        assert!(s.credentials(&h, "admin", PASSWORD, None).is_err());
        assert!(s
            .credentials(&h, "admin", "", Some(backup[0].clone()))
            .is_err());
        let code = generator.generate(now);
        let session = s
            .credentials(&h, "admin", "", Some(code.clone()))
            .unwrap()
            .0
            .unwrap();
        s.write(
            &session,
            "account/login-methods",
            json!({"password":PASSWORD,"methods":["key","totp"]}),
        )
        .unwrap();
        let pair = |code: String| Login {
            username: "admin".into(),
            code: Some(code),
            ..key_input(&key)
        };
        assert!(s.authenticate(&h, pair(code)).is_err());
        let next = generator.generate(now + 30);
        let (cookie, step) = s.credentials(&h, "admin", "", Some(next.clone())).unwrap();
        assert!(cookie.is_none());
        assert_eq!(step["next_method"], "key");
        assert!(s.authenticate(&h, pair(next)).is_err());
        assert!(s
            .verify(
                &h,
                Verify {
                    challenge: step["challenge"].as_str().unwrap().into(),
                    key: Some(key.clone()),
                    ..Default::default()
                }
            )
            .unwrap()
            .0
            .is_some());
        let (cookie, step) = s.login(&h, key_input(&key)).unwrap();
        assert!(cookie.is_none());
        assert_eq!(step["next_method"], "totp");
        for _ in 0..2 {
            assert!(matches!(
                s.authenticate(&h, pair("bad".into())),
                Err(AppError::InvalidInput(_))
            ));
        }
        assert!(matches!(
            s.authenticate(&h, pair("bad".into())),
            Err(AppError::LockoutCooldown { .. })
        ));
        assert!(matches!(
            s.challenge_words(&h, json!({"username":"admin"})),
            Err(AppError::LockoutCooldown { .. })
        ));
    }

    #[test]
    fn authenticator_can_precede_password_or_follow_key_but_backup_requires_password() {
        let tmp = tempdir().unwrap();
        let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
        let h = HeaderMap::new();
        let token = sign_in(&mut s);
        let key = s
            .write(&token, "account/key/create", json!({"password":PASSWORD}))
            .unwrap();
        let (secret, uri) = cn_core::new_totp("admin").unwrap();
        let generator = TOTP::from_url(&uri).unwrap();
        let now = now_ms() as u64 / 1000;
        let (factor, backup) = Factor::bind(secret, &generator.generate(now - 30)).unwrap();
        let mut user = s.accounts.by_id(OWNER).unwrap().clone();
        user.factor = Some(factor);
        s.accounts.save(user).unwrap();
        assert!(s
            .credentials(&h, "admin", "", Some(backup[0].clone()))
            .is_err());
        let (cookie, step) = s
            .credentials(&h, "admin", "", Some(generator.generate(now)))
            .unwrap();
        assert!(cookie.is_none());
        assert_eq!(step["next_method"], "password");
        assert!(s
            .verify(
                &h,
                Verify {
                    challenge: step["challenge"].as_str().unwrap().into(),
                    password: PASSWORD.into(),
                    ..Default::default()
                }
            )
            .unwrap()
            .0
            .is_some());
        s.write(
            &token,
            "account/login-methods",
            json!({"password":PASSWORD,"methods":["totp","key"]}),
        )
        .unwrap();
        let (cookie, step) = s
            .login(&h, key_input(key["key"].as_str().unwrap()))
            .unwrap();
        assert!(cookie.is_none());
        assert_eq!(step["next_method"], "totp");
        let check = |code| Verify {
            challenge: step["challenge"].as_str().unwrap().into(),
            code,
            ..Default::default()
        };
        assert!(s.verify(&h, check(backup[0].clone())).is_err());
        assert!(s
            .verify(&h, check(generator.generate(now + 30)))
            .unwrap()
            .0
            .is_some());
    }

    #[test]
    fn admin_rename_and_password_confirmed_delete_preserve_isolation() {
        let tmp = tempdir().unwrap();
        let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
        let admin = sign_in(&mut s);
        s.accounts.create("before", PASSWORD, 0).unwrap();
        let id = s.accounts.by_name("before").unwrap().id.clone();
        let other = s.issue(&HeaderMap::new(), &id).unwrap().0.unwrap();
        let dir = tmp.path().join("users").join(&id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("marker"), b"data").unwrap();
        let delete = json!({"id":id,"password":PASSWORD});
        assert!(s
            .write(&other, "admin/users/delete", delete.clone())
            .is_err());
        assert!(s
            .write(
                &admin,
                "admin/users/delete",
                json!({"id":OWNER,"password":PASSWORD})
            )
            .is_err());
        s.write(
            &admin,
            "admin/users/update",
            json!({"id":id,"username":"after"}),
        )
        .unwrap();
        assert!(!s.sessions.contains_key(&other));
        assert_eq!(s.accounts.by_name("after").unwrap().id, id);
        assert!(s.accounts.by_name("before").is_none());
        assert!(s
            .write(
                &admin,
                "admin/users/delete",
                json!({"id":id,"password":"wrong"})
            )
            .is_err());
        assert!(dir.join("marker").exists());
        let other = s.issue(&HeaderMap::new(), &id).unwrap().0.unwrap();
        s.write(&admin, "admin/users/delete", delete).unwrap();
        assert!(!dir.exists());
        assert!(!s.sessions.contains_key(&other));
        drop(s);
        let mut s = Server::open(tmp.path(), KEY, None, true).unwrap();
        assert!(s.accounts.by_id(&id).is_err());
        sign_in(&mut s);
    }

    #[test]
    fn biometric_enrollment_login_pin_unlock_and_revocation() {
        let tmp = tempdir().unwrap();
        let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
        let h = HeaderMap::new();
        let admin = sign_in(&mut s);
        // 初始化 PIN 安全以生成服务端登录解封信封
        s.command(&admin, "init_pin_security", json!({"input":{"pin":"135791"}}))
            .unwrap();

        // 开启双因素登录（密码 + 登录密钥），验证生物认证仍可一步直达
        let key_resp = s
            .write(&admin, "account/key/create", json!({"password": PASSWORD}))
            .unwrap();
        assert!(key_resp["key"].as_str().is_some());
        s.write(
            &admin,
            "account/login-methods",
            json!({"password": PASSWORD, "methods": ["password", "key"]}),
        )
        .unwrap();

        // 绑定生物认证设备（仅登录后解锁态可绑定）
        let enrolled = s
            .write(
                &admin,
                "account/biometric/register",
                json!({"name": "MacBook Pro", "platform": "macos"}),
            )
            .unwrap();
        let device_id = enrolled["id"].as_str().unwrap().to_owned();
        let secret: [u8; 32] = hex::decode(enrolled["secret"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let list = s.read(&admin, "account/biometric").unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert!(list[0].get("secret").is_none());

        // 退出登录后通过生物认证一步重新登录（无需密码/密钥/验证码）
        s.logout(&admin);
        let challenge_resp = s
            .start_biometric_login(&h, json!({"device_id": device_id}))
            .unwrap();
        let challenge = challenge_resp["challenge"].as_str().unwrap().to_owned();
        let user_id = challenge_resp["user_id"].as_str().unwrap().to_owned();
        let sig = hex::encode(biometric_mac(
            &secret, "login", &user_id, &device_id, &challenge,
        ));
        let (bio_token, info) = s
            .login_biometric(
                &h,
                json!({"device_id": device_id, "challenge": challenge, "signature": sig}),
            )
            .unwrap();
        let bio_token = bio_token.unwrap();
        assert_eq!(info["biometric_count"], 1);
        // 登录后应自动打开服务端保险库
        let status = s.command(&bio_token, "get_security_status", json!({})).unwrap();
        assert_eq!(status["lock_state"], "unlocked");

        // 重放同一 challenge 必须被拒绝
        assert!(s
            .login_biometric(
                &h,
                json!({"device_id": device_id, "challenge": challenge, "signature": sig}),
            )
            .is_err());

        // 锁定保险库后，可通过生物认证解除 PIN 锁
        s.command(&bio_token, "lock_client", json!({"deep": true})).unwrap();
        let locked = s.command(&bio_token, "get_security_status", json!({})).unwrap();
        assert_eq!(locked["lock_state"], "deep_locked");

        let unlock_ch = s
            .start_biometric_unlock(&h, &bio_token, json!({"device_id": device_id}))
            .unwrap();
        let u_challenge = unlock_ch["challenge"].as_str().unwrap().to_owned();
        let u_sig = hex::encode(biometric_mac(
            &secret,
            "unlock",
            &user_id,
            &device_id,
            &u_challenge,
        ));
        let unlocked = s
            .unlock_biometric(
                &h,
                &bio_token,
                json!({"device_id": device_id, "challenge": u_challenge, "signature": u_sig}),
            )
            .unwrap();
        assert_eq!(unlocked["lock_state"], "unlocked");

        // 吊销设备后不能再通过该设备生物认证登录
        let after_revoke = s
            .write(
                &bio_token,
                "account/biometric/revoke",
                json!({"device_id": device_id}),
            )
            .unwrap();
        assert_eq!(after_revoke.as_array().unwrap().len(), 0);
        assert!(s
            .start_biometric_login(&h, json!({"device_id": device_id}))
            .is_err());

        // 重新绑定后修改密码，应自动清空生物认证设备
        let enrolled2 = s
            .write(
                &bio_token,
                "account/biometric/register",
                json!({"name": "iPhone", "platform": "ios"}),
            )
            .unwrap();
        let device2 = enrolled2["id"].as_str().unwrap().to_owned();
        s.write(
            &bio_token,
            "account/password",
            json!({"password": PASSWORD, "new_password": "OwnerLogin-2027!"}),
        )
        .unwrap();
        assert!(s
            .start_biometric_login(&h, json!({"device_id": device2}))
            .is_err());
    }

    #[test]
    fn repeated_logins_from_same_device_merge_into_one_entry_with_history() {
        let tmp = tempdir().unwrap();
        let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
        let mut dev_headers = HeaderMap::new();
        dev_headers.insert("user-agent", "CloudNotes/0.2.0 (android)".parse().unwrap());
        dev_headers.insert("x-cn-real-ip", "192.168.1.50".parse().unwrap());
        dev_headers.insert(
            "x-cloudnotes-device",
            "android_device_0123456789abcdef".parse().unwrap(),
        );

        let first = s
            .credentials(&dev_headers, "admin", PASSWORD, None)
            .unwrap()
            .0
            .unwrap();
        s.command(&first, "init_pin_security", json!({"input":{"pin":"135791"}}))
            .unwrap();

        // 同一设备更换 IP 再次登录，列表仍只保留 1 条设备记录，且历史记录增至 2 条
        dev_headers.insert("x-cn-real-ip", "192.168.1.88".parse().unwrap());
        let second = s
            .credentials(&dev_headers, "admin", PASSWORD, None)
            .unwrap()
            .0
            .unwrap();
        assert!(!s.sessions.contains_key(&first));

        let devices = s.read(&second, "devices").unwrap();
        let list = devices.as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["id"], "android_device_0123456789abcdef");
        assert_eq!(list[0]["online"], true);
        assert_eq!(list[0]["current"], true);
        assert_eq!(list[0]["login_count"], 2);
        let history = list[0]["history"].as_array().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["ip"], "192.168.1.88");
        assert_eq!(history[1]["ip"], "192.168.1.50");
    }
}
