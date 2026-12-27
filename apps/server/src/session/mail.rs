//! Validate under the session lock, release it for SMTP, then commit only if
//! the original account and (for binding) session still match.
use super::*;
use lettre::{
    message::header::ContentType, transport::smtp::authentication::Credentials, Address,
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use rand::{rngs::OsRng, Rng};
use sha2::{Digest, Sha256};
use std::env;
use subtle::ConstantTimeEq;

const RESEND: Duration = Duration::from_secs(60);
const MAIL_TIMEOUT: Duration = Duration::from_secs(20);
const CODE_TTL: Duration = Duration::from_secs(10 * 60);
const PASSWORD_TTL_MS: i64 = 15 * 60 * 1000;

#[derive(Default)]
pub(super) struct MailState {
    sent: HashMap<String, Instant>,
    bindings: HashMap<String, MailCode>,
    resets: HashMap<String, MailCode>,
}

struct MailCode {
    challenge: String,
    email: Address,
    code_hash: [u8; 32],
    version: [u8; 32],
    issued: Instant,
    attempts: u8,
}

impl MailState {
    pub(super) fn expire(&mut self) {
        self.sent.retain(|_, t| t.elapsed() < RESEND);
        self.bindings.retain(|_, b| b.issued.elapsed() < CODE_TTL);
        self.resets.retain(|_, b| b.issued.elapsed() < CODE_TTL);
    }

    fn reserve(&mut self, user: &str, email: &Address) -> AppResult<()> {
        let keys = [format!("user:{user}"), format!("address:{email}")];
        for key in &keys {
            if let Some(elapsed) = self.sent.get(key).map(Instant::elapsed) {
                if elapsed < RESEND {
                    return Err(invalid(&format!(
                        "验证码请求过于频繁，请在 {} 秒后再试。",
                        RESEND.as_secs() - elapsed.as_secs()
                    )));
                }
            }
        }
        let now = Instant::now();
        for key in keys {
            self.sent.insert(key, now);
        }
        Ok(())
    }
}

fn consume(
    codes: &mut HashMap<String, MailCode>,
    user: &User,
    challenge: &str,
    email: &Address,
    answer: &str,
) -> AppResult<bool> {
    let Some(code) = codes.get_mut(&user.id) else {
        return Ok(false);
    };
    if code.challenge != challenge
        || code.issued.elapsed() >= CODE_TTL
        || code.version != version(user)?
    {
        return Ok(false);
    }
    let verified =
        code.email == *email && bool::from(code.code_hash.ct_eq(&Sha256::digest(answer.trim())));
    code.attempts += 1;
    if verified || code.attempts >= 5 {
        codes.remove(&user.id);
    }
    Ok(verified)
}

fn field<'a>(body: &'a Value, key: &str) -> &'a str {
    body[key].as_str().unwrap_or_default()
}

fn address(email: &str) -> AppResult<Address> {
    let email = email.trim().to_lowercase();
    if email.len() > 254 || email.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(invalid("请填写有效的邮箱地址。"));
    }
    email.parse().map_err(|_| invalid("请填写有效的邮箱地址。"))
}

fn version(user: &User) -> AppResult<[u8; 32]> {
    let bytes = Zeroizing::new(serde_json::to_vec(user)?);
    Ok(Sha256::digest(&*bytes).into())
}

impl Server {
    pub(crate) fn prepare_email(&mut self, token: &str, body: &Value) -> AppResult<Delivery> {
        if !self.ready(token, false) {
            return Err(invalid("请先登录并修改初始密码。"));
        }
        let user = self.user(token)?.clone();
        let limit = self.limits.entry(user.id.clone()).or_default();
        limit.check()?;
        limit.record(user.check(field(body, "password")))?;
        let email = address(field(body, "email"))?;
        if self
            .accounts
            .users
            .iter()
            .any(|u| u.email.as_deref() == Some(email.as_ref()))
        {
            return Err(invalid("该邮箱已绑定。"));
        }
        self.mail.reserve(&user.id, &email)?;
        self.mail.bindings.remove(&user.id);
        let session = self.sessions.get_mut(token).unwrap();
        session.touch();
        Ok(Delivery {
            version: version(&user)?,
            user: user.id,
            email,
            issued: Instant::now(),
            purpose: Purpose::Bind {
                session_id: session.id.clone(),
            },
            secret: Zeroizing::new(format!("{:06}", OsRng.gen_range(0..1_000_000u32))),
        })
    }

