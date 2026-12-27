//! All public sign-in paths use the same IP ban and issue a locked session.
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
        self.audit.check(h)?;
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
        self.audit.check(h)?;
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
            if name.is_empty() {
                key_matches(u)
            } else {
                u.username.to_lowercase() == name || u.email.as_deref() == Some(name.as_str())
            }
        });
        let methods = user.map(User::methods).unwrap_or_default();
        let wants = |v: &str| methods.iter().any(|s| s == v);
        let has_password = !input.password.is_empty();
        let has_code = input.code.as_ref().is_some_and(|v| !v.is_empty());
        // Check the same Argon2 verifier for an unknown username.
        let password_ok = !has_password
            || user
                .unwrap_or(self.accounts.by_id(OWNER)?)
                .check(&input.password)
                .is_ok();
        let valid = user.is_some_and(|u| {
            !u.disabled
                && password_ok
                && wants("password") == has_password
                && wants("key") == key_hash.is_some()
                && (!wants("key") || key_matches(u))
                && (!has_code || wants("totp"))
                && (!wants("totp") || has_code || wants("password"))
        });
        if !valid {
            self.audit
                .failure(h, Kind::Password, user, "账号、密码、密钥或登录方式错误")?;
            return Err(login_error());
        }
        let user = user.unwrap().clone();
        if !wants("totp") {
            self.audit.success(h, Kind::Password)?;
            return self.finish_login(h, &user, "账号登录", false);
        }
        if has_code {
            return self.verify_factor(h, user, input.code.as_deref().unwrap());
        }
        if self.pending.len() >= 512 {
            return Err(invalid("登录请求过多，请稍后重试。"));
        }
        let challenge = random_token::<32>();
        self.pending.insert(
            challenge.clone(),
            Challenge {
                user: user.id,
                issued: Instant::now(),
                ip: ip(h),
            },
        );
        Ok((None, json!({"challenge":challenge})))
    }

    pub fn verify(&mut self, h: &HeaderMap, input: Verify) -> AppResult<SignIn> {
        self.audit.check(h)?;
        let pending = self
            .pending
            .get(&input.challenge)
            .filter(|p| p.issued.elapsed() < CHALLENGE_TTL && p.ip == ip(h))
            .ok_or_else(|| invalid("二次验证已过期，请重新登录。"))?;
        let user = self.accounts.by_id(&pending.user)?.clone();
        let result = self.verify_factor(h, user, &input.code);
        if result.is_ok() || matches!(result, Err(AppError::LockoutCooldown { .. })) {
            self.pending.remove(&input.challenge);
        }
        result
    }

    fn verify_factor(&mut self, h: &HeaderMap, mut user: User, code: &str) -> AppResult<SignIn> {
        let password = user.methods().iter().any(|m| m == "password");
        if user.disabled
            || !user.factor.as_mut().is_some_and(|f| {
                if password {
                    f.consume(code)
                } else {
                    f.consume_totp(code)
                }
                .is_ok()
            })
        {
            self.audit
                .failure(h, Kind::Totp, Some(&user), "Authenticator 验证失败")?;
            return Err(login_error());
        }
        self.accounts.save(user.clone())?;
        self.audit.success(h, Kind::Totp)?;
        if password || user.key_hash.is_some() && user.methods().iter().any(|m| m == "key") {
            self.audit.success(h, Kind::Password)?;
        }
        self.finish_login(h, &user, "Authenticator 登录", false)
    }

    fn finish_login(
        &mut self,
        h: &HeaderMap,
        user: &User,
        event: &str,
        recovery: bool,
    ) -> AppResult<SignIn> {
        self.audit.login(h, user, event, recovery)?;
        let (token, mut info) = self.issue(h, &user.id)?;
        if recovery {
            // This session still has to unlock with the PIN. Never clear a
            // temporary-password requirement for other sessions.
            self.sessions
                .get_mut(token.as_ref().unwrap())
                .unwrap()
                .recovered = true;
            info["must_change"] = json!(false);
        }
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
                .failure(h, Kind::Password, user, "恢复词登录失败")?;
            return Err(invalid("用户名、恢复词位置或单词不匹配，请重新获取题目。"));
        }
        let user = user.unwrap().clone();
        self.audit.success(h, Kind::Password)?;
        self.finish_login(h, &user, "使用恢复词登录", true)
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
        assert!(s.login(&h, key_input(key)).is_err());
        assert!(s.credentials(&h, "admin", PASSWORD, None).is_err());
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
        assert!(s.credentials(&h, "admin", "", Some(next.clone())).is_err());
        assert!(s.login(&h, key_input(&key)).is_err());
        s.authenticate(&h, pair(next)).unwrap();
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
}
