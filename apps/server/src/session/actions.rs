//! HTTP requires an unlocked vault for management operations.
//! Server administrators manage access, never receive a user's vault credentials.
use super::*;
use serde::de::DeserializeOwned;

fn parse<T: DeserializeOwned>(body: Value) -> AppResult<T> {
    serde_json::from_value(body).map_err(|_| invalid("请求参数不正确。"))
}
#[derive(Deserialize)]
struct Create {
    username: String,
    password: String,
    quota_mb: u64,
}
#[derive(Deserialize)]
struct Update {
    id: String,
    username: Option<String>,
    disabled: Option<bool>,
    quota_mb: Option<u64>,
    password: Option<String>,
    reset_totp: Option<bool>,
}

impl Server {
    fn info(&self, token: &str) -> AppResult<Value> {
        let mut info = self.accounts.info(self.user(token)?)?;
        if self.sessions[token].recovered {
            info["must_change"] = json!(false);
        }
        info["session_id"] = json!(self.sessions[token].id);
        Ok(info)
    }

    pub fn read(&self, token: &str, path: &str) -> AppResult<Value> {
        let user = self.user(token)?;
        if path == "session" {
            return self.info(token);
        }
        if !self.ready(token, path.starts_with("admin/")) {
            return Err(invalid("无权限。"));
        }
        match path {
            "account/security" => Ok(self.audit.events(Some(user))),
            "admin/logs" => Ok(self.audit.events(None)),
            "admin/security" => Ok(self.audit.policy()),
            "account/mcp" => Ok(self.grant_info(&user.id)),
            "admin/users" => self
                .accounts
                .users
                .iter()
                .map(|u| self.accounts.info(u))
                .collect::<AppResult<Vec<_>>>()
                .map(Value::Array),
            "devices" | "admin/devices" => {
                let mut devices = vec![];
                for (key, s) in &self.sessions {
                    if path == "devices" && s.user != user.id {
                        continue;
                    }
                    devices.push(json!({"id":s.id,"current":key==token,"device":s.device,"last_active":s.last_active,
                        "username":self.accounts.by_id(&s.user)?.username}));
                }
                devices.sort_by_key(|v| std::cmp::Reverse(v["last_active"].as_i64()));
                Ok(Value::Array(devices))
            }
            "admin/backups" => Ok(serde_json::to_value(self.backups.status()?)?),
            _ => Err(AppError::NotFound(path.into())),
        }
    }

    #[cfg(test)]
    pub fn write(&mut self, token: &str, path: &str, body: Value) -> AppResult<Value> {
        self.write_request(&HeaderMap::new(), token, path, body)
    }

    pub fn require_unlocked(&mut self, token: &str) -> AppResult<()> {
        let status = self.core(token, false)?.get_security_status();
        if !status.pin_only || status.lock_state != LockState::Unlocked {
            return Err(AppError::ClientLocked {
                mode: cn_core::LockMode::Deep,
            });
        }
        Ok(())
    }

    pub fn write_request(
        &mut self,
        h: &HeaderMap,
        token: &str,
        path: &str,
        body: Value,
    ) -> AppResult<Value> {
        let actor = self.user(token)?.clone();
        let is_admin = path.starts_with("admin/");
        let target = if is_admin && actor.admin() && path.starts_with("admin/users/") {
            body["id"]
                .as_str()
                .and_then(|id| self.accounts.by_id(id).ok())
                .cloned()
        } else {
            None
        };
        let result = self.apply_action(token, path, body);
        if result.is_err()
            && matches!(
                path,
                "admin/security"
                    | "admin/users/delete"
                    | "account/password"
                    | "account/login-methods"
                    | "account/key/create"
                    | "account/key/revoke"
            )
        {
            self.audit.warning(h, &actor, "敏感账号操作未通过验证")?;
        }
        let result = result?;
        let event = match path {
            "account/rename" => "修改了用户名",
            "account/password" => "修改了登录密码",
            "account/email/confirm" => "验证并绑定了邮箱",
            "account/login-methods" => "更改了登录方式",
            "account/key/create" => "创建或替换了登录密钥",
            "account/key/revoke" => "撤销了登录密钥",
            "account/totp/confirm" => "绑定了 Authenticator",
            "account/totp/disable" => "解除了 Authenticator",
            "account/mcp/enable" => "启用了 MCP 授权",
            "account/mcp/revoke" => "撤销了 MCP 授权",
            "admin/security" => "管理员更改了封禁策略",
            "admin/users/create" => "管理员创建了用户",
            "admin/users/update" => "管理员修改了账号设置",
            "admin/users/delete" => "管理员删除了用户",
            "admin/devices/revoke" | "devices/revoke" => "撤销了设备会话",
            _ => return Ok(result),
        };
        self.audit.log(h, &actor, event, true)?;
        if let Some(target) = target {
            self.audit.log(h, &target, event, true)?;
        }
        Ok(result)
    }

