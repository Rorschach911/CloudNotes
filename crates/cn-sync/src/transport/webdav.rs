//! WebDAV `SyncTransport` (Nutstore / Nextcloud / Synology / Alist compatible).
//!
//! Features:
//! - HTTP Basic Auth
//! - Cached recursive `MKCOL` parent directory creation before `PUT`
//! - Optional `If-None-Match: *` on `PUT`
//! - `GET`, `GET` with `Range: bytes=start-end`, `HEAD`, `DELETE`
//! - `PROPFIND` (`Depth: 1`) XML multistatus parsing via `quick-xml`
//! - `test_connection()` health probe

use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use bytes::Bytes;
use cn_core::{AppError, AppResult, ObjectEntry, ObjectMeta, SyncTransport};
use parking_lot::RwLock;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::{Client, Method, StatusCode};
use url::Url;

/// RFC 3986 unreserved characters allowed in WebDAV path segments.
const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<D:propfind xmlns:D="DAV:">
  <D:prop>
    <D:resourcetype/>
    <D:getcontentlength/>
    <D:getetag/>
    <D:getlastmodified/>
  </D:prop>
</D:propfind>"#;

#[derive(Debug, Clone)]
pub struct WebDavConfig {
    pub endpoint: String,
    pub username: String,
    pub password: String,
}

pub struct WebDavTransport {
    client: Client,
    base_url: Url,
    base_path_prefix: String,
    auth_header: String,
    created_dirs: RwLock<HashSet<String>>,
}

impl WebDavTransport {
    pub fn new(config: WebDavConfig) -> AppResult<Self> {
        let trimmed = config.endpoint.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "WebDAV endpoint must not be empty".into(),
            ));
        }
        let with_slash = if trimmed.ends_with('/') {
            trimmed.to_string()
        } else {
            format!("{trimmed}/")
        };
        let base_url = Url::parse(&with_slash)
            .map_err(|e| AppError::InvalidInput(format!("invalid WebDAV endpoint URL: {e}")))?;

        let base_path_prefix = base_url.path().trim_matches('/').to_string();
        let token = BASE64.encode(format!("{}:{}", config.username, config.password));
        let auth_header = format!("Basic {token}");

        let client = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| AppError::SyncTransportError(format!("failed to build HTTP client: {e}")))?;

        Ok(Self {
            client,
            base_url,
            base_path_prefix,
            auth_header,
            created_dirs: RwLock::new(HashSet::new()),
        })
    }

    fn build_url(&self, path: &str, trailing_slash: bool) -> AppResult<Url> {
        let mut url = self.base_url.clone();
        let mut encoded_segments: Vec<String> = Vec::new();
        for seg in self.base_url.path().split('/').filter(|s| !s.is_empty()) {
            encoded_segments.push(seg.to_string());
        }
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            encoded_segments.push(utf8_percent_encode(seg, PATH_SEGMENT_ENCODE_SET).to_string());
        }
        let mut full_path = format!("/{}", encoded_segments.join("/"));
        if trailing_slash && !full_path.ends_with('/') {
            full_path.push('/');
        }
        url.set_path(&full_path);
        Ok(url)
    }

    /// Recursively create parent directories via `MKCOL`.
    async fn ensure_parent_dirs(&self, object_path: &str) -> AppResult<()> {
        let trimmed = object_path.trim_matches('/');
        let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() <= 1 {
            return Ok(());
        }

        let mkcol = Method::from_bytes(b"MKCOL")
            .map_err(|e| AppError::SyncTransportError(e.to_string()))?;

        let mut acc = String::new();
        for dir_part in &parts[..parts.len() - 1] {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(dir_part);

            if self.created_dirs.read().contains(&acc) {
                continue;
            }

            let url = self.build_url(&acc, true)?;
            let resp = self
                .client
                .request(mkcol.clone(), url)
                .header("Authorization", &self.auth_header)
                .send()
                .await
                .map_err(|e| AppError::SyncTransportError(format!("WebDAV MKCOL failed: {e}")))?;

            let status = resp.status();
            // 201 Created, 405 Method Not Allowed (already exists), 301/302 (exists with slash), 200/204
            if status.is_success()
                || status == StatusCode::METHOD_NOT_ALLOWED
                || status == StatusCode::MOVED_PERMANENTLY
                || status == StatusCode::FOUND
            {
                self.created_dirs.write().insert(acc.clone());
            } else if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                return Err(AppError::SyncTransportError(format!(
                    "WebDAV MKCOL unauthorized ({status}) for '{acc}'"
                )));
            } else if status == StatusCode::CONFLICT {
                // Some servers return 409 when an intermediate already exists or parent missing
                return Err(AppError::SyncTransportError(format!(
                    "WebDAV MKCOL conflict (409) for '{acc}'"
                )));
            } else {
                return Err(AppError::SyncTransportError(format!(
                    "WebDAV MKCOL failed with HTTP {status} for '{acc}'"
                )));
            }
        }

        Ok(())
    }

    /// Verify WebDAV endpoint connectivity and credentials (`PROPFIND Depth: 0`).
    pub async fn test_connection(&self) -> AppResult<()> {
        let propfind = Method::from_bytes(b"PROPFIND")
            .map_err(|e| AppError::SyncTransportError(e.to_string()))?;
        let resp = self
            .client
            .request(propfind, self.base_url.clone())
            .header("Authorization", &self.auth_header)
            .header("Depth", "0")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(PROPFIND_BODY)
            .send()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("WebDAV connection failed: {e}")))?;

        let status = resp.status();
        if status.is_success() || status == StatusCode::MULTI_STATUS {
            Ok(())
        } else {
            Err(AppError::SyncTransportError(format!(
                "WebDAV test_connection rejected with HTTP {status}"
            )))
        }
    }
}

