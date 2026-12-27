//! CloudNotes Local Secure MCP Server (`cn-mcp`).
//!
//! Exposes the local encrypted CloudNotes vault to external AI tools (Antigravity, Claude Code,
//! Cursor, Codex, etc.) over MCP Streamable HTTP (`POST http://127.0.0.1:<port>/mcp`) using
//! JSON-RPC 2.0, strictly enforcing:
//! - Loopback-only binding (`127.0.0.1`)
//! - Constant-time Bearer Token authentication
//! - `SecurityGuard` enforcement (returns JSON-RPC error `-32001` whenever CloudNotes is locked)
//! - Optional `read_only` mode (`-32003` on write tools)
//! - Per-workspace allowlist (`allowed_workspace_ids`)

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;

use cn_core::{
    new_id, AppError, AppResult, ApplyBlockMutationsInput, BacklinkItem, BlockMutation,
    CreateDatabaseRowInput, CreatePageInput, DatabaseFullData, DatabaseMeta, DatabaseRowItem,
    McpServerConfig, McpServerStatus, NodeType, PageBlocksResponse, PageMeta, PageNode,
    QuickCaptureInput, QuickCaptureResult, QuickCaptureTarget, SearchHit, SearchQuery, SearchScope,
    UpdateDatabaseRowInput, WorkspaceSummary,
};
use parking_lot::{Mutex, RwLock};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
pub const MCP_SERVER_NAME: &str = "cloudnotes-mcp";
pub const MCP_SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Generate a cryptographically random 32-byte hex Bearer token for MCP authentication.
pub fn generate_mcp_auth_token() -> String {
    let mut buf = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    format!("cn_mcp_{}", hex::encode(buf))
}

/// Abstract backend implemented by `AppCoreService` in `cloudnotes-tauri`.
/// Every method MUST enforce `SecurityGuard` (returning `AppError::ClientLocked` when locked).
pub trait McpBackend: Send + Sync {
    fn require_unlocked(&self) -> AppResult<()>;
    fn list_workspaces(&self) -> AppResult<Vec<WorkspaceSummary>>;
    fn get_page_tree(&self, workspace_id: &str) -> AppResult<Vec<PageNode>>;
    fn get_page_blocks(&self, workspace_id: &str, page_id: &str) -> AppResult<PageBlocksResponse>;
    fn get_backlinks(
        &self,
        workspace_id: &str,
        target_page_id: &str,
        target_block_id: Option<&str>,
    ) -> AppResult<Vec<BacklinkItem>>;
    fn search_workspace(&self, query: SearchQuery) -> AppResult<Vec<SearchHit>>;
    fn create_page(&self, input: CreatePageInput) -> AppResult<PageMeta>;
    fn apply_block_mutations(&self, input: ApplyBlockMutationsInput) -> AppResult<u32>;
    fn quick_capture_append(&self, input: QuickCaptureInput) -> AppResult<QuickCaptureResult>;
    fn list_databases(&self, workspace_id: &str) -> AppResult<Vec<DatabaseMeta>>;
    fn get_database(&self, workspace_id: &str, database_id: &str) -> AppResult<DatabaseFullData>;
    fn create_database_row(&self, input: CreateDatabaseRowInput) -> AppResult<DatabaseRowItem>;
    fn update_database_row(&self, input: UpdateDatabaseRowInput) -> AppResult<DatabaseRowItem>;
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i64, message: impl Into<String>, data: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data,
            }),
        }
    }
}

/// Manage lifecycle (start/stop/reload) of the local CloudNotes MCP Streamable HTTP server.
pub struct McpServerHandle {
    config: Arc<RwLock<McpServerConfig>>,
    backend: Arc<dyn McpBackend>,
    shutdown_tx: Mutex<Option<oneshot::Sender<()>>>,
    running: Arc<RwLock<bool>>,
    bound_port: Arc<RwLock<u16>>,
    last_error: Arc<RwLock<Option<String>>>,
}

impl McpServerHandle {
    pub fn new(initial_config: McpServerConfig, backend: Arc<dyn McpBackend>) -> Self {
        let port = initial_config.port;
        Self {
            config: Arc::new(RwLock::new(initial_config)),
            backend,
            shutdown_tx: Mutex::new(None),
            running: Arc::new(RwLock::new(false)),
            bound_port: Arc::new(RwLock::new(port)),
            last_error: Arc::new(RwLock::new(None)),
        }
    }

    pub fn status(&self) -> McpServerStatus {
        let cfg = self.config.read().clone();
        let running = *self.running.read();
        let port = if running {
            *self.bound_port.read()
        } else {
            cfg.port
        };
        McpServerStatus {
            running,
            endpoint_url: format!("http://127.0.0.1:{port}/mcp"),
            config: cfg,
            last_error: self.last_error.read().clone(),
        }
    }

