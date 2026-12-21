use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::now_ms;

/// Hybrid Logical Clock timestamp formatted for deterministic lexicographical ordering:
/// `<12-hex-ms>-<4-hex-counter>-<device_short>` (DESIGN-02 §2.4).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
pub struct HlcTimestamp {
    pub physical_ms: u64,
    pub counter: u16,
    pub device_id: String,
}

impl HlcTimestamp {
    pub fn new(physical_ms: u64, counter: u16, device_id: impl Into<String>) -> Self {
        Self {
            physical_ms,
            counter,
            device_id: normalize_device_short(&device_id.into()),
        }
    }

    pub fn to_wire(&self) -> String {
        format!(
            "{:012x}-{:04x}-{}",
            self.physical_ms & 0x0000_FFFF_FFFF_FFFF,
            self.counter,
            self.device_id
        )
    }

    pub fn parse(wire: &str) -> Option<Self> {
        let mut parts = wire.splitn(3, '-');
        let ms = u64::from_str_radix(parts.next()?, 16).ok()?;
        let counter = u16::from_str_radix(parts.next()?, 16).ok()?;
        let device_id = parts.next()?.to_string();
        if device_id.is_empty() {
            return None;
        }
        Some(Self {
            physical_ms: ms,
            counter,
            device_id,
        })
    }
}

impl std::fmt::Display for HlcTimestamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_wire())
    }
}

fn normalize_device_short(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    if cleaned.is_empty() {
        "dev00000".to_string()
    } else {
        cleaned.to_ascii_lowercase()
    }
}

/// Thread-safe monotonic HLC generator.
pub struct HlcClock {
    device_id: String,
    state: Mutex<(u64, u16)>,
}

impl HlcClock {
    pub fn new(device_id: impl Into<String>) -> Self {
        Self {
            device_id: normalize_device_short(&device_id.into()),
            state: Mutex::new((0, 0)),
        }
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// Generate the next local monotonic HLC string.
    pub fn tick(&self) -> String {
        let physical = now_ms().max(0) as u64;
        let mut guard = self.state.lock();
        if physical > guard.0 {
            guard.0 = physical;
            guard.1 = 0;
        } else {
            guard.1 = guard.1.saturating_add(1);
        }
        HlcTimestamp::new(guard.0, guard.1, &self.device_id).to_wire()
    }

    /// Merge a remote HLC timestamp on pull to preserve causality.
    pub fn observe(&self, remote_wire: &str) -> String {
        let physical = now_ms().max(0) as u64;
        let remote = HlcTimestamp::parse(remote_wire);
        let mut guard = self.state.lock();
        let (r_ms, r_cnt) = remote.map(|r| (r.physical_ms, r.counter)).unwrap_or((0, 0));
        let max_ms = physical.max(guard.0).max(r_ms);
        let next_cnt = if max_ms == guard.0 && max_ms == r_ms {
            guard.1.max(r_cnt).saturating_add(1)
        } else if max_ms == guard.0 {
            guard.1.saturating_add(1)
        } else if max_ms == r_ms {
            r_cnt.saturating_add(1)
        } else {
            0
        };
        guard.0 = max_ms;
        guard.1 = next_cnt;
        HlcTimestamp::new(guard.0, guard.1, &self.device_id).to_wire()
    }
}