#[async_trait]
impl SyncTransport for WebDavTransport {
    async fn put_object(
        &self,
        path: &str,
        data: Bytes,
        if_none_match: bool,
    ) -> Result<(), AppError> {
        let norm = path.trim_start_matches('/');
        self.ensure_parent_dirs(norm).await?;
        let url = self.build_url(norm, false)?;

        let mut req = self
            .client
            .put(url)
            .header("Authorization", &self.auth_header)
            .header("Content-Type", "application/octet-stream")
            .body(data);
        if if_none_match {
            req = req.header("If-None-Match", "*");
        }

        let resp = req
            .send()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("WebDAV PUT failed: {e}")))?;

        let status = resp.status();
        if status.is_success() {
            Ok(())
        } else {
            Err(AppError::SyncTransportError(format!(
                "WebDAV PUT '{norm}' returned HTTP {status}"
            )))
        }
    }

    async fn get_object(&self, path: &str) -> Result<Option<Bytes>, AppError> {
        let norm = path.trim_start_matches('/');
        let url = self.build_url(norm, false)?;
        let resp = self
            .client
            .get(url)
            .header("Authorization", &self.auth_header)
            .send()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("WebDAV GET failed: {e}")))?;

        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(AppError::SyncTransportError(format!(
                "WebDAV GET '{norm}' returned HTTP {status}"
            )));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("WebDAV GET read failed: {e}")))?;
        Ok(Some(body))
    }

    async fn get_object_range(&self, path: &str, start: u64, end: u64) -> Result<Bytes, AppError> {
        let norm = path.trim_start_matches('/');
        let url = self.build_url(norm, false)?;
        let resp = self
            .client
            .get(url)
            .header("Authorization", &self.auth_header)
            .header("Range", format!("bytes={start}-{end}"))
            .send()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("WebDAV Range GET failed: {e}")))?;

        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Err(AppError::NotFound(format!("remote object '{norm}' not found")));
        }
        if status != StatusCode::PARTIAL_CONTENT && status != StatusCode::OK {
            return Err(AppError::SyncTransportError(format!(
                "WebDAV Range GET '{norm}' returned HTTP {status}"
            )));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("WebDAV Range read failed: {e}")))?;
        if status == StatusCode::OK {
            // Server ignored Range header; slice locally
            let s = start as usize;
            if s >= bytes.len() || start > end {
                return Err(AppError::InvalidInput("range out of bounds".into()));
            }
            let e = (end as usize).min(bytes.len().saturating_sub(1));
            return Ok(bytes.slice(s..=e));
        }
        Ok(bytes)
    }

    async fn head_object(&self, path: &str) -> Result<Option<ObjectMeta>, AppError> {
        let norm = path.trim_start_matches('/');
        let url = self.build_url(norm, false)?;
        let resp = self
            .client
            .head(url)
            .header("Authorization", &self.auth_header)
            .send()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("WebDAV HEAD failed: {e}")))?;

        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(AppError::SyncTransportError(format!(
                "WebDAV HEAD '{norm}' returned HTTP {status}"
            )));
        }

        let size = resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let last_modified = resp
            .headers()
            .get(reqwest::header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| chrono::DateTime::parse_from_rfc2822(s).ok())
            .map(|dt| dt.timestamp_millis());

        Ok(Some(ObjectMeta {
            path: norm.to_string(),
            size,
            etag,
            last_modified,
        }))
    }

    async fn list_prefix(&self, prefix: &str) -> Result<Vec<ObjectEntry>, AppError> {
        let norm = prefix.trim_matches('/');
        let url = self.build_url(norm, true)?;
        let propfind = Method::from_bytes(b"PROPFIND")
            .map_err(|e| AppError::SyncTransportError(e.to_string()))?;

        let resp = self
            .client
            .request(propfind, url)
            .header("Authorization", &self.auth_header)
            .header("Depth", "1")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(PROPFIND_BODY)
            .send()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("WebDAV PROPFIND failed: {e}")))?;

        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if status != StatusCode::MULTI_STATUS && !status.is_success() {
            return Err(AppError::SyncTransportError(format!(
                "WebDAV PROPFIND '{norm}' returned HTTP {status}"
            )));
        }
        let xml = resp.text().await.map_err(|e| {
            AppError::SyncTransportError(format!("WebDAV PROPFIND read body failed: {e}"))
        })?;
        parse_propfind_xml(&xml, &self.base_path_prefix, norm)
    }

    async fn delete_object(&self, path: &str) -> Result<(), AppError> {
        let norm = path.trim_start_matches('/');
        let url = self.build_url(norm, false)?;
        let resp = self
            .client
            .delete(url)
            .header("Authorization", &self.auth_header)
            .send()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("WebDAV DELETE failed: {e}")))?;

        let status = resp.status();
        if status.is_success() || status == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(AppError::SyncTransportError(format!(
                "WebDAV DELETE '{norm}' returned HTTP {status}"
            )))
        }
    }
}