    pub fn stop(&self) {
        if let Some(tx) = self.shutdown_tx.lock().take() {
            let _ = tx.send(());
        }
        *self.running.write() = false;
    }

    /// Apply new configuration and start or stop the local HTTP listener accordingly.
    pub async fn apply_config(&self, mut next: McpServerConfig) -> AppResult<McpServerStatus> {
        if next.auth_token.trim().is_empty() {
            next.auth_token = generate_mcp_auth_token();
        }
        self.stop();
        *self.config.write() = next.clone();
        *self.last_error.write() = None;

        if next.enabled {
            self.start_listener(next.port).await?;
        }
        Ok(self.status())
    }

    async fn start_listener(&self, port: u16) -> AppResult<()> {
        let addr: SocketAddr = ([127, 0, 0, 1], port).into();
        let listener = TcpListener::bind(addr).await.map_err(|e| {
            let msg = format!("failed to bind MCP server on 127.0.0.1:{port}: {e}");
            *self.last_error.write() = Some(msg.clone());
            AppError::IoError(msg)
        })?;
        let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        *self.bound_port.write() = actual_port;
        *self.running.write() = true;
        *self.last_error.write() = None;

        let (tx, mut rx) = oneshot::channel::<()>();
        *self.shutdown_tx.lock() = Some(tx);

        let config = Arc::clone(&self.config);
        let backend = Arc::clone(&self.backend);
        let running_flag = Arc::clone(&self.running);

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut rx => {
                        break;
                    }
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((stream, _peer)) => {
                                let cfg = Arc::clone(&config);
                                let be = Arc::clone(&backend);
                                tokio::spawn(async move {
                                    let _ = handle_http_connection(stream, cfg, be).await;
                                });
                            }
                            Err(err) => {
                                tracing::warn!("MCP accept error: {err}");
                                break;
                            }
                        }
                    }
                }
            }
            *running_flag.write() = false;
        });

        Ok(())
    }
}

impl Drop for McpServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn check_bearer_auth(headers: &[(String, String)], expected_token: &str) -> bool {
    if expected_token.is_empty() {
        return false;
    }
    let expected = format!("Bearer {expected_token}");
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("authorization") {
            let a = v.trim().as_bytes();
            let b = expected.as_bytes();
            if a.len() == b.len() && bool::from(a.ct_eq(b)) {
                return true;
            }
        }
    }
    false
}

async fn handle_http_connection(
    mut stream: TcpStream,
    config: Arc<RwLock<McpServerConfig>>,
    backend: Arc<dyn McpBackend>,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];

    // Read HTTP headers
    let header_end = loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() > 65536 {
            send_http_json(&mut stream, 431, "Request Header Fields Too Large", &json!({"error":"headers too large"})).await?;
            return Ok(());
        }
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");

    let mut headers = Vec::new();
    let mut content_length: usize = 0;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse::<usize>().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }

    if content_length > 4 * 1024 * 1024 {
        send_http_json(&mut stream, 413, "Payload Too Large", &json!({"error":"payload too large"})).await?;
        return Ok(());
    }

    let body_start = header_end + 4;
    while buf.len() < body_start + content_length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = &buf[body_start..(body_start + content_length).min(buf.len())];

    // Handle CORS preflight cleanly for local MCP inspectors
    if method.eq_ignore_ascii_case("OPTIONS") {
        let resp = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization, Mcp-Session-Id\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        stream.write_all(resp.as_bytes()).await?;
        return Ok(());
    }

    let clean_path = path.split('?').next().unwrap_or("/");
    if clean_path == "/health" && method.eq_ignore_ascii_case("GET") {
        send_http_json(
            &mut stream,
            200,
            "OK",
            &json!({ "status": "ok", "server": MCP_SERVER_NAME, "version": MCP_SERVER_VERSION }),
        )
        .await?;
        return Ok(());
    }

    if clean_path != "/mcp" {
        send_http_json(&mut stream, 404, "Not Found", &json!({"error":"use POST /mcp"})).await?;
        return Ok(());
    }

    let cfg = config.read().clone();
    if !check_bearer_auth(&headers, &cfg.auth_token) {
        send_http_json(
            &mut stream,
            401,
            "Unauthorized",
            &json!({"jsonrpc":"2.0","id":null,"error":{"code":-32000,"message":"Unauthorized: missing or invalid Bearer token"}}),
        )
        .await?;
        return Ok(());
    }

    if method.eq_ignore_ascii_case("DELETE") {
        let resp = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        stream.write_all(resp.as_bytes()).await?;
        return Ok(());
    }

    if !method.eq_ignore_ascii_case("POST") {
        send_http_json(&mut stream, 405, "Method Not Allowed", &json!({"error":"POST /mcp required"})).await?;
        return Ok(());
    }

    let req: JsonRpcRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => {
            let err_resp = JsonRpcResponse::err(Value::Null, -32700, format!("Parse error: {e}"), None);
            send_http_json(&mut stream, 400, "Bad Request", &json!(err_resp)).await?;
            return Ok(());
        }
    };

    // JSON-RPC notifications (no `id`) receive 202 Accepted per MCP Streamable HTTP spec
    if req.id.is_none() || req.method.starts_with("notifications/") {
        let resp = "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        stream.write_all(resp.as_bytes()).await?;
        return Ok(());
    }

    let req_id = req.id.unwrap_or(Value::Null);
    let response = dispatch_jsonrpc(req_id, &req.method, req.params, &cfg, backend.as_ref());
    send_http_json(&mut stream, 200, "OK", &json!(response)).await?;
    Ok(())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn send_http_json(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    payload: &Value,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&body).await?;
    stream.flush().await
}

