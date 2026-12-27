//! SMTP credentials belong to the installation, outside the account registry
//! and backup allowlist. Only the public connection settings leave this module.
use super::*;
use cn_crypto::{decrypt_aead_packed, encrypt_aead_packed, hkdf_sha256_32, write_bytes_atomic};
use lettre::{transport::smtp::authentication::Credentials, AsyncSmtpTransport, Tokio1Executor};
use serde::Serialize;
use std::{env, fs, net::IpAddr, path::PathBuf};
use zeroize::ZeroizeOnDrop;

const DOMAIN: &[u8] = b"cloudnotes-web-smtp-v1";
const PASSWORD: &str = "CLOUDNOTES_SMTP_PASSWORD";
const PASSWORD_FILE: &str = "CLOUDNOTES_SMTP_PASSWORD_FILE";

#[derive(Serialize, Deserialize)]
struct Settings {
    host: String,
    port: u16,
    tls: String,
    from: String,
    username: String,
}

#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
pub(super) struct Config {
    #[zeroize(skip)]
    settings: Settings,
    smtp_password: String,
}

pub(super) struct Store {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    saved: Option<Arc<Config>>,
}

fn unavailable() -> AppError {
    invalid("邮件服务未配置或配置无效，请联系管理员。")
}

impl Settings {
    fn environment() -> Self {
        let get = |key: &str| env::var(format!("CLOUDNOTES_SMTP_{key}")).unwrap_or_default();
        let mut tls = get("TLS");
        if tls.is_empty() {
            tls = "starttls".into();
        }
        let port = match get("PORT").as_str() {
            "" if tls == "tls" => 465,
            "" => 587,
            value => value.parse().unwrap_or_default(),
        };
        Self {
            host: get("HOST").trim().to_ascii_lowercase(),
            port,
            tls,
            from: get("FROM").trim().to_owned(),
            username: get("USERNAME"),
        }
    }

    fn info(&self, source: &str, has_password: bool) -> Value {
        json!({
            "source":source,"host":self.host,"port":self.port,"tls":self.tls,
            "from":self.from,"username":self.username,"has_password":has_password
        })
    }

    fn same_login(&self, old: &Self) -> bool {
        self.host == old.host
            && self.port == old.port
            && self.tls == old.tls
            && self.username == old.username
    }

    fn validate(&self) -> AppResult<Address> {
        if self.host.parse::<IpAddr>().is_err()
            && (self.host.len() > 253
                || !self.host.split('.').all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                }))
        {
            return Err(invalid("请填写 SMTP 主机名或 IP 地址，端口请单独填写。"));
        }
        if self.port == 0 || !matches!(self.tls.as_str(), "starttls" | "tls") {
            return Err(invalid("请检查 SMTP 端口及 TLS 模式。"));
        }
        if self.username.len() > 512 || self.username.chars().any(char::is_control) {
            return Err(invalid("请检查 SMTP 用户名。"));
        }
        if self.from.len() > 254 || self.from.chars().any(char::is_whitespace) {
            return Err(invalid("请填写有效的发件邮箱地址。"));
        }
        self.from
            .parse()
            .map_err(|_| invalid("请填写有效的发件邮箱地址。"))
    }
}

impl Config {
    fn environment() -> AppResult<Self> {
        let mut smtp_password = String::new();
        if env::var_os(PASSWORD).is_some() || env::var_os(PASSWORD_FILE).is_some() {
            let mut secret = crate::secret(PASSWORD).map_err(|_| unavailable())?;
            let len = secret.trim_end_matches(['\r', '\n']).len();
            secret.truncate(len);
            smtp_password = std::mem::take(&mut *secret);
        }
        Ok(Self {
            settings: Settings::environment(),
            smtp_password,
        })
    }

    fn validate(&self) -> AppResult<Address> {
        let from = self.settings.validate()?;
        if self.settings.username.is_empty() != self.smtp_password.is_empty()
            || self.smtp_password.len() > 4096
            || self.smtp_password.chars().any(char::is_control)
        {
            return Err(invalid(
                "请同时填写 SMTP 用户名和密码，免认证中继请同时清空两项。",
            ));
        }
        Ok(from)
    }

