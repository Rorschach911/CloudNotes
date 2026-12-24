//! Sync transport implementations (`MockTransport`, `WebDavTransport`, `S3Transport`)
//! and factory helper [`build_transport`].

pub mod mock;
pub mod s3;
pub mod webdav;

use std::sync::Arc;

use cn_core::{AppError, AppResult, SyncConfigInput, SyncProviderKind, SyncTransport};

pub use mock::{MockFaultConfig, MockTransport};
pub use s3::{
    aws_uri_encode, aws_uri_encode_path, canonical_query_string, parse_list_objects_v2_xml,
    should_use_path_style, sign_v4_with_timestamp, ListObjectsV2Page, S3Config, S3Transport,
    SignedV4Headers,
};
pub use webdav::{parse_propfind_xml, WebDavConfig, WebDavTransport};

/// Construct a concrete [`SyncTransport`] from user [`SyncConfigInput`].
pub fn build_transport(config: &SyncConfigInput) -> AppResult<Arc<dyn SyncTransport>> {
    match config.provider {
        SyncProviderKind::None => Err(AppError::InvalidInput(
            "sync provider is 'none'; configure WebDAV or S3 first".into(),
        )),
        SyncProviderKind::WebDav => {
            let username = config.username.clone().unwrap_or_default();
            let password = config.password_or_secret.clone().unwrap_or_default();
            let transport = WebDavTransport::new(WebDavConfig {
                endpoint: config.endpoint.clone(),
                username,
                password,
            })?;
            Ok(Arc::new(transport))
        }
        SyncProviderKind::S3 => {
            let bucket = config.bucket.clone().ok_or_else(|| {
                AppError::InvalidInput("S3 sync config requires 'bucket'".into())
            })?;
            let region = config.region.clone().unwrap_or_else(|| "us-east-1".into());
            let access_key_id = config.access_key_id.clone().ok_or_else(|| {
                AppError::InvalidInput("S3 sync config requires 'access_key_id'".into())
            })?;
            let secret_access_key = config.password_or_secret.clone().ok_or_else(|| {
                AppError::InvalidInput("S3 sync config requires 'password_or_secret'".into())
            })?;
            let transport = S3Transport::new(S3Config {
                endpoint: config.endpoint.clone(),
                bucket,
                region,
                access_key_id,
                secret_access_key,
                force_path_style: None,
            })?;
            Ok(Arc::new(transport))
        }
    }
}

/// Test connectivity and credentials for a [`SyncConfigInput`].
pub async fn test_sync_connection(config: &SyncConfigInput) -> AppResult<()> {
    match config.provider {
        SyncProviderKind::None => Err(AppError::InvalidInput(
            "sync provider is 'none'".into(),
        )),
        SyncProviderKind::WebDav => {
            let transport = WebDavTransport::new(WebDavConfig {
                endpoint: config.endpoint.clone(),
                username: config.username.clone().unwrap_or_default(),
                password: config.password_or_secret.clone().unwrap_or_default(),
            })?;
            transport.test_connection().await
        }
        SyncProviderKind::S3 => {
            let bucket = config.bucket.clone().ok_or_else(|| {
                AppError::InvalidInput("S3 sync config requires 'bucket'".into())
            })?;
            let region = config.region.clone().unwrap_or_else(|| "us-east-1".into());
            let access_key_id = config.access_key_id.clone().ok_or_else(|| {
                AppError::InvalidInput("S3 sync config requires 'access_key_id'".into())
            })?;
            let secret_access_key = config.password_or_secret.clone().ok_or_else(|| {
                AppError::InvalidInput("S3 sync config requires 'password_or_secret'".into())
            })?;
            let transport = S3Transport::new(S3Config {
                endpoint: config.endpoint.clone(),
                bucket,
                region,
                access_key_id,
                secret_access_key,
                force_path_style: None,
            })?;
            transport.test_connection().await
        }
    }
}