fn dispatch_jsonrpc(
    id: Value,
    method: &str,
    params: Value,
    cfg: &McpServerConfig,
    backend: &dyn McpBackend,
) -> JsonRpcResponse {
    match method {
        "initialize" => JsonRpcResponse::ok(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "prompts": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false }
                },
                "serverInfo": {
                    "name": MCP_SERVER_NAME,
                    "version": MCP_SERVER_VERSION
                }
            }),
        ),
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => JsonRpcResponse::ok(id, json!({ "tools": mcp_tool_definitions(cfg.read_only) })),
        "tools/call" => handle_tool_call(id, params, cfg, backend),
        "prompts/list" => JsonRpcResponse::ok(id, cn_core::note_prompts()),
        "prompts/get" => match cn_core::note_prompt(&params) {
            Some(prompt) => JsonRpcResponse::ok(id, prompt),
            None => JsonRpcResponse::err(id, -32602, "Invalid prompt or topic", None),
        },
        "resources/list" => handle_resources_list(id, cfg, backend),
        "resources/read" => handle_resources_read(id, params, cfg, backend),
        _ => JsonRpcResponse::err(id, -32601, format!("Method not found: {method}"), None),
    }
}

fn mcp_tool_definitions(read_only: bool) -> Value {
    let mut tools = vec![
        json!({
            "name": "list_workspaces",
            "description": "List all unlocked CloudNotes encrypted workspaces accessible to MCP.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "search_notes",
            "description": "Full-text search across encrypted CloudNotes pages, blocks, and attachments (supports Chinese segmentation and Pinyin/initials).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query (Chinese, English, or Pinyin initials)" },
                    "workspace_id": { "type": "string", "description": "Optional workspace ID filter" },
                    "scope": { "type": "string", "enum": ["all", "title_only", "content_only", "attachment_only"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "get_page_tree",
            "description": "Get the hierarchical tree of documents, folders, and multi-view databases in a workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string" }
                },
                "required": ["workspace_id"]
            }
        }),
        json!({
            "name": "read_page",
            "description": "Read a page's metadata, block content (rendered as clean text/Markdown), and incoming backlinks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string" },
                    "page_id": { "type": "string" }
                },
                "required": ["workspace_id", "page_id"]
            }
        }),
        json!({
            "name": "get_backlinks",
            "description": "List all bi-directional backlinks pointing to a target page or block.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string" },
                    "target_page_id": { "type": "string" },
                    "target_block_id": { "type": "string" }
                },
                "required": ["workspace_id", "target_page_id"]
            }
        }),
        json!({
            "name": "list_databases",
            "description": "List all multi-view relational databases in a workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string" }
                },
                "required": ["workspace_id"]
            }
        }),
        json!({
            "name": "query_database",
            "description": "Read a multi-view database's schema (fields, views) and all rows with their structured property values.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string" },
                    "database_id": { "type": "string" }
                },
                "required": ["workspace_id", "database_id"]
            }
        }),
    ];

    if !read_only {
        tools.extend([
            json!({
                "name": "create_page",
                "description": "Create a new document or folder page in a workspace, optionally with initial text lines.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "workspace_id": { "type": "string" },
                        "parent_id": { "type": "string" },
                        "title": { "type": "string" },
                        "icon": { "type": "string", "description": "Optional Emoji icon" },
                        "node_type": { "type": "string", "enum": ["document", "folder"] },
                        "content": { "type": "string", "description": "Optional initial body text (paragraphs separated by blank lines)" }
                    },
                    "required": ["workspace_id", "title"]
                }
            }),
            json!({
                "name": "append_blocks",
                "description": "Append new text/heading/todo/callout blocks to an existing page.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "workspace_id": { "type": "string" },
                        "page_id": { "type": "string" },
                        "blocks": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "block_type": { "type": "string", "enum": ["paragraph", "heading", "bullet_list_item", "todo_item", "callout", "code_block"] },
                                    "text": { "type": "string" },
                                    "level": { "type": "integer", "minimum": 1, "maximum": 3 },
                                    "checked": { "type": "boolean" },
                                    "language": { "type": "string" },
                                    "icon": { "type": "string" }
                                },
                                "required": ["text"]
                            }
                        }
                    },
                    "required": ["workspace_id", "page_id", "blocks"]
                }
            }),
            json!({
                "name": "quick_capture",
                "description": "Quickly append a note to the workspace Inbox or today's Daily Note.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "workspace_id": { "type": "string" },
                        "target": { "type": "string", "enum": ["inbox", "daily_note"] },
                        "text": { "type": "string" }
                    },
                    "required": ["text"]
                }
            }),
            json!({
                "name": "create_database_row",
                "description": "Create a new record (page + structured property values) inside a multi-view database.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "workspace_id": { "type": "string" },
                        "database_id": { "type": "string" },
                        "title": { "type": "string" },
                        "icon": { "type": "string" },
                        "values": { "type": "object", "description": "Map of field_id -> value" }
                    },
                    "required": ["workspace_id", "database_id", "title"]
                }
            }),
            json!({
                "name": "update_database_row",
                "description": "Update title, icon, or structured property values of an existing multi-view database row.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "workspace_id": { "type": "string" },
                        "database_id": { "type": "string" },
                        "row_id": { "type": "string" },
                        "title": { "type": "string" },
                        "icon": { "type": "string" },
                        "values": { "type": "object", "description": "Full or merged map of field_id -> value" }
                    },
                    "required": ["workspace_id", "database_id", "row_id"]
                }
            }),
        ]);
    }

    Value::Array(tools)
}

