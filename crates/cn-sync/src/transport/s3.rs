//! Pure-Rust S3-compatible `SyncTransport` with AWS Signature V4 signing.
//!
//! Compatible with Aliyun OSS, Tencent COS, Cloudflare R2, MinIO, and AWS S3.
//! Supports both path-style (`https://endpoint/bucket/key`) and virtual-host style
//! (`https://bucket.endpoint/key`).

use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use cn_core::{AppError, AppResult, ObjectEntry, ObjectMeta, SyncTransport};
use hmac::{Hmac, Mac};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method, StatusCode};
use sha2::{Digest, Sha256};
use url::Url;

type HmacSha256 = Hmac<Sha256>;

/// AWS SigV4 URI encoding set: everything except RFC 3986 unreserved `A-Za-z0-9-_.~`
const AWS_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

const AWS_PATH_ENCODE_SET: &AsciiSet = &AWS_ENCODE_SET.remove(b'/');

#[derive(Debug, Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    /// `None` = auto-detect (path-style for localhost/IP/explicit ports/MinIO; virtual-host for OSS/COS/R2/AWS).
    pub force_path_style: Option<bool>,
}

/// Parsed page of a `ListObjectsV2` XML response.
#[derive(Debug, Clone)]
pub struct ListObjectsV2Page {
    pub entries: Vec<ObjectEntry>,
    pub is_truncated: bool,
    pub next_continuation_token: Option<String>,
}

/// Output of AWS Signature V4 signing for a single HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedV4Headers {
    pub authorization: String,
    pub x_amz_date: String,
    pub x_amz_content_sha256: String,
    pub canonical_request: String,
    pub string_to_sign: String,
    pub signature: String,
}

pub struct S3Transport {
    client: Client,
    endpoint_url: Url,
    bucket: String,
    region: String,
    access_key_id: String,
    secret_access_key: String,
    path_style: bool,
}

impl S3Transport {
    pub fn new(config: S3Config) -> AppResult<Self> {
        let endpoint = config.endpoint.trim();
        let bucket = config.bucket.trim();
        if endpoint.is_empty() {
            return Err(AppError::InvalidInput("S3 endpoint must not be empty".into()));
        }
        if bucket.is_empty() {
            return Err(AppError::InvalidInput("S3 bucket must not be empty".into()));
        }
        if config.access_key_id.trim().is_empty() || config.secret_access_key.is_empty() {
            return Err(AppError::InvalidInput(
                "S3 access_key_id and secret_access_key are required".into(),
            ));
        }
        let endpoint_url = Url::parse(endpoint)
            .map_err(|e| AppError::InvalidInput(format!("invalid S3 endpoint URL: {e}")))?;
        let region = if config.region.trim().is_empty() {
            "us-east-1".to_string()
        } else {
            config.region.trim().to_string()
        };

        let path_style = config
            .force_path_style
            .unwrap_or_else(|| should_use_path_style(&endpoint_url, bucket));

        let client = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| AppError::SyncTransportError(format!("failed to build HTTP client: {e}")))?;

