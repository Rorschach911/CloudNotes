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
            "account/offline" => {
                let core = self.sessions[token].core.as_ref().ok_or(AppError::NotInitialized)?;
                let security = core.get_security_status();
                if !security.pin_only || security.lock_state != LockState::Unlocked {
                    return Err(AppError::ClientLocked { mode: cn_core::LockMode::Deep });
                }
                let mut workspaces = core.list_workspaces()?;
                for ws in &mut workspaces {
                    ws.local_path.clear();
                }
                Ok(json!({
                    "user": self.info(token)?, "security": security,
                    "factor": *self.accounts.offline_factor(&user.id)?,
                    "workspaces": workspaces, "limit": self.backups.snapshot_limit(),
                }))
            }
            "account/security" => Ok(self.audit.events(Some(user))),
            "admin/logs" => Ok(self.audit.events(None)),
            "admin/security" => Ok(self.audit.policy()),
            "admin/history" => Ok(json!({"limit":self.backups.snapshot_limit()})),
            "admin/smtp" => Ok(self.smtp_info()),
            "account/mcp" => Ok(self.grant_info(&user.id)),
            "account/biometric" => Ok(biometric_devices_json(user)),
            "admin/users" => self
                .accounts
                .users
                .iter()
                .map(|u| self.accounts.info(u))
                .collect::<AppResult<Vec<_>>>()
                .map(Value::Array),
            "devices" | "admin/devices" => {
                let now = now_ms();
                let filter_user = if path == "devices" {
                    Some(user.id.as_str())
                } else {
                    None
                };
                // 将 180 天内的持久化设备记录与当前在线会话按 (user_id, device_id) 归并展示
                let mut merged: std::collections::HashMap<(String, String), Value> =
                    std::collections::HashMap::new();
                for rec in self.devices.list(filter_user, now) {
                    let Ok(owner) = self.accounts.by_id(&rec.user_id) else {
                        continue;
                    };
                    merged.insert(
                        (rec.user_id.clone(), rec.id.clone()),
                        json!({
                            "id": rec.id,
                            "session_id": Value::Null,
                            "current": false,
                            "online": false,
                            "device": rec.device,
                            "username": owner.username,
                            "last_active": rec.last_active,
                            "last_login": rec.last_login,
                            "last_ip": rec.last_ip,
                            "last_method": rec.last_method,
                            "login_count": rec.login_count,
                            "history": rec.history,
                        }),
                    );
                }
                for (key, s) in &self.sessions {
                    if path == "devices" && s.user != user.id {
                        continue;
                    }
                    let username = self.accounts.by_id(&s.user)?.username.clone();
                    let map_key = (s.user.clone(), s.device_id.clone());
                    if let Some(item) = merged.get_mut(&map_key) {
                        let prev_active = item["last_active"].as_i64().unwrap_or(0);
                        item["session_id"] = json!(s.id);
                        item["online"] = json!(true);
                        if key == token {
                            item["current"] = json!(true);
                        }
                        item["device"] = json!(s.device);
                        item["last_active"] = json!(prev_active.max(s.last_active));
                    } else {
                        merged.insert(
                            map_key,
                            json!({
                                "id": s.device_id,
                                "session_id": s.id,
                                "current": key == token,
                                "online": true,
                                "device": s.device,
                                "username": username,
                                "last_active": s.last_active,
                                "last_login": s.last_active,
                                "last_ip": "",
                                "last_method": "",
                                "login_count": 1,
                                "history": [],
                            }),
                        );
                    }
                }
                let mut devices: Vec<Value> = merged.into_values().collect();
                devices.sort_by_key(|v| {
                    (
                        std::cmp::Reverse(v["current"].as_bool().unwrap_or(false)),
                        std::cmp::Reverse(v["online"].as_bool().unwrap_or(false)),
                        std::cmp::Reverse(v["last_active"].as_i64().unwrap_or(0)),
                    )
                });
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

    pub(crate) fn smtp_test_request(
        &mut self,
        h: &HeaderMap,
        token: &str,
        body: &Value,
    ) -> AppResult<mail::Delivery> {
        if !self.ready(token, true) {
            return Err(invalid("无权限。"));
        }
        self.require_unlocked(token)?;
        let user = self.user(token)?.clone();
        let limit = self.limits.entry(user.id.clone()).or_default();
        limit.check()?;
        if let Err(err) = limit.record(user.check(body["password"].as_str().unwrap_or_default())) {
            self.audit.warning(h, &user, "测试发件身份验证失败")?;
            return Err(err);
        }
        let delivery = self.prepare_smtp_test(body)?;
        self.audit.log(h, &user, "请求发送 SMTP 测试邮件", false)?;
        Ok(delivery)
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
                    | "admin/history"
                    | "admin/users/delete"
                    | "admin/smtp"
                    | "account/password"
                    | "account/login-methods"
                    | "account/key/create"
                    | "account/key/expiry"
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
            "account/key/expiry" => "更改了登录密钥的有效期",
            "admin/smtp" => "更改了邮件服务器设置",
            "account/key/revoke" => "撤销了登录密钥",
            "account/totp/confirm" => "绑定了 Authenticator",
            "account/totp/disable" => "解除了 Authenticator",
            "account/mcp/enable" => "启用了 MCP 授权",
            "account/mcp/revoke" => "撤销了 MCP 授权",
            "account/biometric/register" => "绑定了生物认证设备",
            "account/biometric/revoke" => "吊销了生物认证设备",
            "admin/security" => "管理员更改了封禁策略",
            "admin/history" => "管理员更改了文档版本保留数量",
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
                | "account/key/expiry"
                | "account/key/revoke"
                | "admin/users/delete"
                | "admin/smtp"
                | "admin/security"
                | "admin/history"
        ) {
            let limit = self.limits.entry(user.id.clone()).or_default();
            limit.check()?;
            limit.record(user.check(field("password")?))?;
        }
        match path {
            "activity" => (),
            "account/security/read" => self.audit.read(&user)?,
            "admin/security" => return self.audit.update(&body),
            "admin/history" => {
                let limit: u16 = parse(body["limit"].clone())?;
                self.backups.set_snapshot_limit(limit)?;
                return Ok(json!({"limit":limit}));
            }
            "admin/smtp" => return self.save_smtp(&body),
            "account/email/confirm" => return self.confirm_email(token, &body),
            "account/login-methods" => {
                let mut methods: Vec<String> = parse(body["methods"].clone())?;
                methods.sort();
                if !(1..=2).contains(&methods.len())
                    || methods.windows(2).any(|w| w[0] == w[1])
                    || methods.iter().any(|m| match m.as_str() {
                        "password" => false,
                        "key" => !user.key_active(),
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
                user.key_expires_at = key_expiry(&body["expires_at"])?;
                let key = format!("cnk1_{}", random_token::<32>());
                user.key_hash = Some(Sha256::digest(key.as_bytes()).into());
                let mut info = self.save_credentials(token, user)?;
                info["key"] = json!(key);
                return Ok(info);
            }
            "account/key/expiry" => {
                if !user.key_active() {
                    return Err(invalid("密钥不存在或已过期，请重新生成。"));
                }
                user.key_expires_at = key_expiry(
                    body.get("expires_at")
                        .ok_or_else(|| invalid("请指定密钥的有效期。"))?,
                )?;
                return self.save_credentials(token, user);
            }
            "account/key/revoke" => {
                user.login_methods = without(&user, "key")?;
                user.key_hash = None;
                user.key_expires_at = None;
                return self.save_credentials(token, user);
            }
            "admin/users/delete" => {
                let id = field("id")?;
                if self.accounts.by_id(id)?.admin() {
                    return Err(invalid("不能删除超级管理员。"));
                }
                self.grants.revoke(id)?;
                self.revoke_others(id, None);
                self.devices.remove_user(id)?;
                self.accounts.delete(id)?;
            }
            "account/mcp/enable" => return self.enable_mcp(token, body),
            "account/mcp/revoke" => self.grants.revoke(&user.id)?,
            "account/biometric/register" => {
                // 仅允许已登录且保险库已解锁的设备绑定生物认证，每账号最多 16 台设备
                if user.biometric_devices.len() >= 16 {
                    return Err(invalid("已绑定的生物认证设备已达上限（16 台），请先吊销旧设备。"));
                }
                let name = body["name"]
                    .as_str()
                    .unwrap_or("CloudNotes 设备")
                    .trim()
                    .chars()
                    .take(80)
                    .collect::<String>();
                let name = if name.is_empty() {
                    "CloudNotes 设备".into()
                } else {
                    name
                };
                let platform = body["platform"].as_str().unwrap_or("unknown").trim();
                if !matches!(platform, "macos" | "ios" | "android" | "windows" | "linux") {
                    return Err(invalid("不支持的设备平台类型。"));
                }
                let id = random_token::<16>();
                let secret = cn_crypto::generate_random_key_32();
                let created_at = now_ms();
                let secret_hex = Zeroizing::new(hex::encode(&*secret));
                user.biometric_devices.push(BiometricDevice {
                    id: id.clone(),
                    name: name.clone(),
                    platform: platform.into(),
                    secret: *secret,
                    created_at,
                    last_used_at: None,
                });
                self.accounts.save(user)?;
                return Ok(json!({
                    "id": id,
                    "name": name,
                    "platform": platform,
                    "created_at": created_at,
                    "secret": &*secret_hex,
                }));
            }
            "account/biometric/revoke" => {
                let all = body["all"].as_bool().unwrap_or(false);
                if all {
                    user.biometric_devices.clear();
                    self.biometric_challenges.retain(|_, c| c.user != user.id);
                } else {
                    let device_id = field("device_id")?;
                    let before = user.biometric_devices.len();
                    user.biometric_devices.retain(|d| d.id != device_id);
                    if user.biometric_devices.len() == before {
                        return Err(invalid("未找到对应的生物认证设备。"));
                    }
                    self.biometric_challenges
                        .retain(|_, c| !(c.user == user.id && c.device_id == device_id));
                }
                let devices = biometric_devices_json(&user);
                self.accounts.save(user)?;
                return Ok(devices);
            }
            "account/rename" => {
                user.username = field("username")?.trim().into();
                self.accounts.save(user.clone())?;
                self.pending.retain(|_, p| p.user != user.id);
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
                let keys: Vec<String> = self
                    .sessions
                    .iter()
                    .filter(|(_, s)| {
                        (s.id == id || s.device_id == id)
                            && (path == "admin/devices/revoke" || s.user == user.id)
                    })
                    .map(|(k, _)| k.clone())
                    .collect();
                if keys.is_empty() {
                    return Err(invalid("设备已离线。"));
                }
                for key in keys {
                    self.sessions.remove(&key);
                }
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
                    target.disabled = disabled;
                    if disabled {
                        target.biometric_devices.clear();
                    }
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
                    target.login_envelope = None;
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

fn biometric_devices_json(user: &User) -> Value {
    let items: Vec<Value> = user
        .biometric_devices
        .iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "platform": d.platform,
                "created_at": d.created_at,
                "last_used_at": d.last_used_at,
            })
        })
        .collect();
    Value::Array(items)
}

fn without(user: &User, method: &str) -> AppResult<Vec<String>> {
    let mut methods = user.methods();
    methods.retain(|m| m != method);
    if methods.is_empty() || (methods.iter().any(|m| m == "key") && !user.key_active()) {
        return Err(invalid("请先启用另一种登录方式。"));
    }
    Ok(methods)
}

fn key_expiry(value: &Value) -> AppResult<Option<i64>> {
    if value.is_null() {
        return Ok(None);
    }
    // Accept integer Unix milliseconds within the calendar range a client can display.
    value
        .as_i64()
        .filter(|t| *t > now_ms() && *t <= 253_402_300_799_999)
        .map(Some)
        .ok_or_else(|| invalid("请选择未来的到期时间或永久有效。"))
}
