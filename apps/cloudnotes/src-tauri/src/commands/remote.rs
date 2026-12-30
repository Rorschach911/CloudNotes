//! A native HTTP client for CloudNotes. Server pages never execute in the privileged WebView.
//! Only this process holds the server cookie. Each connection owns its own session and origin.
mod biometric;
mod login_key;
mod offline;
pub use biometric::*;
pub use login_key::*;
pub use offline::*;
use parking_lot::Mutex;
use reqwest::{header, Client, Response, StatusCode};
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use tauri::{http, State};
use url::{Host, Url};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, String>;
const MISMATCH: &str = "该地址没有返回兼容的 CloudNotes 服务，请检查地址、端口和服务版本。";
const EXPIRED: &str = "服务器连接已切换，请重新登录。";
const MAX_BODY: usize = 24 * 1024 * 1024;

#[derive(Default)]
pub struct RemoteState(Mutex<Option<Arc<Endpoint>>>);

#[cfg(target_os = "ios")]
impl RemoteState {
    pub(super) fn share_session_active(&self) -> Option<bool> {
        self.0
            .lock()
            .as_ref()
            .map(|endpoint| endpoint.session.lock().is_some())
    }
}

struct Endpoint {
    origin: String,
    client: Client,
    session: Mutex<Option<Login>>,
    cache: Mutex<Option<Arc<offline::Cache>>>,
    generation: std::sync::atomic::AtomicU64,
    sealed: std::sync::atomic::AtomicBool,
}

#[derive(Clone)]
struct Login {
    id: String,
    token: Zeroizing<String>,
}

#[derive(Serialize, specta::Type)]
pub struct Reply {
    status: u16,
    body: String,
}

fn origin(address: &str) -> Result<(String, bool)> {
    let input = address.trim();
    let bad = "请输入完整服务器地址，只包含协议、主机和可选端口。";
    let (_, host) = input.split_once("://").ok_or(bad)?;
    if input.len() > 2048
        || host
            .trim_end_matches('/')
            .contains(['/', '@', '?', '#', '\\'])
        || input.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(bad.into());
    }
    let url = Url::parse(input).map_err(|_| bad)?;
    if url.port() == Some(0) || !url.username().is_empty() || url.password().is_some() {
        return Err(bad.into());
    }
    let private = match url.host().ok_or(bad)? {
        Host::Domain(name) => name == "localhost",
        Host::Ipv4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
        }
        Host::Ipv6(ip) => ip.is_loopback() || ip.is_unique_local(),
    };
    match url.scheme() {
        "https" => (),
        "http" if private => (),
        "http" => {
            return Err(
                "仅局域网或 VPN 私有 IP 和 localhost 可使用 HTTP，域名和公网地址请使用 HTTPS。"
                    .into(),
            )
        }
        _ => return Err(bad.into()),
    }
    Ok((url.origin().ascii_serialization(), private))
}

fn transport(err: reqwest::Error) -> String {
    if err.is_timeout() {
        "连接超时，请检查网络或 VPN。".into()
    } else {
        "无法连接服务器，请检查网络、地址、端口及 HTTPS 证书。".into()
    }
}