        Ok(Self {
            client,
            endpoint_url,
            bucket: bucket.to_string(),
            region,
            access_key_id: config.access_key_id,
            secret_access_key: config.secret_access_key,
            path_style,
        })
    }

    /// Build the `(host_header, canonical_path, full_url)` for an object key (or empty key for bucket ops).
    fn resolve_target(
        &self,
        object_key: &str,
        query: &[(&str, &str)],
    ) -> AppResult<(String, String, Url)> {
        let mut url = self.endpoint_url.clone();
        let key_trimmed = object_key.trim_start_matches('/');

        let encoded_key = if key_trimmed.is_empty() {
            String::new()
        } else {
            aws_uri_encode_path(key_trimmed)
        };

        let canonical_path = if self.path_style {
            let enc_bucket = aws_uri_encode(&self.bucket);
            if encoded_key.is_empty() {
                format!("/{enc_bucket}")
            } else {
                format!("/{enc_bucket}/{encoded_key}")
            }
        } else {
            // Virtual-host style: prepend `<bucket>.` unless host already starts with `<bucket>.`
            let orig_host = url
                .host_str()
                .ok_or_else(|| AppError::InvalidInput("S3 endpoint missing host".into()))?
                .to_string();
            let vhost_prefix = format!("{}.", self.bucket);
            if !orig_host.starts_with(&vhost_prefix) {
                let new_host = format!("{}.{orig_host}", self.bucket);
                url.set_host(Some(&new_host)).map_err(|e| {
                    AppError::InvalidInput(format!("failed to form virtual host '{new_host}': {e}"))
                })?;
            }
            if encoded_key.is_empty() {
                "/".to_string()
            } else {
                format!("/{encoded_key}")
            }
        };

        url.set_path(&canonical_path);
        if !query.is_empty() {
            let qs = canonical_query_string(query);
            url.set_query(Some(&qs));
        } else {
            url.set_query(None);
        }

        let host = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_string(),
        };

        Ok((host, canonical_path, url))
    }

    async fn send_signed(
        &self,
        method: Method,
        object_key: &str,
        query: &[(&str, &str)],
        extra_headers: &[(&str, &str)],
        body: Bytes,
    ) -> AppResult<reqwest::Response> {
        let (host, canonical_path, url) = self.resolve_target(object_key, query)?;
        let now = Utc::now();
        let signed = sign_v4_with_timestamp(
            method.as_str(),
            &canonical_path,
            query,
            &host,
            extra_headers,
            &body,
            &self.access_key_id,
            &self.secret_access_key,
            &self.region,
            "s3",
            now,
        );

        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("x-amz-date"),
            HeaderValue::from_str(&signed.x_amz_date)
                .map_err(|e| AppError::SyncTransportError(e.to_string()))?,
        );
        headers.insert(
            HeaderName::from_static("x-amz-content-sha256"),
            HeaderValue::from_str(&signed.x_amz_content_sha256)
                .map_err(|e| AppError::SyncTransportError(e.to_string()))?,
        );
        headers.insert(
            reqwest::header::AUTHORIZATION,
            HeaderValue::from_str(&signed.authorization)
                .map_err(|e| AppError::SyncTransportError(e.to_string()))?,
        );
        for (k, v) in extra_headers {
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|e| AppError::InvalidInput(format!("invalid header name '{k}': {e}")))?;
            let val = HeaderValue::from_str(v)
                .map_err(|e| AppError::InvalidInput(format!("invalid header value '{v}': {e}")))?;
            headers.insert(name, val);
        }

        self.client
            .request(method, url)
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("S3 HTTP request failed: {e}")))
    }

    /// Verify S3 endpoint, bucket, and SigV4 credentials (`ListObjectsV2` with `max-keys=1`).
    pub async fn test_connection(&self) -> AppResult<()> {
        let resp = self
            .send_signed(
                Method::GET,
                "",
                &[("list-type", "2"), ("max-keys", "1")],
                &[],
                Bytes::new(),
            )
            .await?;
        let status = resp.status();
        if status.is_success() {
            Ok(())
        } else {
            let body = resp.text().await.unwrap_or_default();
            Err(AppError::SyncTransportError(format!(
                "S3 test_connection failed with HTTP {status}: {body}"
            )))
        }
    }
}

#[async_trait]
impl SyncTransport for S3Transport {
    async fn put_object(
        &self,
        path: &str,
        data: Bytes,
        if_none_match: bool,
    ) -> Result<(), AppError> {
        let key = path.trim_start_matches('/');
        let mut extra: Vec<(&str, &str)> = vec![("content-type", "application/octet-stream")];
        if if_none_match {
            extra.push(("if-none-match", "*"));
        }
        let resp = self
            .send_signed(Method::PUT, key, &[], &extra, data)
            .await?;
        let status = resp.status();
        if status.is_success() {
            Ok(())
        } else {
            let body = resp.text().await.unwrap_or_default();
            Err(AppError::SyncTransportError(format!(
                "S3 PUT '{key}' failed with HTTP {status}: {body}"
            )))
        }
    }

