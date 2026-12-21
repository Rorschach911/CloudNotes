pub mod attachment;
pub mod block;
pub mod error;
pub mod events;
pub mod hlc;
pub mod page;
pub mod port;
pub mod search;
pub mod security;
pub mod sync;
pub mod workspace;

pub use attachment::*;
pub use block::*;
pub use error::*;
pub use events::*;
pub use hlc::*;
pub use page::*;
pub use port::*;
pub use search::*;
pub use security::*;
pub use sync::*;
pub use workspace::*;

/// Generate a new monotonic ULID string.
pub fn new_id() -> String {
    ulid::Ulid::new().to_string()
}

/// Current UNIX epoch timestamp in milliseconds.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