fn allowed_workspace_set(cfg: &McpServerConfig) -> Option<HashSet<&str>> {
    if cfg.allowed_workspace_ids.is_empty() {
        None
    } else {
        Some(cfg.allowed_workspace_ids.iter().map(|s| s.as_str()).collect())
    }
}

fn check_workspace_allowed(cfg: &McpServerConfig, workspace_id: &str) -> Result<(), JsonRpcError> {
    if let Some(allowed) = allowed_workspace_set(cfg) {
        if !allowed.contains(workspace_id) {
            return Err(JsonRpcError {
                code: -32004,
                message: format!("Workspace '{workspace_id}' is not in MCP allowlist"),
                data: None,
            });
        }
    }
    Ok(())
}

fn map_app_err(err: AppError) -> JsonRpcError {
    match err {
        AppError::ClientLocked { .. } | AppError::NotInitialized => JsonRpcError {
            code: -32001,
            message: "CloudNotes is locked; unlock the app before calling MCP tools".to_string(),
            data: Some(json!({ "error": err })),
        },
        AppError::WorkspaceLocked { workspace_id } => JsonRpcError {
            code: -32002,
            message: format!("Workspace '{workspace_id}' is locked"),
            data: None,
        },
        other => JsonRpcError {
            code: -32010,
            message: other.to_string(),
            data: None,
        },
    }
}