    pub(super) fn confirm_email(&mut self, token: &str, body: &Value) -> AppResult<Value> {
        let mut user = self.user(token)?.clone();
        let failed = || invalid("邮箱或验证码不匹配，或验证码已失效。");
        let email = address(field(body, "email"))?;
        if !consume(
            &mut self.mail.bindings,
            &user,
            &self.sessions[token].id,
            &email,
            field(body, "code"),
        )? {
            return Err(failed());
        }
        user.email = Some(email.to_string());
        self.accounts.save(user.clone())?;
        self.mail.resets.remove(&user.id);
        self.revoke_others(&user.id, Some(token));
        self.read(token, "session")
    }

    fn reset_user(&self, body: &Value) -> Option<(User, Address)> {
        let username = field(body, "username").trim().to_lowercase();
        let user = self
            .accounts
            .by_name(&username)
            .filter(|u| !u.disabled && u.username.to_lowercase() == username)
            .cloned()?;
        let email = address(user.email.as_deref()?).ok()?;
        Some((user, email))
    }

    // The caller records None as an IP failure in both steps.
    pub(crate) fn prepare_reset(&mut self, body: &Value) -> AppResult<Option<Delivery>> {
        let Some((mut user, email)) = self.reset_user(body) else {
            return Ok(None);
        };
        let totp = match field(body, "method") {
            "email" if address(field(body, "email")).as_ref().ok() == Some(&email) => false,
            "totp" => {
                let code = field(body, "code").trim();
                if !user
                    .factor
                    .as_mut()
                    .is_some_and(|f| f.consume_totp(code).is_ok())
                {
                    return Ok(None);
                }
                true
            }
            _ => return Ok(None),
        };
        self.mail.reserve(&user.id, &email)?;
        // A concurrent sign-in cannot reuse this TOTP, even if SMTP later fails.
        if totp {
            self.accounts.save(user.clone())?;
        }
        self.mail.resets.remove(&user.id);
        Ok(Some(Delivery {
            version: version(&user)?,
            user: user.id,
            email,
            issued: Instant::now(),
            purpose: Purpose::ResetCode,
            secret: Zeroizing::new(format!("{:04}", OsRng.gen_range(0..10_000u32))),
        }))
    }

    pub(crate) fn prepare_reset_finish(&mut self, body: &Value) -> AppResult<Option<Delivery>> {
        let Some((user, email)) = self.reset_user(body) else {
            return Ok(None);
        };
        if !consume(
            &mut self.mail.resets,
            &user,
            field(body, "challenge"),
            &email,
            field(body, "answer"),
        )? {
            return Ok(None);
        }
        Ok(Some(Delivery {
            version: version(&user)?,
            user: user.id,
            email,
            issued: Instant::now(),
            purpose: Purpose::Reset,
            secret: Zeroizing::new(format!("Aa1!{}", random_token::<16>())),
        }))
    }
}

enum Purpose {
    Bind { session_id: String },
    ResetCode,
    Reset,
}

pub(crate) struct Delivery {
    user: String,
    email: Address,
    purpose: Purpose,
    secret: Zeroizing<String>,
    version: [u8; 32],
    issued: Instant,
}

fn smtp() -> AppResult<(AsyncSmtpTransport<Tokio1Executor>, Address)> {
    let config = || invalid("邮件服务未配置或配置无效，请联系管理员。");
    let get = |key: &str| env::var(format!("CLOUDNOTES_SMTP_{key}")).unwrap_or_default();
    let host = get("HOST");
    let host = host.trim();
    if host.is_empty() {
        return Err(config());
    }
    let from = get("FROM")
        .trim()
        .parse::<Address>()
        .map_err(|_| config())?;
    let mut builder = match get("TLS").as_str() {
        "" | "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host),
        "tls" => AsyncSmtpTransport::<Tokio1Executor>::relay(host),
        _ => return Err(config()),
    }
    .map_err(|_| config())?;
    let port = get("PORT");
    if !port.is_empty() {
        builder = builder.port(
            port.parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(config)?,
        );
    }
    let username = get("USERNAME");
    if !username.is_empty() {
        let password = crate::secret("CLOUDNOTES_SMTP_PASSWORD").map_err(|_| config())?;
        let password = password.trim_end_matches(['\r', '\n']);
        if password.is_empty() {
            return Err(config());
        }
        builder = builder.credentials(Credentials::new(username, password.to_owned()));
    } else if !get("PASSWORD").is_empty() || env::var_os("CLOUDNOTES_SMTP_PASSWORD_FILE").is_some()
    {
        return Err(config());
    }
    Ok((builder.timeout(Some(MAIL_TIMEOUT)).build(), from))
}

