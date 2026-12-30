use crate::{
    rpc,
    session::{Login, Server, Shared, SignIn, Verify},
};
use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use cn_core::{AppError, AppResult};
use serde_json::{json, Value};
use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    time::Duration,
};
use tower_http::{services::ServeDir, timeout::TimeoutLayer};

pub fn router(state: Shared, dist: PathBuf) -> Router {
    let private = Router::new()
        .route("/api/session", get(read))
        .route("/api/logout", post(logout))
        .route("/api/activity", post(write))
        .route("/api/devices", get(read))
        .route("/api/devices/revoke", post(write))
        .route("/api/account/mcp", get(read))
        .route("/api/account/biometric", get(read))
        .route(
            "/api/account/biometric/unlock/start",
            post(biometric_unlock),
        )
        .route("/api/account/biometric/unlock", post(biometric_unlock))
        .route("/api/account/security", get(read))
        .route("/api/account/offline", get(read))
        .route("/api/account/email/start", post(send_mail))
        .route("/api/admin/smtp/test", post(send_mail))
        .route("/api/account/{*action}", post(write))
        .route("/api/admin/backups/download/{name}", get(download))
        .route("/api/admin/{*action}", get(read).post(write))
        .layer(DefaultBodyLimit::max(8192))
        .route(
            "/api/rpc/{cmd}",
            post(command).layer(DefaultBodyLimit::max(24 * 1024 * 1024)),
        )
        .route("/api/blob/{workspace}/{id}", get(blob))
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate));
    Router::new()
        .merge(private)
        .route("/healthz", get(ok))
        .route("/mcp", post(mcp).layer(DefaultBodyLimit::max(8192)))
        .route("/api/captcha", get(captcha))
        .route(
            "/api/login/verify",
            post(verify).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/login/recovery/start",
            post(words).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/login/recovery",
            post(words).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/login/biometric/start",
            post(biometric_login).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/login/biometric",
            post(biometric_login).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/password/start",
            post(send_mail).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/password/reset",
            post(send_mail).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/login", post(login).layer(DefaultBodyLimit::max(4096)))
        .fallback_service(ServeDir::new(dist))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(120),
        ))
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

// Only accept a forwarding hop if the immediate sender is explicitly trusted.
// A direct client cannot change its ban bucket with a header.
fn client_ip(peer: IpAddr, h: &HeaderMap, trusted: &[IpAddr]) -> IpAddr {
    let mut current = peer.to_canonical();
    for value in h.get_all("x-forwarded-for").iter().rev() {
        let Ok(chain) = value.to_str() else { break };
        for address in chain.split(',').rev() {
            if !trusted.contains(&current) {
                return current;
            }
            let Ok(ip) = address.trim().parse::<IpAddr>() else {
                return current;
            };
            current = ip.to_canonical();
        }
    }
    current
}

async fn security_headers(mut req: Request, next: Next) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::from([127, 0, 0, 1]), |v| v.0.ip());
    let trusted: Vec<_> = std::env::var("CLOUDNOTES_TRUSTED_PROXIES")
        .unwrap_or_default()
        .split(',')
        .filter_map(|s| s.trim().parse::<IpAddr>().ok().map(|ip| ip.to_canonical()))
        .collect();
    let address = client_ip(peer, req.headers(), &trusted);
    req.headers_mut()
        .insert("x-cn-real-ip", address.to_string().parse().unwrap());
    // No CORS. A custom header forces cross-origin fetches to preflight.
    // MCP is a separate bearer-only API for non-browser clients. Never
    // accept a Web session cookie or calls from a browser origin here.
    if req.uri().path() == "/mcp" {
        if req.headers().contains_key(header::ORIGIN)
            || req.headers().contains_key(header::COOKIE)
            || req.headers().contains_key("sec-fetch-site")
        {
            return StatusCode::FORBIDDEN.into_response();
        }
    } else if req.method() == Method::POST
        && (req.headers().get("x-cloudnotes").is_none_or(|v| v != "1")
            || req
                .headers()
                .get("sec-fetch-site")
                .is_some_and(|v| v != "same-origin"))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(req).await;
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    h.entry(header::CONTENT_SECURITY_POLICY).or_insert(HeaderValue::from_static(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob: https: http:; frame-src 'self' blob: https://player.bilibili.com https://www.youtube-nocookie.com https://player.vimeo.com; worker-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; form-action 'self'"
    ));
    response
}