fn tool_text_result(value: Value) -> Value {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

fn handle_tool_call(
    id: Value,
    params: Value,
    cfg: &McpServerConfig,
    backend: &dyn McpBackend,
) -> JsonRpcResponse {
    if let Err(err) = backend.require_unlocked() {
        let e = map_app_err(err);
        return JsonRpcResponse::err(id, e.code, e.message, e.data);
    }

    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

    let is_write = matches!(
        name,
        "create_page"
            | "append_blocks"
            | "quick_capture"
            | "create_database_row"
            | "update_database_row"
    );
    if is_write && cfg.read_only {
        return JsonRpcResponse::err(
            id,
            -32003,
            "CloudNotes MCP server is running in read-only mode",
            None,
        );
    }

    let res: Result<Value, JsonRpcError> = (|| match name {
        "list_workspaces" => {
            let list = backend.list_workspaces().map_err(map_app_err)?;
            let allowed = allowed_workspace_set(cfg);
            let filtered: Vec<_> = list
                .into_iter()
                .filter(|w| !w.is_locked && allowed.as_ref().map_or(true, |set| set.contains(w.id.as_str())))
                .collect();
            Ok(json!({ "workspaces": filtered }))
        }
        "search_notes" => {
            let query_str = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or_else(|| JsonRpcError {
                    code: -32602,
                    message: "missing required parameter 'query'".to_string(),
                    data: None,
                })?;
            let ws_ids = match args.get("workspace_id").and_then(Value::as_str) {
                Some(ws) => {
                    check_workspace_allowed(cfg, ws)?;
                    Some(vec![ws.to_string()])
                }
                None => {
                    if cfg.allowed_workspace_ids.is_empty() {
                        None
                    } else {
                        Some(cfg.allowed_workspace_ids.clone())
                    }
                }
            };
            let scope = match args.get("scope").and_then(Value::as_str) {
                Some("title_only") => SearchScope::TitleOnly,
                Some("content_only") => SearchScope::ContentOnly,
                Some("attachment_only") => SearchScope::AttachmentOnly,
                _ => SearchScope::All,
            };
            let limit = args.get("limit").and_then(Value::as_u64).map(|n| n.clamp(1, 100) as u32);
            let hits = backend
                .search_workspace(SearchQuery {
                    query: query_str.to_string(),
                    workspace_ids: ws_ids,
                    scope,
                    updated_since: None,
                    tag_ids: None,
                    limit,
                })
                .map_err(map_app_err)?;
            Ok(json!({ "hits": hits }))
        }
        "get_page_tree" => {
            let ws = req_str(&args, "workspace_id")?;
            check_workspace_allowed(cfg, ws)?;
            let tree = backend.get_page_tree(ws).map_err(map_app_err)?;
            Ok(json!({ "pages": tree }))
        }
        "read_page" => {
            let ws = req_str(&args, "workspace_id")?;
            let pid = req_str(&args, "page_id")?;
            check_workspace_allowed(cfg, ws)?;
            let page_data = backend.get_page_blocks(ws, pid).map_err(map_app_err)?;
            let backlinks = backend.get_backlinks(ws, pid, None).unwrap_or_default();
            let markdown = render_blocks_as_markdown(&page_data);
            Ok(json!({
                "page": page_data.page,
                "markdown": markdown,
                "blocks": page_data.blocks,
                "backlinks": backlinks
            }))
        }
        "get_backlinks" => {
            let ws = req_str(&args, "workspace_id")?;
            let pid = req_str(&args, "target_page_id")?;
            let bid = args.get("target_block_id").and_then(Value::as_str);
            check_workspace_allowed(cfg, ws)?;
            let backlinks = backend.get_backlinks(ws, pid, bid).map_err(map_app_err)?;
            Ok(json!({ "backlinks": backlinks }))
        }
        "list_databases" => {
            let ws = req_str(&args, "workspace_id")?;
            check_workspace_allowed(cfg, ws)?;
            let dbs = backend.list_databases(ws).map_err(map_app_err)?;
            Ok(json!({ "databases": dbs }))
        }
        "query_database" => {
            let ws = req_str(&args, "workspace_id")?;
            let db_id = req_str(&args, "database_id")?;
            check_workspace_allowed(cfg, ws)?;
            let data = backend.get_database(ws, db_id).map_err(map_app_err)?;
            Ok(json!(data))
        }
        "create_page" => {
            let ws = req_str(&args, "workspace_id")?;
            let title = req_str(&args, "title")?;
            check_workspace_allowed(cfg, ws)?;
            let node_type = match args.get("node_type").and_then(Value::as_str) {
                Some("folder") => NodeType::Folder,
                _ => NodeType::Document,
            };
            let page = backend
                .create_page(CreatePageInput {
                    workspace_id: ws.to_string(),
                    parent_id: args.get("parent_id").and_then(Value::as_str).map(String::from),
                    after_page_id: None,
                    node_type,
                    title: title.to_string(),
                    icon: args.get("icon").and_then(Value::as_str).map(String::from),
                    template_id: None,
                    is_template: Some(false),
                })
                .map_err(map_app_err)?;

            if let Some(content) = args.get("content").and_then(Value::as_str) {
                let mut mutations = Vec::new();
                for (i, para) in content.split("\n\n").filter(|s| !s.trim().is_empty()).enumerate() {
                    let text = para.trim();
                    mutations.push(BlockMutation::UpsertBlock {
                        id: new_id(),
                        parent_id: None,
                        order_key: format!("a{i:04}"),
                        block_type: "paragraph".to_string(),
                        props_json: "{}".to_string(),
                        content_json: json!([{ "type": "text", "text": text }]).to_string(),
                        plain_text: text.to_string(),
                    });
                }
                if !mutations.is_empty() {
                    backend
                        .apply_block_mutations(ApplyBlockMutationsInput {
                            workspace_id: ws.to_string(),
                            page_id: page.id.clone(),
                            mutations,
                        })
                        .map_err(map_app_err)?;
                }
            }

            Ok(json!({ "page": page }))
        }
        "append_blocks" => {
            let ws = req_str(&args, "workspace_id")?;
            let pid = req_str(&args, "page_id")?;
            check_workspace_allowed(cfg, ws)?;
            let existing = backend.get_page_blocks(ws, pid).map_err(map_app_err)?;
            let base_idx = existing.blocks.len();
            let raw_blocks = args
                .get("blocks")
                .and_then(Value::as_array)
                .ok_or_else(|| JsonRpcError {
                    code: -32602,
                    message: "missing required array parameter 'blocks'".to_string(),
                    data: None,
                })?;

            let mut mutations = Vec::with_capacity(raw_blocks.len());
            for (i, item) in raw_blocks.iter().enumerate() {
                let text = item.get("text").and_then(Value::as_str).unwrap_or("");
                let btype = item
                    .get("block_type")
                    .and_then(Value::as_str)
                    .unwrap_or("paragraph");
                let props = match btype {
                    "heading" => json!({ "level": item.get("level").and_then(Value::as_u64).unwrap_or(2).clamp(1, 3) }),
                    "todo_item" => json!({ "checked": item.get("checked").and_then(Value::as_bool).unwrap_or(false) }),
                    "code_block" => json!({ "language": item.get("language").and_then(Value::as_str).unwrap_or("plaintext") }),
                    "callout" => json!({ "icon": item.get("icon").and_then(Value::as_str).unwrap_or("💡"), "bgColor": "blue" }),
                    _ => json!({}),
                };
                mutations.push(BlockMutation::UpsertBlock {
                    id: new_id(),
                    parent_id: None,
                    order_key: format!("z{:04}", base_idx + i),
                    block_type: btype.to_string(),
                    props_json: props.to_string(),
                    content_json: json!([{ "type": "text", "text": text }]).to_string(),
                    plain_text: text.to_string(),
                });
            }

            let count = backend
                .apply_block_mutations(ApplyBlockMutationsInput {
                    workspace_id: ws.to_string(),
                    page_id: pid.to_string(),
                    mutations,
                })
                .map_err(map_app_err)?;
            Ok(json!({ "applied_count": count }))
        }
        "quick_capture" => {
            let text = req_str(&args, "text")?;
            let ws_opt = args.get("workspace_id").and_then(Value::as_str);
            if let Some(ws) = ws_opt {
                check_workspace_allowed(cfg, ws)?;
            }
            let target = match args.get("target").and_then(Value::as_str) {
                Some("daily_note") => QuickCaptureTarget::DailyNote,
                _ => QuickCaptureTarget::Inbox,
            };
            let res = backend
                .quick_capture_append(QuickCaptureInput {
                    workspace_id: ws_opt.map(String::from),
                    target,
                    text: text.to_string(),
                })
                .map_err(map_app_err)?;
            Ok(json!(res))
        }
        "create_database_row" => {
            let ws = req_str(&args, "workspace_id")?;
            let db_id = req_str(&args, "database_id")?;
            let title = req_str(&args, "title")?;
            check_workspace_allowed(cfg, ws)?;
            let values_json = args
                .get("values")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "{}".to_string());
            let row = backend
                .create_database_row(CreateDatabaseRowInput {
                    workspace_id: ws.to_string(),
                    database_id: db_id.to_string(),
                    title: Some(title.to_string()),
                    icon: args.get("icon").and_then(Value::as_str).map(String::from),
                    values_json: Some(values_json),
                })
                .map_err(map_app_err)?;
            Ok(json!({ "row": row }))
        }
        "update_database_row" => {
            let ws = req_str(&args, "workspace_id")?;
            let db_id = req_str(&args, "database_id")?;
            let row_id = req_str(&args, "row_id")?;
            check_workspace_allowed(cfg, ws)?;
            let values_json = args.get("values").map(|v| v.to_string());
            let row = backend
                .update_database_row(UpdateDatabaseRowInput {
                    expected_title: None,
                    workspace_id: ws.to_string(),
                    database_id: db_id.to_string(),
                    row_id: row_id.to_string(),
                    title: args.get("title").and_then(Value::as_str).map(String::from),
                    icon: args.get("icon").and_then(Value::as_str).map(|s| Some(s.to_string())),
                    order_key: None,
                    values_json,
                    changed_field_id: None,
                    expected_value_json: None,
                    resolve_cell_hlcs: None,
                })
                .map_err(map_app_err)?;
            Ok(json!({ "row": row }))
        }
        other => Err(JsonRpcError {
            code: -32601,
            message: format!("Unknown MCP tool: {other}"),
            data: None,
        }),
    })();

    match res {
        Ok(val) => JsonRpcResponse::ok(id, tool_text_result(val)),
        Err(err) => JsonRpcResponse::err(id, err.code, err.message, err.data),
    }
}