    fn save_credentials(&mut self, token: &str, user: User) -> AppResult<Value> {
        self.grants.revoke(&user.id)?;
        self.accounts.save(user.clone())?;
        self.revoke_others(&user.id, Some(token));
        self.info(token)
    }

    fn apply_action(&mut self, token: &str, path: &str, body: Value) -> AppResult<Value> {
        let mut user = self.user(token)?.clone();
        if path != "account/password" && !self.ready(token, path.starts_with("admin/")) {
            return Err(invalid("无权限或需先修改初始密码。"));
        }
        let session = self.sessions.get_mut(token).unwrap();
        session.touch();
        let field = |name: &str| {
            body.get(name)
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("请求参数不正确。"))
        };
        if matches!(
            path,
            "account/rename"
                | "account/password"
                | "account/totp/start"
                | "account/totp/disable"
                | "account/login-methods"
                | "account/key/create"
                | "account/key/revoke"
                | "admin/users/delete"
                | "admin/security"
        ) {
            let limit = self.limits.entry(user.id.clone()).or_default();
            limit.check()?;
            limit.record(user.check(field("password")?))?;
        }
        match path {
            "activity" => (),
            "account/security/read" => self.audit.read(&user)?,
            "admin/security" => return self.audit.update(&body),
            "account/email/confirm" => return self.confirm_email(token, &body),
            "account/login-methods" => {
                let mut methods: Vec<String> = parse(body["methods"].clone())?;
                methods.sort();
                if !(1..=2).contains(&methods.len())
                    || methods.windows(2).any(|w| w[0] == w[1])
                    || methods.iter().any(|m| match m.as_str() {
                        "password" => false,
                        "key" => user.key_hash.is_none(),
                        "totp" => user.factor.is_none(),
                        _ => true,
                    })
                {
                    return Err(invalid("请选择一或两种不同且已配置的登录方式。"));
                }
                user.login_methods = methods;
                return self.save_credentials(token, user);
            }
            "account/key/create" => {
                use sha2::{Digest, Sha256};
                let key = format!("cnk1_{}", random_token::<32>());
                user.key_hash = Some(Sha256::digest(key.as_bytes()).into());
                let mut info = self.save_credentials(token, user)?;
                info["key"] = json!(key);
                return Ok(info);
            }
            "account/key/revoke" => {
                user.login_methods = without(&user, "key")?;
                user.key_hash = None;
                return self.save_credentials(token, user);
            }
            "admin/users/delete" => {
                let id = field("id")?;
                if self.accounts.by_id(id)?.admin() {
                    return Err(invalid("不能删除超级管理员。"));
                }
                self.grants.revoke(id)?;
                self.revoke_others(id, None);
                self.accounts.delete(id)?;
            }
            "account/mcp/enable" => return self.enable_mcp(token, body),
            "account/mcp/revoke" => self.grants.revoke(&user.id)?,
            "account/rename" => {
                user.username = field("username")?.trim().into();
                self.accounts.save(user)?;
                return self.info(token);
            }
            "account/password" => {
                user.change_password(field("new_password")?, false)?;
                self.grants.revoke(&user.id)?;
                self.accounts.save(user.clone())?;
                self.revoke_others(&user.id, Some(token));
                return self.info(token);
            }
            "account/totp/start" => {
                if user.factor.is_some() {
                    return Err(invalid("请先解除现有绑定。"));
                }
                let (secret, uri) = cn_core::new_totp(&user.username)?;
                session.binding = Some((Instant::now(), Zeroizing::new(secret.clone())));
                return Ok(json!({"secret":secret,"uri":uri}));
            }
            "account/totp/confirm" => {
                let (_, secret) = session
                    .binding
                    .as_ref()
                    .filter(|(since, _)| {
                        since.elapsed() < Duration::from_secs(300) && user.factor.is_none()
                    })
                    .ok_or_else(|| invalid("绑定已失效，请重新开始。"))?;
                let limit = self.limits.entry(format!("otp:{}", user.id)).or_default();
                limit.check()?;
                let (factor, codes) =
                    limit.record(Factor::bind(secret.to_string(), field("code")?))?;
                user.login_methods = user.methods();
                if user.login_methods == ["password"] {
                    user.login_methods.push("totp".into());
                }
                user.factor = Some(factor);
                self.grants.revoke(&user.id)?;
                self.accounts.save(user.clone())?;
                self.revoke_others(&user.id, Some(token));
                let mut info = self.info(token)?;
                info["recovery_codes"] = json!(codes);
                return Ok(info);
            }
            "account/totp/disable" => {
                let factor = user.factor.as_mut().ok_or_else(|| invalid("尚未绑定。"))?;
                let limit = self.limits.entry(format!("otp:{}", user.id)).or_default();
                limit.check()?;
                limit.record(factor.consume(field("code")?))?;
                user.login_methods = without(&user, "totp")?;
                user.factor = None;
                return self.save_credentials(token, user);
            }
            "devices/revoke" | "admin/devices/revoke" => {
                let id = field("id")?;
                let key = self
                    .sessions
                    .iter()
                    .find(|(_, s)| {
                        s.id == id && (path == "admin/devices/revoke" || s.user == user.id)
                    })
                    .map(|(k, _)| k.clone())
                    .ok_or_else(|| invalid("设备已离线。"))?;
                self.sessions.remove(&key);
            }
            "admin/users/create" => {
                let req: Create = parse(body)?;
                self.accounts
                    .create(&req.username, &req.password, req.quota_mb)?;
            }
            "admin/users/update" => {
                let req: Update = parse(body)?;
                let mut target = self.accounts.by_id(&req.id)?.clone();
                if target.admin() {
                    return Err(invalid("请从个人设置管理管理员账号。"));
                }
                if let Some(quota) = req.quota_mb {
                    target.set_quota(quota)?
                }
                if let Some(disabled) = req.disabled {
                    target.disabled = disabled
                }
                let reset = req.reset_totp.unwrap_or(false);
                let revoke =
                    target.disabled || req.password.is_some() || reset || req.username.is_some();
                if let Some(name) = req.username {
                    target.username = name.trim().into();
                }
                if let Some(password) = req.password {
                    target.change_password(&password, true)?
                }
                if reset {
                    target.login_methods =
                        without(&target, "totp").unwrap_or_else(|_| vec!["password".into()]);
                    target.factor = None
                }
                if revoke {
                    self.grants.revoke(&req.id)?;
                }
                self.accounts.save(target)?;
                if revoke {
                    self.revoke_others(&req.id, None)
                }
            }
            "admin/backups/configure" => {
                return Ok(serde_json::to_value(self.backups.configure(parse(body)?)?)?)
            }
            "admin/backups/create" => return Ok(serde_json::to_value(self.backups.create()?)?),
            _ => return Err(AppError::NotFound(path.into())),
        }
        Ok(json!({}))
    }
}

fn without(user: &User, method: &str) -> AppResult<Vec<String>> {
    let mut methods = user.methods();
    methods.retain(|m| m != method);
    if methods.is_empty() {
        return Err(invalid("请先启用另一种登录方式。"));
    }
    Ok(methods)
}