/// Strip XML namespace prefix (e.g. `D:response` / `d:href` -> `response` / `href`).
fn local_xml_name(raw: &[u8]) -> &[u8] {
    match raw.iter().rposition(|&b| b == b':') {
        Some(idx) => &raw[idx + 1..],
        None => raw,
    }
}

/// Parse a WebDAV `PROPFIND` (`Depth: 1`) `multistatus` XML response into [`ObjectEntry`] items.
///
/// Handles arbitrary DAV namespace prefixes (`D:`, `d:`, `DAV:`, or unprefixed), full or relative
/// `<href>` values, percent-encoded paths, and filters out the requested collection itself.
pub fn parse_propfind_xml(
    xml: &str,
    base_path_prefix: &str,
    requested_prefix: &str,
) -> AppResult<Vec<ObjectEntry>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut entries = Vec::new();
    let mut in_response = false;
    let mut in_href = false;
    let mut in_content_length = false;
    let mut in_resourcetype = false;

    let mut cur_href = String::new();
    let mut cur_size: u64 = 0;
    let mut cur_is_dir = false;

    let base_trimmed = base_path_prefix.trim_matches('/');
    let req_trimmed = requested_prefix.trim_matches('/');

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let qname = e.name();
                let name = local_xml_name(qname.as_ref());
                if name.eq_ignore_ascii_case(b"response") {
                    in_response = true;
                    cur_href.clear();
                    cur_size = 0;
                    cur_is_dir = false;
                } else if in_response {
                    if name.eq_ignore_ascii_case(b"href") {
                        in_href = true;
                    } else if name.eq_ignore_ascii_case(b"getcontentlength") {
                        in_content_length = true;
                    } else if name.eq_ignore_ascii_case(b"resourcetype") {
                        in_resourcetype = true;
                    } else if in_resourcetype && name.eq_ignore_ascii_case(b"collection") {
                        cur_is_dir = true;
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                let qname = e.name();
                let name = local_xml_name(qname.as_ref());
                if in_response && in_resourcetype && name.eq_ignore_ascii_case(b"collection") {
                    cur_is_dir = true;
                }
            }
            Ok(Event::Text(e)) => {
                if in_href {
                    let txt = e.unescape().map_err(|err| {
                        AppError::SyncTransportError(format!("WebDAV XML unescape error: {err}"))
                    })?;
                    cur_href.push_str(&txt);
                } else if in_content_length {
                    if let Ok(txt) = e.unescape() {
                        if let Ok(sz) = txt.trim().parse::<u64>() {
                            cur_size = sz;
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let qname = e.name();
                let name = local_xml_name(qname.as_ref());
                if name.eq_ignore_ascii_case(b"href") {
                    in_href = false;
                } else if name.eq_ignore_ascii_case(b"getcontentlength") {
                    in_content_length = false;
                } else if name.eq_ignore_ascii_case(b"resourcetype") {
                    in_resourcetype = false;
                } else if name.eq_ignore_ascii_case(b"response") && in_response {
                    in_response = false;
                    if let Some(rel_path) = normalize_dav_href(&cur_href, base_trimmed) {
                        let is_dir = cur_is_dir || cur_href.ends_with('/');
                        let rel_clean = rel_path.trim_matches('/');
                        // Skip the collection itself returned by PROPFIND Depth: 1
                        if !rel_clean.is_empty() && rel_clean != req_trimmed {
                            let final_path = if is_dir {
                                format!("{rel_clean}/")
                            } else {
                                rel_clean.to_string()
                            };
                            entries.push(ObjectEntry {
                                path: final_path,
                                size: cur_size,
                                is_dir,
                            });
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(AppError::SyncTransportError(format!(
                    "WebDAV PROPFIND XML parse error: {e}"
                )));
            }
            _ => {}
        }
    }

    Ok(entries)
}

fn normalize_dav_href(href: &str, base_path_prefix: &str) -> Option<String> {
    let trimmed = href.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path_part = if let Ok(url) = Url::parse(trimmed) {
        url.path().to_string()
    } else {
        trimmed.split('?').next().unwrap_or(trimmed).to_string()
    };
    let decoded = percent_decode_str(&path_part).decode_utf8_lossy().into_owned();
    let stripped = decoded.trim_start_matches('/');
    let rel = if base_path_prefix.is_empty() {
        stripped
    } else if let Some(after) = stripped.strip_prefix(base_path_prefix) {
        after.trim_start_matches('/')
    } else {
        stripped
    };
    Some(rel.to_string())
}