async fn authenticate(State(state): State<Shared>, req: Request, next: Next) -> Response {
    // Reject unauthorized uploads before reading their body. Handlers recheck
    // under the vault lock as another browser may sign in during an upload.
    if state.lock().await.token(req.headers(), false).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(req).await
}

async fn ok() -> Json<Value> {
    Json(json!({}))
}

// Run blocking filesystem and password work off the Tokio I/O threads.
// Validate authorization again under the same guard used for the operation.
async fn run(
    state: Shared,
    work: impl FnOnce(&mut Server) -> AppResult<Response> + Send + 'static,
) -> Response {
    let mut server = state.lock_owned().await;
    tokio::task::spawn_blocking(move || {
        server.expire();
        work(&mut server).unwrap_or_else(error)
    })
    .await
    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn private(
    state: Shared,
    h: HeaderMap,
    require_id: bool,
    work: impl FnOnce(&mut Server, &str) -> AppResult<Response> + Send + 'static,
) -> Response {
    run(state, move |server| {
        let Some(token) = server.token(&h, require_id) else {
            return Ok(StatusCode::UNAUTHORIZED.into_response());
        };
        work(server, &token)
    })
    .await
}

async fn captcha(State(state): State<Shared>) -> Response {
    run(state, |s| Ok(Json(s.captcha.issue()?).into_response())).await
}

fn signed_in(s: &Server, (token, value): SignIn) -> Response {
    match token {
        Some(token) => ([(header::SET_COOKIE, s.cookie(&token))], Json(value)).into_response(),
        None => Json(value).into_response(),
    }
}

async fn login(State(state): State<Shared>, h: HeaderMap, Json(input): Json<Login>) -> Response {
    run(state, move |s| {
        let login = s.login(&h, input)?;
        Ok(signed_in(s, login))
    })
    .await
}

async fn verify(State(state): State<Shared>, h: HeaderMap, Json(input): Json<Verify>) -> Response {
    run(state, move |s| {
        let login = s.verify(&h, input)?;
        Ok(signed_in(s, login))
    })
    .await
}

async fn words(
    State(state): State<Shared>,
    h: HeaderMap,
    uri: Uri,
    Json(body): Json<Value>,
) -> Response {
    run(state, move |s| {
        if uri.path().ends_with("/start") {
            return Ok(Json(s.challenge_words(&h, body)?).into_response());
        }
        let result = s.login_words(&h, body)?;
        Ok(signed_in(s, result))
    })
    .await
}

async fn biometric_login(
    State(state): State<Shared>,
    h: HeaderMap,
    uri: Uri,
    Json(body): Json<Value>,
) -> Response {
    run(state, move |s| {
        if uri.path().ends_with("/start") {
            return Ok(Json(s.start_biometric_login(&h, body)?).into_response());
        }
        let result = s.login_biometric(&h, body)?;
        Ok(signed_in(s, result))
    })
    .await
}

async fn biometric_unlock(
    State(state): State<Shared>,
    h: HeaderMap,
    uri: Uri,
    Json(body): Json<Value>,
) -> Response {
    private(state, h.clone(), true, move |s, t| {
        if uri.path().ends_with("/start") {
            return Ok(Json(s.start_biometric_unlock(&h, t, body)?).into_response());
        }
        Ok(Json(s.unlock_biometric(&h, t, body)?).into_response())
    })
    .await
}

async fn send_mail(
    State(state): State<Shared>,
    h: HeaderMap,
    uri: Uri,
    Json(body): Json<Value>,
) -> Response {
    // Do Argon2 and registry I/O outside async workers. Drop the guard
    // before waiting on SMTP, then revalidate at delivery completion.
    let mut server = state.clone().lock_owned().await;
    let delivery = tokio::task::spawn_blocking(move || {
        server.expire();
        if uri.path() == "/api/admin/smtp/test" {
            let Some(token) = server.token(&h, true) else {
                return Ok(None);
            };
            return server.smtp_test_request(&h, &token, &body).map(Some);
        }
        if uri.path() == "/api/account/email/start" {
            let Some(token) = server.token(&h, true) else {
                return Ok(None);
            };
            server.require_unlocked(&token)?;
            return server.prepare_email(&token, &body).map(Some);
        }
        server
            .reset_delivery(&h, &body, uri.path() == "/api/password/reset")
            .map(Some)
    })
    .await;
    match delivery {
        Ok(Ok(Some(item))) => match item.deliver(state).await {
            Ok(value) => Json(value).into_response(),
            Err(err) => error(err),
        },
        Ok(Ok(None)) => StatusCode::UNAUTHORIZED.into_response(),
        Ok(Err(err)) => error(err),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn mcp(State(state): State<Shared>, h: HeaderMap, Json(body): Json<Value>) -> Response {
    if h.get_all(header::AUTHORIZATION).iter().count() != 1 {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(token) = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let token = zeroize::Zeroizing::new(token.to_owned());
    run(state, move |s| Ok(s.mcp(&token, body))).await
}

async fn logout(State(state): State<Shared>, h: HeaderMap) -> Response {
    private(state, h, true, |s, t| {
        s.logout(t);
        Ok(([(header::SET_COOKIE, s.cookie(""))], Json(json!({}))).into_response())
    })
    .await
}

async fn read(State(state): State<Shared>, h: HeaderMap, uri: Uri) -> Response {
    private(state, h, uri.path() != "/api/session", move |s, t| {
        if uri.path() != "/api/session" {
            s.require_unlocked(t)?;
        }
        Ok(Json(s.read(t, &uri.path()[5..])?).into_response())
    })
    .await
}

async fn write(
    State(state): State<Shared>,
    h: HeaderMap,
    uri: Uri,
    Json(body): Json<Value>,
) -> Response {
    private(state, h.clone(), true, move |s, t| {
        let path = &uri.path()[5..];
        if path != "account/password" || s.ready(t, false) {
            s.require_unlocked(t)?;
        }
        Ok(Json(s.write_request(&h, t, path, body)?).into_response())
    })
    .await
}

async fn download(State(state): State<Shared>, Path(name): Path<String>, h: HeaderMap) -> Response {
    private(state, h, false, move |s, t| {
        if !s.ready(t, true) {
            return Ok(StatusCode::FORBIDDEN.into_response());
        }
        s.require_unlocked(t)?;
        let file = s.backups.download(&name)?;
        let len = file.metadata()?.len();
        let stream = tokio_util::io::ReaderStream::new(tokio::fs::File::from_std(file));
        Ok((
            [
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{name}\""),
                ),
                (header::CONTENT_TYPE, "application/octet-stream".into()),
                (header::CONTENT_LENGTH, len.to_string()),
            ],
            axum::body::Body::from_stream(stream),
        )
            .into_response())
    })
    .await
}

fn error(err: AppError) -> Response {
    let (code, err) = match err {
        AppError::IoError(_) | AppError::StorageError(_) | AppError::CryptoIntegrityFailed(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            AppError::StorageError("无法访问加密数据".into()),
        ),
        AppError::LockoutCooldown { retry_after_sec }
        | AppError::PasswordRetryCooldown { retry_after_sec } => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, retry_after_sec.to_string())],
                Json(err),
            )
                .into_response()
        }
        AppError::NotFound(_) => (StatusCode::NOT_FOUND, err),
        AppError::BlockConflict => (StatusCode::CONFLICT, err),
        AppError::ClientLocked { .. } | AppError::WorkspaceLocked { .. } => {
            (StatusCode::LOCKED, err)
        }
        _ => (StatusCode::BAD_REQUEST, err),
    };
    (code, Json(err)).into_response()
}

