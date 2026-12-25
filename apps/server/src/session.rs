use axum::http::{header::COOKIE, HeaderMap, StatusCode};
use cn_core::LockState;
use cn_service::AppCoreService;
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

pub type Shared = Arc<Mutex<Server>>;
const LIFETIME: Duration = Duration::from_secs(12 * 3600);

/// All vault operations, including replacing a session and locking the database,
/// are serialized. No request can use another session's unlocked keys.
pub struct Server {
    pub core: AppCoreService,
    password_hash: [u8; 32],
    secure_cookie: bool,
    session: Option<Session>,
    failed: u8,
    retry_at: Instant,
}

struct Session {
    token: String,
    issued: Instant,
    active: Instant,
}

impl Server {
    pub fn new(core: AppCoreService, password_hash: [u8; 32], secure_cookie: bool) -> Shared {
        Arc::new(Mutex::new(Self {
            core,
            password_hash,
            secure_cookie,
            session: None,
            failed: 0,
            retry_at: Instant::now(),
        }))
    }

    pub fn expire(&mut self) {
        let Some(session) = &self.session else { return };
        if session.issued.elapsed() >= LIFETIME {
            self.logout();
            return;
        }
        let status = self.core.get_security_status();
        let idle = status.policy.auto_lock_idle_secs;
        if status.lock_state == LockState::Unlocked
            && idle > 0
            && session.active.elapsed() >= Duration::from_secs(idle)
        {
            self.core.lock_client(true, "web_idle");
        }
    }

    pub fn authorized(&mut self, headers: &HeaderMap, touch: bool) -> bool {
        self.expire();
        let Some(session) = &mut self.session else {
            return false;
        };
        let ok = headers
            .get_all(COOKIE)
            .iter()
            .filter_map(|h| h.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|s| s.trim().strip_prefix("cn_session="))
            .any(|token| bool::from(session.token.as_bytes().ct_eq(token.as_bytes())));
        if ok && touch {
            session.active = Instant::now();
        }
        ok
    }

    pub fn cookie(&self) -> String {
        let (token, age) = self
            .session
            .as_ref()
            .map(|s| (s.token.as_str(), LIFETIME.as_secs()))
            .unwrap_or(("", 0));
        let secure = if self.secure_cookie { "; Secure" } else { "" };
        format!("cn_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={age}{secure}")
    }

    pub fn login(&mut self, password: &str) -> Result<(), StatusCode> {
        let now = Instant::now();
        if now < self.retry_at {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        if !bool::from(self.password_hash.ct_eq(&Sha256::digest(password))) {
            self.failed = self.failed.saturating_add(1);
            if self.failed >= 5 {
                self.retry_at = now + Duration::from_secs(30);
            }
            return Err(StatusCode::UNAUTHORIZED);
        }
        self.failed = 0;
        self.logout();
        let mut token = [0u8; 32];
        OsRng.fill_bytes(&mut token);
        self.session = Some(Session {
            token: hex::encode(token),
            issued: now,
            active: now,
        });
        Ok(())
    }

    pub fn logout(&mut self) {
        self.session = None;
        self.core.lock_client(true, "web_logout");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooldown_session_expiration_and_cookie_flags() {
        let data = tempfile::tempdir().unwrap();
        let core = AppCoreService::open_web(data.path().into(), [1; 32]).unwrap();
        let state = Server::new(core, Sha256::digest("test password").into(), true);
        let mut server = state.blocking_lock();
        for _ in 0..5 {
            assert_eq!(server.login("wrong"), Err(StatusCode::UNAUTHORIZED));
        }
        assert_eq!(
            server.login("test password"),
            Err(StatusCode::TOO_MANY_REQUESTS)
        );
        server.retry_at = Instant::now();
        server.login("test password").unwrap();
        let cookie = server.cookie();
        assert!(cookie.ends_with("; Secure"));
        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, cookie.split(';').next().unwrap().parse().unwrap());
        assert!(server.authorized(&headers, true));
        server.session.as_mut().unwrap().issued -= LIFETIME;
        assert!(!server.authorized(&headers, false));
        assert!(server.cookie().contains("Max-Age=0"));
    }
}