fn handle_resources_list(
    id: Value,
    cfg: &McpServerConfig,
    backend: &dyn McpBackend,
) -> JsonRpcResponse {
    if let Err(err) = backend.require_unlocked() {
        let e = map_app_err(err);
        return JsonRpcResponse::err(id, e.code, e.message, e.data);
    }
    let allowed = allowed_workspace_set(cfg);
    let mut resources = vec![json!({
        "uri": "cloudnotes://workspaces",
        "name": "CloudNotes Workspaces",
        "mimeType": "application/json"
    })];
    if let Ok(workspaces) = backend.list_workspaces() {
        for ws in workspaces {
            if ws.is_locked || !allowed.as_ref().map_or(true, |s| s.contains(ws.id.as_str())) {
                continue;
            }
            if let Ok(pages) = backend.get_page_tree(&ws.id) {
                for p in pages.into_iter().take(50) {
                    if !p.is_deleted {
                        resources.push(json!({
                            "uri": format!("cloudnotes://workspace/{}/page/{}", ws.id, p.id),
                            "name": format!("{} {}", p.icon.unwrap_or_else(|| "📄".into()), p.title),
                            "mimeType": "text/markdown"
                        }));
                    }
                }
            }
        }
    }
    JsonRpcResponse::ok(id, json!({ "resources": resources }))
}

