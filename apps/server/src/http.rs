use crate::{
    rpc,
    session::{Login, Server, Shared, SignIn, Verify},
};
use axum::{
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use cn_core::{AppError, AppResult};
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};
use tower_http::{services::ServeDir, timeout::TimeoutLayer};

pub fn router(state: Shared, dist: PathBuf) -> Router {
    let private = Router::new()
        .route("/api/session", get(read))
        .route("/api/logout", post(logout))
        .route("/api/activity", post(write))
        .route("/api/devices", get(read))
        .route("/api/devices/revoke", post(write))
        .route("/api/account/mcp", get(read))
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
        .route("/api/login", post(login).layer(DefaultBodyLimit::max(4096)))
        .fallback_service(ServeDir::new(dist))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(120),
        ))
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

async fn security_headers(req: Request, next: Next) -> Response {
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
    private(state, h, true, move |s, t| {
        Ok(Json(s.write(t, &uri.path()[5..], body)?).into_response())
    })
    .await
}

async fn download(State(state): State<Shared>, Path(name): Path<String>, h: HeaderMap) -> Response {
    private(state, h, false, move |s, t| {
        if !s.ready(t, true) {
            return Ok(StatusCode::FORBIDDEN.into_response());
        }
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
        AppError::LockoutCooldown { .. } => (StatusCode::TOO_MANY_REQUESTS, err),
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
    private(state, headers, true, move |s, t| {
        Ok(Json(s.command(t, &cmd, args)?).into_response())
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
