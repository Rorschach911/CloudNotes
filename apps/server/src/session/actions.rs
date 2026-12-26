//! Account endpoints do not require the user's vault to be unlocked.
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
    disabled: Option<bool>,
    quota_mb: Option<u64>,
    password: Option<String>,
    reset_totp: Option<bool>,
}

impl Server {
    fn info(&self, token: &str) -> AppResult<Value> {
        let mut info = self.accounts.info(self.user(token)?)?;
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

    pub fn write(&mut self, token: &str, path: &str, body: Value) -> AppResult<Value> {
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
            "account/rename" | "account/password" | "account/totp/start" | "account/totp/disable"
        ) {
            let limit = self.limits.entry(user.id.clone()).or_default();
            limit.check()?;
            limit.record(user.check(field("password")?))?;
        }
        match path {
            "activity" => (),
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
                user.factor = Some(factor);
                self.grants.revoke(&user.id)?;
                self.accounts.save(user.clone())?;
                self.revoke_others(&user.id, Some(token));
                return Ok(json!({"recovery_codes":codes}));
            }
            "account/totp/disable" => {
                let factor = user.factor.as_mut().ok_or_else(|| invalid("尚未绑定。"))?;
                let limit = self.limits.entry(format!("otp:{}", user.id)).or_default();
                limit.check()?;
                limit.record(factor.consume(field("code")?))?;
                user.factor = None;
                self.grants.revoke(&user.id)?;
                self.accounts.save(user.clone())?;
                self.revoke_others(&user.id, Some(token));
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
                let revoke = target.disabled || req.password.is_some() || reset;
                if let Some(password) = req.password {
                    target.change_password(&password, true)?
                }
                if reset {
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