fn handle_resources_read(
    id: Value,
    params: Value,
    cfg: &McpServerConfig,
    backend: &dyn McpBackend,
) -> JsonRpcResponse {
    if let Err(err) = backend.require_unlocked() {
        let e = map_app_err(err);
        return JsonRpcResponse::err(id, e.code, e.message, e.data);
    }
    let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
    if uri == "cloudnotes://workspaces" {
        match backend.list_workspaces() {
            Ok(list) => {
                let allowed = allowed_workspace_set(cfg);
                let filtered: Vec<_> = list
                    .into_iter()
                    .filter(|w| !w.is_locked && allowed.as_ref().map_or(true, |s| s.contains(w.id.as_str())))
                    .collect();
                return JsonRpcResponse::ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": serde_json::to_string_pretty(&filtered).unwrap_or_default()
                        }]
                    }),
                );
            }
            Err(err) => {
                let e = map_app_err(err);
                return JsonRpcResponse::err(id, e.code, e.message, e.data);
            }
        }
    }

    if let Some(rest) = uri.strip_prefix("cloudnotes://workspace/") {
        if let Some((ws_id, page_id)) = rest.split_once("/page/") {
            if let Err(e) = check_workspace_allowed(cfg, ws_id) {
                return JsonRpcResponse::err(id, e.code, e.message, e.data);
            }
            match backend.get_page_blocks(ws_id, page_id) {
                Ok(page_data) => {
                    let md = render_blocks_as_markdown(&page_data);
                    return JsonRpcResponse::ok(
                        id,
                        json!({
                            "contents": [{
                                "uri": uri,
                                "mimeType": "text/markdown",
                                "text": md
                            }]
                        }),
                    );
                }
                Err(err) => {
                    let e = map_app_err(err);
                    return JsonRpcResponse::err(id, e.code, e.message, e.data);
                }
            }
        }
    }

    JsonRpcResponse::err(id, -32602, format!("Unsupported resource URI: {uri}"), None)
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, JsonRpcError> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| JsonRpcError {
            code: -32602,
            message: format!("missing required parameter '{key}'"),
            data: None,
        })
}