async fn command(
    State(state): State<Shared>,
    Path(cmd): Path<String>,
    headers: HeaderMap,
    Json(args): Json<Value>,
) -> Response {
    private(state, headers.clone(), true, move |s, t| {
        Ok(Json(s.command_request(&headers, t, &cmd, args)?).into_response())
    })
    .await
}

async fn blob(
    State(state): State<Shared>,
    Path((workspace, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    private(state, headers, false, move |s, t| {
        let (mime, bytes) = rpc::blob(s.core(t, true)?, &workspace, &id)?;
        // Never serve executable uploads (including HTML, JS and SVG) inline
        // on the origin that holds the vault session.
        let (content_type, disposition) = match mime.as_str() {
            "image/png" | "image/gif" | "image/webp" | "image/jpeg" | "image/avif"
            | "audio/mpeg" | "audio/ogg" | "audio/mp4" | "audio/webm" | "audio/wav" => {
                (mime.as_str(), "inline")
            }
            _ => ("application/octet-stream", "attachment"),
        };
        Ok((
            [
                (header::CONTENT_TYPE, content_type),
                (header::CONTENT_DISPOSITION, disposition),
                (
                    header::CONTENT_SECURITY_POLICY,
                    "default-src 'none'; sandbox",
                ),
            ],
            bytes,
        )
            .into_response())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use std::sync::Arc;
    use tokio::sync::Mutex;
    use tower::ServiceExt;

    #[test]
    fn forwarded_addresses_only_come_from_known_proxies() {
        let peer = IpAddr::from([10, 0, 0, 1]);
        let client = IpAddr::from([192, 0, 2, 1]);
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            "192.0.2.8, 192.0.2.1, 10.0.0.2".parse().unwrap(),
        );
        assert_eq!(client_ip(peer, &h, &[]), peer);
        assert_eq!(
            client_ip(peer, &h, &[peer, IpAddr::from([10, 0, 0, 2])]),
            client
        );
        h.insert("x-forwarded-for", "192.0.2.8, malformed".parse().unwrap());
        assert_eq!(client_ip(peer, &h, &[peer]), peer);
    }

    #[tokio::test]
    async fn password_wait_applies_to_both_steps_and_preserves_the_challenge() {
        let root = tempfile::tempdir().unwrap();
        let password = "Admin-Account-42";
        let mut s = Server::open(root.path(), [35; 32], Some(password), false).unwrap();
        let h = HeaderMap::new();
        let admin = s
            .credentials(&h, "admin", password, None)
            .unwrap()
            .0
            .unwrap();
        let policy = |seconds| {
            json!({
                "password":password, "lock_minutes":7, "password_limit":3,
                "totp_limit":1, "recovery_limit":2, "password_retry_seconds":seconds
            })
        };
        let mut wrong = policy(90);
        wrong["password"] = json!("wrong");
        assert!(s.write(&admin, "admin/security", wrong).is_err());
        assert_eq!(
            s.read(&admin, "admin/security").unwrap()["password_retry_seconds"],
            5
        );
        s.write(&admin, "admin/security", policy(90)).unwrap();
        let key = s
            .write(&admin, "account/key/create", json!({"password":password}))
            .unwrap();
        s.write(
            &admin,
            "account/login-methods",
            json!({"password":password,"methods":["key","password"]}),
        )
        .unwrap();
        let mut other = HeaderMap::new();
        other.insert("x-cn-real-ip", "192.0.2.8".parse().unwrap());
        assert!(matches!(
            s.credentials(&other, "unknown", "wrong", None),
            Err(AppError::PasswordRetryCooldown { .. })
        ));
        assert!(matches!(
            s.credentials(&other, "admin", password, None),
            Err(AppError::PasswordRetryCooldown { .. })
        ));
        let state = Arc::new(Mutex::new(s));
        let app = router(state.clone(), root.path().join("static"));
        let post = |path: &str, body: Value| {
            app.clone().oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/{path}"))
                    .header("content-type", "application/json")
                    .header("x-cloudnotes", "1")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
        };
        // An independent address can start the key step, then submit the wrong password.
        let first = post("login", json!({"key":key["key"]})).await.unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let step: Value =
            serde_json::from_slice(&axum::body::to_bytes(first.into_body(), 4096).await.unwrap())
                .unwrap();
        assert_eq!(step["next_method"], "password");
        let verify = |pw: &str| json!({"challenge":step["challenge"],"password":pw});
        for (path, body) in [
            ("login/verify", verify("wrong")),
            ("login", json!({"username":"admin","password":password})),
            ("login/verify", verify(password)),
        ] {
            let response = post(path, body).await.unwrap();
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
            assert!(!response.headers().contains_key(header::SET_COOKIE));
            let left: u64 = response.headers()[header::RETRY_AFTER]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            assert!((1..=90).contains(&left));
            let error: Value = serde_json::from_slice(
                &axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(
                error,
                json!({"code":"PasswordRetryCooldown","detail":{"retry_after_sec":left}})
            );
        }
        state
            .lock()
            .await
            .write(&admin, "admin/security", policy(0))
            .unwrap();
        let success = post("login/verify", verify(password)).await.unwrap();
        assert_eq!(success.status(), StatusCode::OK);
        assert!(success.headers().contains_key(header::SET_COOKIE));
    }

    #[tokio::test]
    async fn configured_ban_is_shared_by_all_authentication_routes() {
        let root = tempfile::tempdir().unwrap();
        let password = "Admin-Account-42";
        let mut s = Server::open(root.path(), [33; 32], Some(password), false).unwrap();
        let session = s
            .credentials(&HeaderMap::new(), "admin", password, None)
            .unwrap()
            .0
            .unwrap();
        let policy = json!({"password":password,"lock_minutes":7,"password_limit":3,"totp_limit":1,"recovery_limit":2});
        s.write(&session, "admin/security", policy).unwrap();
        let id = s.read(&session, "session").unwrap()["session_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let state = Arc::new(Mutex::new(s));
        let app = router(state.clone(), root.path().join("static"));
        let post = |path: &str, ip: u8| {
            let req = Request::builder()
                .method("POST")
                .uri(format!("/api/{path}"))
                .extension(ConnectInfo(SocketAddr::from(([192, 0, 2, ip], 1234))))
                .header("content-type", "application/json")
                .header("x-cloudnotes", "1")
                .header("x-cn-real-ip", "192.0.2.99")
                .header("x-forwarded-for", "192.0.2.99")
                .body(Body::from(
                    r#"{"username":"other","challenge":"bad","code":"bad","key":"bad"}"#,
                ))
                .unwrap();
            app.clone().oneshot(req)
        };
        assert_eq!(post("password/start", 1).await.unwrap().status(), 400);
        assert_eq!(post("password/reset", 1).await.unwrap().status(), 429);
        for path in [
            "login",
            "login/verify",
            "login/recovery/start",
            "login/recovery",
            "password/start",
            "password/reset",
        ] {
            assert_eq!(post(path, 1).await.unwrap().status(), 429, "{path}");
        }
        assert_eq!(post("login/recovery/start", 2).await.unwrap().status(), 200);
        let req = Request::builder()
            .uri("/api/admin/logs")
            .header("cookie", format!("cn_session={session}"))
            .header("x-cloudnotes-session", id)
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), 423);
        let s = state.lock().await;
        let logs = s.read(&session, "admin/logs").unwrap();
        assert_eq!(logs["events"][0]["ip"], "192.0.2.1");
        assert!(logs["events"][0]["event"]
            .as_str()
            .unwrap()
            .contains("7 分钟"));
    }
}
