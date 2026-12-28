use serde::{Deserialize, Serialize};
use specta::Type;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LockMode {
    Quick,
    Deep,
}

/// Unified IPC & core error model (DESIGN-04 §1.1).
#[derive(Debug, Clone, Serialize, Deserialize, Type, Error)]
#[serde(tag = "code", content = "detail")]
pub enum AppError {
    #[error("application security is not initialized")]
    NotInitialized,

    #[error("client is locked ({mode:?})")]
    ClientLocked { mode: LockMode },

    #[error("workspace {workspace_id} is locked")]
    WorkspaceLocked { workspace_id: String },

    #[error("invalid credentials (remaining attempts: {remaining_attempts})")]
    InvalidCredentials { remaining_attempts: u8 },

    #[error("lockout cooldown active, retry after {retry_after_sec}s")]
    LockoutCooldown { retry_after_sec: u64 },

    #[error("password login temporarily paused, retry after {retry_after_sec}s")]
    PasswordRetryCooldown { retry_after_sec: u64 },

    #[error("PIN disabled after 10 consecutive failures; master password or recovery kit required")]
    PinDisabledRequireMaster,

    #[error("crypto integrity check failed: {0}")]
    CryptoIntegrityFailed(String),

    #[error("resource not found: {0}")]
    NotFound(String),

    #[error("one or more blocks have changed since this document was loaded")]
    BlockConflict,

    #[error("sync transport error: {0}")]
    SyncTransportError(String),

    #[error("io error: {0}")]
    IoError(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("storage error: {0}")]
    StorageError(String),
}

pub type AppResult<T> = Result<T, AppError>;

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        AppError::IoError(err.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        AppError::InvalidInput(err.to_string())
    }
}