    async fn get_object(&self, path: &str) -> Result<Option<Bytes>, AppError> {
        let key = path.trim_start_matches('/');
        let resp = self
            .send_signed(Method::GET, key, &[], &[], Bytes::new())
            .await?;
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(AppError::SyncTransportError(format!(
                "S3 GET '{key}' failed with HTTP {status}: {body}"
            )));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("S3 GET read failed: {e}")))?;
        Ok(Some(bytes))
    }

    async fn get_object_range(&self, path: &str, start: u64, end: u64) -> Result<Bytes, AppError> {
        let key = path.trim_start_matches('/');
        let range_val = format!("bytes={start}-{end}");
        let resp = self
            .send_signed(Method::GET, key, &[], &[("range", &range_val)], Bytes::new())
            .await?;
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Err(AppError::NotFound(format!("S3 object '{key}' not found")));
        }
        if status != StatusCode::PARTIAL_CONTENT && status != StatusCode::OK {
            let body = resp.text().await.unwrap_or_default();
            return Err(AppError::SyncTransportError(format!(
                "S3 Range GET '{key}' failed with HTTP {status}: {body}"
            )));
        }
        resp.bytes()
            .await
            .map_err(|e| AppError::SyncTransportError(format!("S3 Range read failed: {e}")))
    }

    async fn head_object(&self, path: &str) -> Result<Option<ObjectMeta>, AppError> {
        let key = path.trim_start_matches('/');
        let resp = self
            .send_signed(Method::HEAD, key, &[], &[], Bytes::new())
            .await?;
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(AppError::SyncTransportError(format!(
                "S3 HEAD '{key}' failed with HTTP {status}"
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
            path: key.to_string(),
            size,
            etag,
            last_modified,
        }))
    }

    async fn list_prefix(&self, prefix: &str) -> Result<Vec<ObjectEntry>, AppError> {
        let norm_prefix = prefix.trim_start_matches('/');
        let mut all_entries = Vec::new();
        let mut token: Option<String> = None;

        loop {
            let mut query: Vec<(&str, &str)> = vec![("list-type", "2")];
            if !norm_prefix.is_empty() {
                query.push(("prefix", norm_prefix));
            }
            if let Some(ref t) = token {
                query.push(("continuation-token", t.as_str()));
            }

            let resp = self
                .send_signed(Method::GET, "", &query, &[], Bytes::new())
                .await?;
            let status = resp.status();
            if status == StatusCode::NOT_FOUND {
                return Ok(Vec::new());
            }
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(AppError::SyncTransportError(format!(
                    "S3 ListObjectsV2 failed with HTTP {status}: {body}"
                )));
            }
            let xml = resp.text().await.map_err(|e| {
                AppError::SyncTransportError(format!("S3 ListObjectsV2 body read failed: {e}"))
            })?;
            let page = parse_list_objects_v2_xml(&xml)?;
            all_entries.extend(page.entries);

            if page.is_truncated {
                match page.next_continuation_token {
                    Some(next) if !next.is_empty() => token = Some(next),
                    _ => break,
                }
            } else {
                break;
            }
        }

        Ok(all_entries)
    }

    async fn delete_object(&self, path: &str) -> Result<(), AppError> {
        let key = path.trim_start_matches('/');
        let resp = self
            .send_signed(Method::DELETE, key, &[], &[], Bytes::new())
            .await?;
        let status = resp.status();
        if status.is_success() || status == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            let body = resp.text().await.unwrap_or_default();
            Err(AppError::SyncTransportError(format!(
                "S3 DELETE '{key}' failed with HTTP {status}: {body}"
            )))
        }
    }
}

/// Auto-detect whether to use path-style addressing:
/// - Path-style for IP addresses, `localhost`, custom non-default ports (e.g. MinIO `:9000`),
///   or Cloudflare R2 endpoints (`*.r2.cloudflarestorage.com`).
/// - Virtual-host style for Aliyun OSS (`aliyuncs.com`), Tencent COS (`myqcloud.com`),
///   and standard AWS S3 (`amazonaws.com`).
pub fn should_use_path_style(endpoint: &Url, bucket: &str) -> bool {
    let Some(host) = endpoint.host_str() else {
        return true;
    };
    if host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok()
        || endpoint.port().is_some()
        || host.ends_with(".r2.cloudflarestorage.com")
    {
        return true;
    }
    if host.starts_with(&format!("{bucket}.")) {
        return false;
    }
    if host.ends_with(".aliyuncs.com")
        || host.ends_with(".myqcloud.com")
        || host.ends_with(".amazonaws.com")
    {
        return false;
    }
    true
}

/// RFC 3986 percent-encoding for AWS SigV4 query params and single path segments.
pub fn aws_uri_encode(input: &str) -> String {
    utf8_percent_encode(input, AWS_ENCODE_SET).to_string()
}

/// RFC 3986 percent-encoding for AWS SigV4 canonical URI path (preserves `/`).
pub fn aws_uri_encode_path(input: &str) -> String {
    utf8_percent_encode(input, AWS_PATH_ENCODE_SET).to_string()
}