fn delivery_failed() -> AppError {
    invalid("邮件发送失败，请稍后再试或联系管理员。")
}

impl Delivery {
    pub(crate) async fn deliver(self, state: Shared) -> AppResult<Value> {
        let (transport, from) = tokio::task::spawn_blocking(smtp)
            .await
            .map_err(|_| delivery_failed())??;
        self.deliver_with(state, &transport, from).await
    }

    async fn deliver_with(
        self,
        state: Shared,
        transport: &(impl AsyncTransport + Sync),
        from: Address,
    ) -> AppResult<Value> {
        let (subject, body) = match self.purpose {
            Purpose::Bind { .. } => (
                "CloudNotes 邮箱绑定验证码",
                format!("您的邮箱绑定验证码为 {}，10 分钟内有效。请勿转发。\r\n若未申请绑定，请忽略此邮件。", *self.secret),
            ),
            Purpose::ResetCode => (
                "CloudNotes 找回密码验证码",
                format!("您的找回密码验证码为 {}，10 分钟内有效。请勿转发。\r\n若未申请重置，请忽略此邮件。", *self.secret),
            ),
            Purpose::Reset => (
                "CloudNotes 临时密码",
                format!(
                    "您的临时密码为 {}，15 分钟内有效。\r\n\
                     请按原有登录方式登录，在修改密码时将临时密码填入当前密码栏。\r\n\
                     若未申请重置，请联系管理员。", *self.secret
                ),
            ),
        };
        let mail = Message::builder()
            .from(from.into())
            .to(self.email.clone().into())
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(body)
            .map_err(|_| delivery_failed())?;
        tokio::time::timeout(MAIL_TIMEOUT, transport.send(mail))
            .await
            .map_err(|_| delivery_failed())?
            .map_err(|_| delivery_failed())?;
        let mut server = state.lock_owned().await;
        tokio::task::spawn_blocking(move || self.complete(&mut server))
            .await
            .map_err(|_| delivery_failed())?
    }

