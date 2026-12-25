use crate::{rpc, session::Shared};
use axum::{
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use cn_core::AppError;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};
use tower_http::{services::ServeDir, timeout::TimeoutLayer};

pub fn router(state: Shared, dist: PathBuf) -> Router {
    let private = Router::new()
        .route("/api/session", get(ok))
        .route("/api/logout", post(logout))
        .route("/api/activity", post(activity))
        .route("/api/rpc/{cmd}", post(command))
        .route("/api/blob/{workspace}/{id}", get(blob))
        .layer(DefaultBodyLimit::max(24 * 1024 * 1024))
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate));
    Router::new()
        .merge(private)
        .route("/healthz", get(ok))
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
    if req.method() == Method::POST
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
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob:; worker-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; form-action 'self'"
    ));
    response
}

async fn authenticate(State(state): State<Shared>, req: Request, next: Next) -> Response {
    // Reject unauthorized uploads before reading their body. Handlers recheck
    // under the vault lock as another browser may sign in during an upload.
    if !state.lock().await.authorized(req.headers(), false) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(req).await
}

async fn ok() -> Json<Value> {
    Json(json!({}))
}

#[derive(Deserialize)]
struct Login {
    password: String,
}

async fn login(
    State(state): State<Shared>,
    Json(input): Json<Login>,
) -> Result<impl IntoResponse, StatusCode> {
    let mut server = state.lock().await;
    server.login(&input.password)?;
    Ok(([(header::SET_COOKIE, server.cookie())], Json(json!({}))))
}

async fn logout(
    State(state): State<Shared>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, StatusCode> {
    let mut server = state.lock().await;
    if !server.authorized(&headers, false) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    server.logout();
    Ok(([(header::SET_COOKIE, server.cookie())], Json(json!({}))))
}

async fn activity(
    State(state): State<Shared>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    if !state.lock().await.authorized(&headers, true) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(Json(json!({})))
}

fn error(err: AppError) -> Response {
    let (code, err) = match err {
        AppError::IoError(_) | AppError::StorageError(_) | AppError::CryptoIntegrityFailed(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            AppError::StorageError("无法访问加密数据".into()),
        ),
        AppError::NotFound(_) => (StatusCode::NOT_FOUND, err),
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
    let mut server = state.lock_owned().await;
    if !server.authorized(&headers, cmd != "get_security_status") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    tokio::task::spawn_blocking(move || match rpc::dispatch(&server.core, &cmd, args) {
        Ok(result) => Json(result).into_response(),
        Err(e) => error(e),
    })
    .await
    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn blob(
    State(state): State<Shared>,
    Path((workspace, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let mut server = state.lock_owned().await;
    if !server.authorized(&headers, true) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    tokio::task::spawn_blocking(move || {
        let (mime, bytes) = match rpc::blob(&server.core, &workspace, &id) {
            Ok(result) => result,
            Err(e) => return error(e),
        };
        // Never serve executable uploads (including HTML, JS and SVG) inline
        // on the origin that holds the vault session.
        let (content_type, disposition) = match mime.as_str() {
            "image/png" | "image/gif" | "image/webp" | "image/jpeg" | "image/avif"
            | "audio/mpeg" | "audio/ogg" | "audio/mp4" | "audio/webm" | "audio/wav"
            | "video/mp4" | "video/webm" | "video/ogg" | "video/quicktime" => {
                (mime.as_str(), "inline")
            }
            _ => ("application/octet-stream", "attachment"),
        };
        (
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
            .into_response()
    })
    .await
    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