/// Build AWS SigV4 sorted canonical query string.
pub fn canonical_query_string(params: &[(&str, &str)]) -> String {
    let mut encoded: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| (aws_uri_encode(k), aws_uri_encode(v)))
        .collect();
    encoded.sort();
    encoded
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac =
        <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC-SHA256 accepts any key length");
    mac.update(data);
    let out = mac.finalize().into_bytes();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

/// Pure deterministic AWS Signature V4 signing function.
#[allow(clippy::too_many_arguments)]
pub fn sign_v4_with_timestamp(
    method: &str,
    canonical_uri: &str,
    query: &[(&str, &str)],
    host: &str,
    extra_headers: &[(&str, &str)],
    payload: &[u8],
    access_key_id: &str,
    secret_access_key: &str,
    region: &str,
    service: &str,
    timestamp: DateTime<Utc>,
) -> SignedV4Headers {
    let amz_date = timestamp.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = timestamp.format("%Y%m%d").to_string();
    let payload_hash = sha256_hex(payload);

    let mut headers: Vec<(String, String)> = vec![
        ("host".to_string(), host.trim().to_string()),
        ("x-amz-content-sha256".to_string(), payload_hash.clone()),
        ("x-amz-date".to_string(), amz_date.clone()),
    ];
    for (k, v) in extra_headers {
        let key_lc = k.trim().to_ascii_lowercase();
        if key_lc == "host" || key_lc == "x-amz-date" || key_lc == "x-amz-content-sha256" {
            continue;
        }
        let val_norm = v.split_whitespace().collect::<Vec<_>>().join(" ");
        headers.push((key_lc, val_norm));
    }
    headers.sort_by(|a, b| a.0.cmp(&b.0));

    let canonical_headers = headers
        .iter()
        .map(|(k, v)| format!("{k}:{v}\n"))
        .collect::<String>();
    let signed_headers = headers
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");

    let canon_uri = if canonical_uri.is_empty() {
        "/"
    } else {
        canonical_uri
    };
    let canon_qs = canonical_query_string(query);

    let canonical_request = format!(
        "{method}\n{canon_uri}\n{canon_qs}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let hashed_canonical_request = sha256_hex(canonical_request.as_bytes());
    let credential_scope = format!("{date_stamp}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{hashed_canonical_request}"
    );

    let k_secret = format!("AWS4{secret_access_key}");
    let k_date = hmac_sha256(k_secret.as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );

    SignedV4Headers {
        authorization,
        x_amz_date: amz_date,
        x_amz_content_sha256: payload_hash,
        canonical_request,
        string_to_sign,
        signature,
    }
}

/// Parse an S3 `ListObjectsV2` XML response via `quick-xml`.
pub fn parse_list_objects_v2_xml(xml: &str) -> AppResult<ListObjectsV2Page> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut entries = Vec::new();
    let mut is_truncated = false;
    let mut next_token: Option<String> = None;

    let mut in_contents = false;
    let mut current_tag = String::new();
    let mut cur_key = String::new();
    let mut cur_size: u64 = 0;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if name == "Contents" {
                    in_contents = true;
                    cur_key.clear();
                    cur_size = 0;
                }
                current_tag = name;
            }
            Ok(Event::Text(e)) => {
                let txt = e
                    .unescape()
                    .map_err(|err| AppError::SyncTransportError(format!("S3 XML unescape: {err}")))?
                    .into_owned();
                if in_contents {
                    if current_tag == "Key" {
                        cur_key.push_str(&txt);
                    } else if current_tag == "Size" {
                        if let Ok(sz) = txt.trim().parse::<u64>() {
                            cur_size = sz;
                        }
                    }
                } else if current_tag == "IsTruncated" {
                    is_truncated = txt.trim().eq_ignore_ascii_case("true");
                } else if current_tag == "NextContinuationToken" {
                    next_token = Some(txt.trim().to_string());
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if name == "Contents" && in_contents {
                    in_contents = false;
                    if !cur_key.is_empty() {
                        let is_dir = cur_key.ends_with('/');
                        entries.push(ObjectEntry {
                            path: cur_key.clone(),
                            size: cur_size,
                            is_dir,
                        });
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(AppError::SyncTransportError(format!(
                    "S3 ListObjectsV2 XML parse error: {e}"
                )));
            }
            _ => {}
        }
    }

    Ok(ListObjectsV2Page {
        entries,
        is_truncated,
        next_continuation_token: next_token,
    })
}