    fn complete(self, server: &mut Server) -> AppResult<Value> {
        let stale = || invalid("账号信息已变更或请求已过期，请重新申请。");
        let mut user = server.accounts.by_id(&self.user)?.clone();
        if self.issued.elapsed() >= RESEND || version(&user)? != self.version {
            return Err(stale());
        }
        let code = |challenge| MailCode {
            challenge,
            email: self.email,
            version: self.version,
            code_hash: Sha256::digest(self.secret.as_bytes()).into(),
            issued: Instant::now(),
            attempts: 0,
        };
        match self.purpose {
            Purpose::Bind { session_id } => {
                if !server.sessions.values().any(|s| {
                    s.id == session_id && s.user == user.id && s.issued.elapsed() < LIFETIME
                }) {
                    return Err(stale());
                }
                server.mail.bindings.insert(user.id, code(session_id));
            }
            Purpose::ResetCode => {
                let challenge = random_token::<32>();
                server.mail.resets.insert(user.id, code(challenge.clone()));
                return Ok(json!({"challenge":challenge}));
            }
            Purpose::Reset => {
                user.change_password(&self.secret, true)?;
                user.password_expires_at = Some(now_ms() + PASSWORD_TTL_MS);
                server.grants.revoke(&user.id)?;
                server.accounts.save(user)?;
                server.revoke_others(&self.user, None);
                server.mail.bindings.remove(&self.user);
            }
        }
        Ok(json!({}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lettre::transport::stub::AsyncStubTransport;
    use tempfile::{tempdir, TempDir};
    use totp_rs::TOTP;

    const PASSWORD: &str = "Example-Pass-42";
    const EMAIL: &str = "owner@example.test";

    fn setup(bound: bool) -> (TempDir, Server) {
        let tmp = tempdir().unwrap();
        let mut server = Server::open(tmp.path(), [53; 32], Some(PASSWORD), true).unwrap();
        if bound {
            let mut user = server.accounts.by_id(OWNER).unwrap().clone();
            user.email = Some(EMAIL.into());
            server.accounts.save(user).unwrap();
        }
        (tmp, server)
    }

    fn login(server: &mut Server) -> String {
        server.issue(&HeaderMap::new(), OWNER).unwrap().0.unwrap()
    }

    fn start() -> Value {
        json!({"username":"admin","method":"email","email":EMAIL})
    }

    fn challenge(server: &mut Server) -> Value {
        server.mail.sent.clear();
        let delivery = server.prepare_reset(&start()).unwrap().unwrap();
        let answer = delivery.secret.to_string();
        let response = delivery.complete(server).unwrap();
        json!({"username":"admin","challenge":response["challenge"],"answer":answer})
    }

    async fn send(state: &Shared, item: Delivery, relay: &AsyncStubTransport) -> AppResult<Value> {
        item.deliver_with(
            state.clone(),
            relay,
            "noreply@example.test".parse().unwrap(),
        )
        .await
    }

    #[tokio::test]
    async fn binding_requires_password_code_recipient_and_same_session() {
        let (_tmp, mut server) = setup(false);
        let first = login(&mut server);
        let second = login(&mut server);
        let body = json!({"email":" Owner@Example.test ", "password":PASSWORD});
        assert!(server.prepare_reset(&start()).unwrap().is_none());
        assert!(server
            .prepare_email(&first, &json!({"email":EMAIL, "password":"wrong"}))
            .is_err());
        assert!(address("owner@example.test\r\nBcc:other@example.test").is_err());
        let delivery = server.prepare_email(&first, &body).unwrap();
        let code = delivery.secret.to_string();
        assert_eq!(code.len(), 6);
        assert!(matches!(
            server.prepare_email(&first, &body),
            Err(AppError::InvalidInput(_))
        ));
        let relay = AsyncStubTransport::new_ok();
        let state = Arc::new(Mutex::new(server));
        assert_eq!(send(&state, delivery, &relay).await.unwrap(), json!({}));
        assert_eq!(relay.messages().await[0].0.to(), &[address(EMAIL).unwrap()]);
        let mut server = state.lock().await;
        assert!(server.user(&first).unwrap().email.is_none());
        let confirm = json!({"email":EMAIL,"code":code});
        assert!(server.confirm_email(&second, &confirm).is_err());
        assert!(server
            .confirm_email(&first, &json!({"email":"other@example.test","code":code}))
            .is_err());
        assert!(server
            .confirm_email(&first, &json!({"email":EMAIL,"code":"wrong"}))
            .is_err());
        let result = server.confirm_email(&first, &confirm).unwrap();
        assert_eq!(result["email"], EMAIL);
        assert!(server.confirm_email(&first, &confirm).is_err());
        assert!(server.user(&second).is_err());
        assert!(server
            .credentials(&HeaderMap::new(), "OWNER@EXAMPLE.TEST", PASSWORD, None)
            .unwrap()
            .0
            .is_some());
    }

    #[tokio::test]
    async fn two_step_reset_is_single_use_expires_and_preserves_login_policy() {
        let (_tmp, mut server) = setup(true);
        let token = login(&mut server);
        let methods = server.user(&token).unwrap().methods();
        for invalid in [
            json!({"username":"admin","method":"email","email":"wrong@example.test"}),
            json!({"username":EMAIL,"method":"email","email":EMAIL}),
            json!({"username":"admin","method":"totp","code":"123456"}),
            json!({"username":"admin","method":"email"}),
        ] {
            assert!(server.prepare_reset(&invalid).unwrap().is_none());
        }
        let delivery = server.prepare_reset(&start()).unwrap().unwrap();
        let answer = delivery.secret.to_string();
        assert!(answer.len() == 4 && answer.bytes().all(|b| b.is_ascii_digit()));
        let relay = AsyncStubTransport::new_ok();
        let state = Arc::new(Mutex::new(server));
        let response = send(&state, delivery, &relay).await.unwrap();
        assert_eq!(response.as_object().unwrap().len(), 1);
        let mut server = state.lock().await;
        server.user(&token).unwrap().check(PASSWORD).unwrap();
        let finish = json!({"username":"admin","challenge":response["challenge"],"answer":answer});
        let mut invalid = finish.clone();
        invalid["answer"] = json!("123");
        assert!(server.prepare_reset_finish(&invalid).unwrap().is_none());
        let next = server.prepare_reset_finish(&finish).unwrap().unwrap();
        assert!(server.prepare_reset_finish(&finish).unwrap().is_none());
        let temporary = next.secret.to_string();
        drop(server);
        assert_eq!(send(&state, next, &relay).await.unwrap(), json!({}));
        let messages = relay.messages().await;
        assert_eq!(messages.len(), 2);
        for (envelope, _) in messages {
            assert_eq!(envelope.to(), &[address(EMAIL).unwrap()]);
        }
        let server = state.lock().await;
        assert!(server.user(&token).is_err());
        let mut user = server.accounts.by_id(OWNER).unwrap().clone();
        assert_eq!(methods, user.methods());
        assert!(user.must_change);
        assert!(user.check(PASSWORD).is_err());
        user.check(&temporary).unwrap();
        user.password_expires_at = Some(now_ms() - 1);
        assert!(user.check(&temporary).is_err());
    }

    #[test]
    fn totp_is_consumed_and_reset_mail_always_uses_the_bound_address() {
        let (_tmp, mut server) = setup(true);
        let (secret, uri) = cn_core::new_totp("admin").unwrap();
        let app = TOTP::from_url(uri).unwrap();
        let mut user = server.accounts.by_id(OWNER).unwrap().clone();
        user.factor =
            Some(serde_json::from_value(json!({"secret":secret,"last":0,"recovery":[]})).unwrap());
        user.login_methods = vec!["totp".into()];
        server.accounts.save(user).unwrap();
        let body = json!({"username":"admin","method":"totp","code":app.generate_current().unwrap(),"email":"other@example.test"});
        let delivery = server.prepare_reset(&body).unwrap().unwrap();
        assert_eq!(delivery.email, address(EMAIL).unwrap());
        assert!(server.prepare_reset(&body).unwrap().is_none());
        let answer = delivery.secret.to_string();
        let result = delivery.complete(&mut server).unwrap();
        let finish = json!({"username":"admin","challenge":result["challenge"],"answer":answer});
        let password = server.prepare_reset_finish(&finish).unwrap().unwrap();
        assert_eq!(password.email, address(EMAIL).unwrap());
        let temporary = password.secret.to_string();
        password.complete(&mut server).unwrap();
        assert_eq!(server.accounts.by_id(OWNER).unwrap().methods(), ["totp"]);
        assert!(server
            .credentials(&HeaderMap::new(), "admin", &temporary, None)
            .is_err());
    }

    #[tokio::test]
    async fn failed_delivery_and_concurrent_changes_never_replace_the_password() {
        let (_tmp, mut server) = setup(true);
        let token = login(&mut server);
        let finish = challenge(&mut server);
        let delivery = server.prepare_reset_finish(&finish).unwrap().unwrap();
        let state = Arc::new(Mutex::new(server));
        assert!(send(&state, delivery, &AsyncStubTransport::new_error())
            .await
            .is_err());
        let mut server = state.lock().await;
        server.user(&token).unwrap().check(PASSWORD).unwrap();
        let finish = challenge(&mut server);
        let delivery = server.prepare_reset_finish(&finish).unwrap().unwrap();
        let mut account = server.user(&token).unwrap().clone();
        account.email = Some("new@example.test".to_owned());
        server.accounts.save(account).unwrap();
        assert!(delivery.complete(&mut server).is_err());
        server.user(&token).unwrap().check(PASSWORD).unwrap();
    }

    #[test]
    fn wrong_attempts_time_and_replacement_invalidate_reset_challenges() {
        let (_tmp, mut server) = setup(true);
        let first = challenge(&mut server);
        let mut wrong = first.clone();
        wrong["answer"] = json!("bad");
        for _ in 0..5 {
            assert!(server.prepare_reset_finish(&wrong).unwrap().is_none());
        }
        assert!(server.prepare_reset_finish(&first).unwrap().is_none());
        let second = challenge(&mut server);
        let third = challenge(&mut server);
        assert!(server.prepare_reset_finish(&second).unwrap().is_none());
        server.mail.resets.get_mut(OWNER).unwrap().issued -= CODE_TTL;
        assert!(server.prepare_reset_finish(&third).unwrap().is_none());
        server.mail.expire();
        assert!(server.mail.resets.is_empty());
    }
}