async fn limited(mut response: Response, max: usize) -> Result<Vec<u8>> {
    let oversized = "服务器响应过大，请在浏览器中操作。";
    if response
        .content_length()
        .is_some_and(|len| len > max as u64)
    {
        return Err(oversized.into());
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if out.len() + chunk.len() > max {
            return Err(oversized.into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn is_json(response: &Response) -> bool {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        == Some("application/json")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 160
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn login_api(path: &str) -> bool {
    matches!(path, "login" | "login/verify" | "login/recovery" | "login/biometric")
}

fn public_post(path: &str) -> bool {
    login_api(path)
        || matches!(
            path,
            "login/recovery/start"
                | "login/biometric/start"
                | "password/start"
                | "password/reset"
        )
}

fn check_api(path: &str, post: bool) -> bool {
    if path.len() > 300 || !path.split('/').all(valid_id) {
        return false;
    }
    if post {
        public_post(path)
            || matches!(path, "activity" | "logout" | "devices/revoke")
            || ["rpc/", "account/", "admin/"]
                .iter()
                .any(|p| path.starts_with(p))
    } else {
        matches!(
            path,
            "captcha"
                | "session"
                | "devices"
                | "account/mcp"
                | "account/biometric"
                | "account/security"
                | "account/offline"
                | "admin/users"
                | "admin/devices"
                | "admin/backups"
                | "admin/logs"
                | "admin/security"
                | "admin/history"
                | "admin/smtp"
        )
    }
}

fn read_cookie(response: &Response, tls: bool) -> Result<Zeroizing<String>> {
    let cookie = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|s| s.strip_prefix("cn_session="))
        .ok_or(MISMATCH)?;
    let mut parts = cookie.split(';');
    let token = parts.next().ok_or(MISMATCH)?;
    if !tls && parts.any(|v| v.trim().eq_ignore_ascii_case("secure")) {
        return Err("服务器要求通过 HTTPS 登录。".into());
    }
    if token.len() != 64 || !token.bytes().all(|v| v.is_ascii_hexdigit()) {
        return Err(MISMATCH.into());
    }
    Ok(Zeroizing::new(token.to_owned()))
}

/// 为本机客户端生成并持久化唯一设备 ID（用于服务端按设备归并登录记录）。
pub(super) fn persistent_device_id(data_dir: &std::path::Path) -> Option<String> {
    let path = data_dir.join("client-device-id");
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let trimmed = existing.trim();
        if (16..=64).contains(&trimmed.len())
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Some(trimmed.to_owned());
        }
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let key = cn_crypto::generate_random_key_32();
    let mut id = String::with_capacity(32);
    for &b in &key[..16] {
        id.push(HEX[(b >> 4) as usize] as char);
        id.push(HEX[(b & 0x0f) as usize] as char);
    }
    let _ = std::fs::create_dir_all(data_dir);
    let _ = cn_crypto::write_bytes_atomic(&path, id.as_bytes());
    Some(id)
}

impl Endpoint {
    fn client(
        private: bool,
        builder: reqwest::ClientBuilder,
        device_id: Option<&str>,
    ) -> Result<Client> {
        // The native proxy resolver can ignore the OS bypass list. This client
        // is scoped to one validated origin and never follows redirects.
        let mut builder = if private { builder.no_proxy() } else { builder };
        if let Some(id) = device_id {
            if let Ok(val) = header::HeaderValue::from_str(id) {
                let mut headers = header::HeaderMap::new();
                headers.insert("X-CloudNotes-Device", val);
                builder = builder.default_headers(headers);
            }
        }
        builder
            .user_agent(format!(
                "CloudNotes/{} ({})",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS
            ))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(125))
            .build()
            .map_err(transport)
    }

    fn close_cache(&self) {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Some(cache) = self.cache.lock().take() {
            cache.close();
        }
    }

    async fn probe(address: &str, device_id: Option<&str>) -> Result<Self> {
        Self::probe_with_builder_and_device(address, Client::builder(), device_id).await
    }

    #[cfg(test)]
    async fn probe_with_builder(address: &str, builder: reqwest::ClientBuilder) -> Result<Self> {
        Self::probe_with_builder_and_device(address, builder, None).await
    }

    async fn probe_with_builder_and_device(
        address: &str,
        builder: reqwest::ClientBuilder,
        device_id: Option<&str>,
    ) -> Result<Self> {
        let (origin, private) = origin(address)?;
        let client = Self::client(private, builder, device_id)?;
        // Compatibility with already deployed containers: the old health endpoint
        // returns {}. Verify the CloudNotes challenge format before asking for credentials.
        let probe = client
            .get(format!("{origin}/api/captcha"))
            .timeout(Duration::from_secs(9))
            .send()
            .await
            .map_err(transport)?;
        if !probe.status().is_success() {
            return Err(format!(
                "连接检测返回 HTTP {}，请检查服务器、端口或代理设置。",
                probe.status().as_u16()
            ));
        }
        if !is_json(&probe) {
            return Err(MISMATCH.into());
        }
        let value: serde_json::Value =
            serde_json::from_slice(&limited(probe, 128 * 1024).await?).map_err(|_| MISMATCH)?;
        if !value["id"].as_str().is_some_and(valid_id)
            || !value["image"]
                .as_str()
                .is_some_and(|v| v.starts_with("data:image/png;base64,iVBOR"))
        {
            return Err(MISMATCH.into());
        }
        Ok(Self {
            origin,
            client,
            session: Mutex::new(None),
            cache: Mutex::new(None),
            generation: Default::default(),
            sealed: Default::default(),
        })
    }

    fn authorized(
        &self,
        request: reqwest::RequestBuilder,
        id: Option<&str>,
    ) -> Result<reqwest::RequestBuilder> {
        let session = self.session.lock();
        let Some(login) = session.as_ref() else {
            return if id.is_some() {
                Err(EXPIRED.into())
            } else {
                Ok(request)
            };
        };
        if id.is_some_and(|id| id != login.id) {
            return Err(EXPIRED.into());
        }
        let mut cookie =
            header::HeaderValue::from_str(&format!("cn_session={}", login.token.as_str()))
                .map_err(|_| MISMATCH)?;
        cookie.set_sensitive(true);
        Ok(request
            .header(header::COOKIE, cookie)
            .header("X-CloudNotes-Session", &login.id))
    }

    async fn request(&self, path: &str, body: Option<String>, id: Option<&str>) -> Result<Reply> {
        if !check_api(path, body.is_some()) || body.as_ref().is_some_and(|b| b.len() > MAX_BODY) {
            return Err("请求路径或大小无效。".into());
        }
        if self.sealed.load(std::sync::atomic::Ordering::Acquire)
            && !public_post(path)
            && !matches!(
                path,
                "captcha"
                    | "session"
                    | "logout"
                    | "rpc/get_security_status"
                    | "rpc/lock_client"
                    | "rpc/unlock_with_pin"
                    | "rpc/recover_pin"
                    | "rpc/migrate_pin_security"
                    | "account/biometric/unlock/start"
                    | "account/biometric/unlock"
            )
        {
            return Err("LOCKED".into());
        }
        let url = format!("{}/api/{path}", self.origin);
        let request = match body {
            Some(body) => self
                .client
                .post(url)
                .header("X-CloudNotes", "1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(body),
            None => self.client.get(url),
        };
        let login = login_api(path);
        let public = public_post(path) || path == "captcha";
        let request = if public {
            request
        } else if path == "session" {
            self.authorized(request, None)?
        } else {
            self.authorized(request, Some(id.ok_or(EXPIRED)?))?
        };
        let response = request.send().await.map_err(transport)?;
        let status = response.status();
        if status.is_redirection() || (status.is_success() && !is_json(&response)) {
            return Err(MISMATCH.into());
        }
        let cookie = if login
            && status.is_success()
            && response.headers().contains_key(header::SET_COOKIE)
        {
            Some(read_cookie(&response, self.origin.starts_with("https:"))?)
        } else {
            None
        };
        let bytes = limited(response, 96 * 1024 * 1024).await?;
        let body = String::from_utf8(bytes).map_err(|_| MISMATCH)?;
        if login && status.is_success() {
            let data: serde_json::Value = serde_json::from_str(&body).map_err(|_| MISMATCH)?;
            if let Some(token) = cookie {
                let id = data["session_id"]
                    .as_str()
                    .filter(|id| valid_id(id))
                    .ok_or(MISMATCH)?;
                self.close_cache();
                self.sealed
                    .store(false, std::sync::atomic::Ordering::Release);
                *self.session.lock() = Some(Login {
                    token,
                    id: id.into(),
                });
            } else if data["challenge"].as_str().is_none() {
                return Err(MISMATCH.into());
            }
        } else if (status == StatusCode::UNAUTHORIZED && !public)
            || (path == "logout" && status.is_success())
        {
            let mut session = self.session.lock();
            if session.as_ref().is_some_and(|s| id == Some(&s.id)) {
                *session = None;
            }
        }
        if status.is_success()
            && matches!(
                path,
                "rpc/unlock_with_pin"
                    | "rpc/recover_pin"
                    | "rpc/migrate_pin_security"
                    | "account/biometric/unlock"
            )
        {
            self.sealed
                .store(false, std::sync::atomic::Ordering::Release);
        }
        if status.is_success() && matches!(path, "logout" | "rpc/lock_client") {
            self.sealed
                .store(true, std::sync::atomic::Ordering::Release);
            self.close_cache();
        }
        Ok(Reply {
            status: status.as_u16(),
            body,
        })
    }
}

impl RemoteState {
    fn replace(&self, next: Option<Arc<Endpoint>>) {
        if let Some(old) = std::mem::replace(&mut *self.0.lock(), next) {
            old.close_cache();
        }
    }

    fn current(&self) -> Result<Arc<Endpoint>> {
        self.0.lock().clone().ok_or_else(|| EXPIRED.into())
    }

    fn unchanged(&self, endpoint: &Arc<Endpoint>) -> Result<()> {
        if self
            .0
            .lock()
            .as_ref()
            .is_some_and(|e| Arc::ptr_eq(e, endpoint))
        {
            Ok(())
        } else {
            Err(EXPIRED.into())
        }
    }
}

#[tauri::command]
pub async fn remote_connect(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<cn_service::AppCoreService>>,
    address: String,
    activate: bool,
) -> Result<String> {
    let device_id = persistent_device_id(core.data_dir());
    let endpoint = Endpoint::probe(&address, device_id.as_deref()).await?;
    let origin = endpoint.origin.clone();
    if activate {
        state.replace(Some(Arc::new(endpoint)));
    }
    Ok(origin)
}

#[tauri::command]
pub fn remote_disconnect(state: State<'_, RemoteState>) {
    state.replace(None);
}

#[tauri::command]
pub async fn remote_request(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<cn_service::AppCoreService>>,
    address: String,
    path: String,
    body: Option<String>,
    session: Option<String>,
    saved_key_user: Option<String>,
) -> Result<Reply> {
    let endpoint = state.current()?;
    if endpoint.origin != address || path == "account/offline" {
        return Err(EXPIRED.into());
    }
    let body = match saved_key_user {
        Some(user) => Some(login_key::login_body(
            &cn_security::OsKeyringStore::for_data_dir(core.data_dir()),
            &address,
            &user,
            &path,
            body.as_deref(),
        )?),
        None => body,
    };
    if path == "activity" {
        if let Some(cache) = endpoint.cache.lock().as_ref() {
            cache.activity(session.as_deref());
        }
    }
    let reply = endpoint.request(&path, body, session.as_deref()).await?;
    if reply.status == 200
        && matches!(
            path.as_str(),
            "rpc/create_workspace"
                | "rpc/update_workspace"
                | "rpc/import_transfer"
                | "rpc/unlock_independent_workspace"
                | "rpc/update_security_policy"
                | "rpc/switch_workspace"
        )
    {
        if let Some(cache) = endpoint.cache.lock().as_ref() {
            cache.invalidate_manifest();
        }
    }
    state.unchanged(&endpoint)?;
    Ok(reply)
}

async fn download(state: &RemoteState, session: &str, path: &str) -> Result<Response> {
    let endpoint = state.current()?;
    if endpoint.sealed.load(std::sync::atomic::Ordering::Acquire) {
        return Err("LOCKED".into());
    }
    let request = endpoint
        .client
        .get(format!("{}/api/{path}", endpoint.origin));
    let response = endpoint
        .authorized(request, Some(session))?
        .send()
        .await
        .map_err(transport)?;
    state.unchanged(&endpoint)?;
    if !response.status().is_success() {
        return Err("下载失败，检查登录状态及保险库是否已解锁。".into());
    }
    Ok(response)
}

pub async fn backup_response(state: &RemoteState, session: &str, name: &str) -> Result<Response> {
    let time = name
        .strip_prefix("cloudnotes-")
        .and_then(|n| n.strip_suffix(".cnserver"))
        .ok_or(MISMATCH)?;
    if time.is_empty() || !time.bytes().all(|b| b.is_ascii_digit()) {
        return Err(MISMATCH.into());
    }
    download(state, session, &format!("admin/backups/download/{name}")).await
}

pub async fn serve_blob(
    state: &RemoteState,
    req: http::Request<Vec<u8>>,
) -> http::Response<Vec<u8>> {
    if let Some(response) = offline::serve_blob_cached(state, &req) {
        return response;
    }
    let result = async {
        let parts: Vec<_> = req
            .uri()
            .path()
            .trim_start_matches('/')
            .split('/')
            .collect();
        if req.method() != http::Method::GET
            || parts.len() != 3
            || !parts.iter().all(|s| valid_id(s))
        {
            return Err("无效附件路径".to_owned());
        }
        let endpoint = state.current()?;
        let response =
            download(state, parts[0], &format!("blob/{}/{}", parts[1], parts[2])).await?;
        let mime = match response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
        {
            Some(
                v @ ("image/jpeg" | "image/png" | "image/gif" | "image/webp" | "image/avif"
                | "audio/mpeg" | "audio/ogg" | "audio/mp4" | "audio/webm" | "audio/wav"),
            ) => v.to_owned(),
            _ => "application/octet-stream".into(),
        };
        let bytes = limited(response, MAX_BODY).await?;
        state.unchanged(&endpoint)?;
        if !endpoint
            .session
            .lock()
            .as_ref()
            .is_some_and(|s| s.id == parts[0])
        {
            return Err(EXPIRED.to_owned());
        }
        Ok((mime, bytes))
    }
    .await;
    let response = http::Response::builder()
        .header(header::CACHE_CONTROL, "no-store")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
    match result {
        Ok((mime, bytes)) => response
            .header(header::CONTENT_TYPE, mime)
            .body(bytes)
            .unwrap(),
        Err(_) => response.status(403).body(vec![]).unwrap(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn validates_origins_and_restricts_api_routes() {
        for address in [
            "http://localhost:8080",
            "http://192.168.1.23:18080",
            "https://192.168.1.23",
            "http://[::1]:8080",
            "https://[fd00::1]",
            "http://100.64.10.9",
            "http://10.20.0.100",
        ] {
            let (normalized, private) = origin(&format!("{address}/")).unwrap();
            assert_eq!(normalized, address);
            assert!(private);
        }
        for address in ["https://notes.example.org", "https://203.0.113.1"] {
            let (normalized, private) = origin(&format!("{address}/")).unwrap();
            assert_eq!(normalized, address);
            assert!(!private);
        }
        for address in [
            "",
            "192.168.1.24",
            "https://user:secret@example.org",
            "https://notes.example.org?token=x",
            "https://example.org/../",
            "https://example.org:0",
            "file:///tmp",
            "http://example.org",
            "http://203.0.113.1:8080",
            "http://192.168.1.3:8080/#foo",
        ] {
            assert!(origin(address).is_err(), "{address}");
        }
        for path in [
            "../",
            "admin/../login",
            "account/%2e%2e",
            "rpc/a?q=1",
            "/api/session",
            "https://other.org/",
            "admin/backups/download/unknown",
        ] {
            assert!(!check_api(path, false));
        }
        assert!(check_api("account/mcp", false));
        assert!(check_api("account/mcp/enable", true));
        assert!(!check_api("account/mcp/enable", false));
        for path in [
            "password/start",
            "password/reset",
            "login/recovery/start",
            "login/recovery",
        ] {
            assert!(check_api(path, true));
            assert!(!check_api(path, false));
        }
        assert!(!check_api("password/other", true));
        assert!(!check_api("login/recovery/other", true));
        for path in [
            "account/security",
            "admin/logs",
            "admin/security",
            "admin/history",
            "admin/smtp",
        ] {
            assert!(check_api(path, false));
            assert!(!public_post(path));
        }
        for path in [
            "account/security/read",
            "admin/security",
            "admin/history",
            "admin/smtp",
            "admin/smtp/test",
        ] {
            assert!(check_api(path, true));
            assert!(!public_post(path));
        }
    }

    #[tokio::test]
    async fn probe_reports_gateway_status_without_exposing_response_body() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0; 1024];
            stream.read(&mut buf).await.unwrap();
            stream
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 7\r\n\r\nprivate")
                .await
                .unwrap();
        });
        let error = Endpoint::probe(&address, None).await.err().unwrap();
        assert!(error.contains("HTTP 502"));
        assert!(!error.contains("private"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn private_endpoint_bypasses_proxy_for_probe_and_subsequent_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        // A proxy receives an absolute URL. Serve the same 502 as a proxy that
        // cannot reach the NAS, while serving direct requests normally.
        let proxy = reqwest::Proxy::all(&address).unwrap();
        let server = tokio::spawn(async move {
            for path in ["captcha", "session"] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                tokio::io::AsyncBufReadExt::read_line(
                    &mut tokio::io::BufReader::new(&mut stream),
                    &mut line,
                )
                .await
                .unwrap();
                let (status, body) = if !line.starts_with(&format!("GET /api/{path} ")) {
                    ("502 Bad Gateway", "{}")
                } else if path == "captcha" {
                    (
                        "200 OK",
                        r#"{"id":"test","image":"data:image/png;base64,iVBORw0KGgo="}"#,
                    )
                } else {
                    ("401 Unauthorized", "{}")
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let endpoint = Endpoint::probe_with_builder(&address, Client::builder().proxy(proxy))
            .await
            .unwrap();
        let reply = endpoint.request("session", None, None).await.unwrap();
        assert_eq!(reply.status, 401);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn scoped_session_json_and_media_over_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let steps = [
                (
                    "GET /api/captcha ",
                    r#"{"id":"test","image":"data:image/png;base64,iVBORw0KGgo="}"#,
                ),
                ("POST /api/login ", r#"{"challenge":"demo"}"#),
                ("POST /api/login/verify ", r#"{"session_id":"abc"}"#),
                ("GET /api/session ", r#"{"session_id":"abc"}"#),
                (
                    "POST /api/rpc/get_security_status ",
                    r#"{"initialized":true}"#,
                ),
                ("GET /api/blob/ws/doc ", "sample"),
                ("POST /api/logout ", "{}"),
                ("POST /api/password/start ", r#"{"challenge":"reset"}"#),
                ("POST /api/password/reset ", "{}"),
                (
                    "POST /api/login/recovery/start ",
                    r#"{"challenge":"words","positions":[1,2,3]}"#,
                ),
                ("POST /api/login/recovery ", r#"{"session_id":"abc"}"#),
                ("GET /api/session ", r#"{"session_id":"abc"}"#),
            ];
            for (route, body) in steps {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buffer = [0; 4096];
                let mut used = 0;
                loop {
                    let n = stream.read(&mut buffer[used..]).await.unwrap();
                    assert!(n > 0);
                    used += n;
                    let req = String::from_utf8_lossy(&buffer[..used]);
                    if req.contains("\r\n\r\n")
                        && (!route.starts_with("POST") || req.ends_with("{}"))
                    {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&buffer[..used]);
                assert!(request.starts_with(route));
                let headers = request.to_ascii_lowercase();
                let authorized = matches!(
                    route,
                    "GET /api/session "
                        | "POST /api/rpc/get_security_status "
                        | "GET /api/blob/ws/doc "
                        | "POST /api/logout "
                );
                assert_eq!(headers.contains("cookie: cn_session="), authorized);
                assert_eq!(headers.contains("x-cloudnotes-session: abc"), authorized);
                if route.starts_with("POST") {
                    assert!(headers.contains("x-cloudnotes: 1"));
                }
                let cookie = if matches!(
                    route,
                    "POST /api/login/verify " | "POST /api/login/recovery "
                ) {
                    format!(
                        "Set-Cookie: cn_session={}; HttpOnly; Path=/\r\n",
                        "a".repeat(64)
                    )
                } else {
                    String::new()
                };
                let mime = if route == "GET /api/blob/ws/doc " {
                    "image/png"
                } else {
                    "application/json"
                };
                let output=format!("HTTP/1.1 200 OK\r\nConnection: close\r\n{cookie}Content-Type: {mime}\r\nContent-Length: {}\r\n\r\n{body}",body.len());
                stream.write_all(output.as_bytes()).await.unwrap();
            }
        });
        let endpoint = Arc::new(Endpoint::probe(&address, None).await.unwrap());
        let state = RemoteState(Mutex::new(Some(endpoint.clone())));
        let post = || Some("{}".to_owned());
        endpoint.request("login", post(), None).await.unwrap();
        assert!(endpoint.session.lock().is_none());
        endpoint
            .request("login/verify", post(), None)
            .await
            .unwrap();
        let reply = endpoint.request("session", None, None).await.unwrap();
        assert!(!reply.body.contains("cn_session"));
        assert!(endpoint
            .request("rpc/get_security_status", post(), Some("old"))
            .await
            .is_err());
        endpoint
            .request("rpc/get_security_status", post(), Some("abc"))
            .await
            .unwrap();
        let req = |id: &str| {
            http::Request::builder()
                .uri(format!("cn-remote://localhost/{id}/ws/doc"))
                .body(vec![])
                .unwrap()
        };
        assert_eq!(serve_blob(&state, req("old")).await.status(), 403);
        assert_eq!(serve_blob(&state, req("abc")).await.body(), b"sample");
        endpoint
            .request("logout", post(), Some("abc"))
            .await
            .unwrap();
        assert!(endpoint.session.lock().is_none());
        assert_eq!(serve_blob(&state, req("abc")).await.status(), 403);
        for path in ["password/start", "password/reset", "login/recovery/start"] {
            endpoint.request(path, post(), None).await.unwrap();
            assert!(endpoint.session.lock().is_none());
        }
        endpoint
            .request("login/recovery", post(), None)
            .await
            .unwrap();
        endpoint.request("session", None, None).await.unwrap();
        server.await.unwrap();
    }
}