fn render_blocks_as_markdown(data: &PageBlocksResponse) -> String {
    let mut lines = Vec::new();
    let icon_prefix = data
        .page
        .icon
        .as_deref()
        .map(|i| format!("{i} "))
        .unwrap_or_default();
    lines.push(format!("# {icon_prefix}{}", data.page.title));
    lines.push(String::new());
    for blk in &data.blocks {
        if blk.is_deleted {
            continue;
        }
        let text = blk.plain_text.trim();
        match blk.block_type.as_str() {
            "heading" => {
                let level = serde_json::from_str::<Value>(&blk.props_json)
                    .ok()
                    .and_then(|v| v.get("level").and_then(Value::as_u64))
                    .unwrap_or(2)
                    .clamp(1, 3) as usize;
                lines.push(format!("{} {text}", "#".repeat(level)));
            }
            "bullet_list_item" => lines.push(format!("- {text}")),
            "ordered_list_item" => lines.push(format!("1. {text}")),
            "todo_item" => {
                let checked = serde_json::from_str::<Value>(&blk.props_json)
                    .ok()
                    .and_then(|v| v.get("checked").and_then(Value::as_bool))
                    .unwrap_or(false);
                lines.push(format!("- [{}] {text}", if checked { "x" } else { " " }));
            }
            "quote" | "callout" => lines.push(format!("> {text}")),
            "code_block" => {
                let lang = serde_json::from_str::<Value>(&blk.props_json)
                    .ok()
                    .and_then(|v| v.get("language").and_then(Value::as_str).map(String::from))
                    .unwrap_or_default();
                lines.push(format!("```{lang}\n{text}\n```"));
            }
            "divider" => lines.push("---".to_string()),
            _ => {
                if !text.is_empty() {
                    lines.push(text.to_string());
                }
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use cn_core::LockMode;

    struct FakeBackend {
        locked: RwLock<bool>,
    }

    impl McpBackend for FakeBackend {
        fn require_unlocked(&self) -> AppResult<()> {
            if *self.locked.read() {
                Err(AppError::ClientLocked { mode: LockMode::Quick })
            } else {
                Ok(())
            }
        }
        fn list_workspaces(&self) -> AppResult<Vec<WorkspaceSummary>> {
            self.require_unlocked()?;
            Ok(vec![WorkspaceSummary {
                id: "ws-1".into(),
                name: "个人知识库".into(),
                icon: "📓".into(),
                accent_color: "#2563eb".into(),
                local_path: "/mock".into(),
                key_mode: cn_core::KeyMode::SharedMaster,
                is_locked: false,
                is_encrypted: true,
                sync_provider: cn_core::SyncProviderKind::None,
                sync_state: cn_core::SyncStateKind::Idle,
                disk_usage_bytes: 1024,
                created_at: 0,
                updated_at: 0,
            }])
        }
        fn get_page_tree(&self, _ws: &str) -> AppResult<Vec<PageNode>> { Ok(vec![]) }
        fn get_page_blocks(&self, _ws: &str, _pid: &str) -> AppResult<PageBlocksResponse> {
            Err(AppError::NotFound("none".into()))
        }
        fn get_backlinks(&self, _ws: &str, _pid: &str, _bid: Option<&str>) -> AppResult<Vec<BacklinkItem>> { Ok(vec![]) }
        fn search_workspace(&self, _q: SearchQuery) -> AppResult<Vec<SearchHit>> { Ok(vec![]) }
        fn create_page(&self, _input: CreatePageInput) -> AppResult<PageMeta> {
            Err(AppError::InvalidInput("stub".into()))
        }
        fn apply_block_mutations(&self, _input: ApplyBlockMutationsInput) -> AppResult<u32> { Ok(0) }
        fn quick_capture_append(&self, _input: QuickCaptureInput) -> AppResult<QuickCaptureResult> {
            Ok(QuickCaptureResult { queued_blind: false, page_id: Some("p1".into()), block_id: Some("b1".into()) })
        }
        fn list_databases(&self, _ws: &str) -> AppResult<Vec<DatabaseMeta>> { Ok(vec![]) }
        fn get_database(&self, _ws: &str, _db_id: &str) -> AppResult<DatabaseFullData> {
            Err(AppError::NotFound("none".into()))
        }
        fn create_database_row(&self, _input: CreateDatabaseRowInput) -> AppResult<DatabaseRowItem> {
            Err(AppError::InvalidInput("stub".into()))
        }
        fn update_database_row(&self, _input: UpdateDatabaseRowInput) -> AppResult<DatabaseRowItem> {
            Err(AppError::InvalidInput("stub".into()))
        }
    }

    #[tokio::test]
    async fn mcp_http_auth_lock_gate_and_readonly_enforcement() {
        let backend = Arc::new(FakeBackend { locked: RwLock::new(false) });
        let token = generate_mcp_auth_token();
        let handle = McpServerHandle::new(McpServerConfig::default(), backend.clone());

        let status = handle
            .apply_config(McpServerConfig {
                enabled: true,
                port: 0, // ephemeral free port
                auth_token: token.clone(),
                read_only: true,
                allowed_workspace_ids: vec![],
            })
            .await
            .unwrap();
        assert!(status.running);

        let client = reqwest::Client::new();

        // 1. Missing token -> 401
        let unauth = client
            .post(&status.endpoint_url)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize"}))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), 401);

        // 2. Valid token initialize + tools/list + list_workspaces -> 200 OK
        let init_res: Value = client
            .post(&status.endpoint_url)
            .bearer_auth(&token)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize"}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(init_res["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);

        let ws_res: Value = client
            .post(&status.endpoint_url)
            .bearer_auth(&token)
            .json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_workspaces","arguments":{}}}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(ws_res["result"]["content"][0]["text"].as_str().unwrap().contains("个人知识库"));

        // 3. Read-only blocks write tools -> -32003
        let ro_res: Value = client
            .post(&status.endpoint_url)
            .bearer_auth(&token)
            .json(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"quick_capture","arguments":{"text":"hi"}}}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ro_res["error"]["code"], -32003);

        // 4. ClientLocked blocks ALL tools -> -32001
        *backend.locked.write() = true;
        let locked_res: Value = client
            .post(&status.endpoint_url)
            .bearer_auth(&token)
            .json(&json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_workspaces","arguments":{}}}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(locked_res["error"]["code"], -32001);

        handle.stop();
    }
}