    pub(super) fn transport(
        saved: Option<Arc<Self>>,
    ) -> AppResult<(AsyncSmtpTransport<Tokio1Executor>, Address)> {
        // Resolve mounted secrets on each delivery, outside the server lock.
        let config = match saved {
            Some(config) => config,
            None => Arc::new(Self::environment()?),
        };
        let from = config.validate().map_err(|_| unavailable())?;
        let settings = &config.settings;
        let mut builder = match settings.tls.as_str() {
            "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&settings.host),
            "tls" => AsyncSmtpTransport::<Tokio1Executor>::relay(&settings.host),
            _ => return Err(unavailable()),
        }
        .map_err(|_| unavailable())?;
        if !settings.username.is_empty() {
            builder = builder.credentials(Credentials::new(
                settings.username.clone(),
                config.smtp_password.clone(),
            ));
        }
        Ok((
            builder
                .port(settings.port)
                .timeout(Some(MAIL_TIMEOUT))
                .build(),
            from,
        ))
    }
}

impl Store {
    pub(super) fn open(root: &Path, key: &[u8; 32]) -> AppResult<Self> {
        let path = root.join("smtp.enc");
        let key = hkdf_sha256_32(key, None, DOMAIN)?;
        let saved = if path.try_exists()? {
            let bytes = decrypt_aead_packed(&key, &fs::read(&path)?, DOMAIN)?;
            let config: Config = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
            config.validate()?;
            Some(Arc::new(config))
        } else {
            None
        };
        Ok(Self { path, key, saved })
    }

    pub(super) fn snapshot(&self) -> Option<Arc<Config>> {
        self.saved.clone()
    }

    fn previous_password(&self, settings: &Settings) -> AppResult<String> {
        let old = match self.snapshot() {
            Some(config) => config,
            None => Arc::new(Config::environment()?),
        };
        if !old.smtp_password.is_empty() && !settings.same_login(&old.settings) {
            return Err(invalid(
                "更改 SMTP 主机、端口、TLS 模式或用户名后，请重新输入 SMTP 密码。",
            ));
        }
        Ok(old.smtp_password.clone())
    }

    fn update(&mut self, body: &Value) -> AppResult<()> {
        if body["reset"] == true {
            match fs::remove_file(&self.path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            self.saved = None;
            return Ok(());
        }
        // Read only SMTP fields. The outer request also contains the admin's password.
        let mut settings =
            Settings::deserialize(body).map_err(|_| invalid("请检查 SMTP 设置。"))?;
        settings.host = settings.host.trim().to_ascii_lowercase();
        settings.from = settings.from.trim().to_owned();
        let smtp_password = match body.get("smtp_password") {
            None => self.previous_password(&settings)?,
            Some(Value::String(password)) => password.clone(),
            Some(_) => return Err(invalid("SMTP 密码格式无效。")),
        };
        let config = Config {
            settings,
            smtp_password,
        };
        config.validate()?;
        let bytes = Zeroizing::new(serde_json::to_vec(&config)?);
        let packed = encrypt_aead_packed(&self.key, &bytes, DOMAIN)?;
        write_bytes_atomic(&self.path, &packed)?;
        self.saved = Some(Arc::new(config));
        Ok(())
    }
}

impl Server {
    pub(crate) fn smtp_info(&self) -> Value {
        if let Some(config) = &self.mail.smtp.saved {
            return config
                .settings
                .info("saved", !config.smtp_password.is_empty());
        }
        let settings = Settings::environment();
        let source = if settings.host.is_empty() {
            "none"
        } else {
            "env"
        };
        let has_password = env::var_os(PASSWORD_FILE).is_some()
            || env::var_os(PASSWORD).is_some_and(|p| !p.is_empty());
        settings.info(source, has_password)
    }

    pub(crate) fn save_smtp(&mut self, body: &Value) -> AppResult<Value> {
        self.mail.smtp.update(body)?;
        Ok(self.smtp_info())
    }

    pub(crate) fn prepare_smtp_test(&mut self, body: &Value) -> AppResult<Delivery> {
        let email = address(field(body, "to"))?;
        let saved = self.mail.smtp.snapshot();
        if saved.is_none() {
            Settings::environment()
                .validate()
                .map_err(|_| unavailable())?;
        }
        Ok(Delivery {
            user: OWNER.into(),
            version: version(self.accounts.by_id(OWNER)?)?,
            email,
            purpose: Purpose::Test,
            secret: Zeroizing::default(),
            issued: Instant::now(),
            saved,
        })
    }
}

#[cfg(test)]
mod tests;
