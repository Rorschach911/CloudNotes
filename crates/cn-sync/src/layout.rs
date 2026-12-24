//! Remote E2EE object layout following DESIGN-02 §5.2:
//!
//! ```text
//! <prefix>/cloudnotes/<workspace_id>/
//! ├── vault.meta
//! ├── devices/
//! │   └── <device_id>/
//! │       └── deltas/
//! │           └── <08-seq>_<hlc>.cnpack
//! ├── snapshots/
//! │   └── snap_<hlc>_<device_id>.cnsnap
//! └── blobs/
//!     └── <2-char-prefix>/
//!         └── <blob_id>.cnblob
//! ```

use cn_core::{AppError, AppResult};
use cn_storage::validate_blob_id;

/// Parsed reference to a remote `.cnpack` delta pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeltaPackRef {
    pub device_id: String,
    pub seq: u64,
    pub hlc: String,
    pub path: String,
}

/// Parsed reference to a remote `.cnsnap` snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRef {
    pub hlc: String,
    pub device_id: String,
    pub path: String,
}

/// Deterministic remote key path generator and parser for a single workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteLayout {
    prefix: String,
    workspace_id: String,
    root: String,
}

impl RemoteLayout {
    pub fn new(workspace_id: impl Into<String>, prefix: Option<&str>) -> AppResult<Self> {
        let workspace_id = workspace_id.into();
        let ws = workspace_id.trim();
        if ws.is_empty() || ws.contains('/') || ws.contains('\\') || ws.contains("..") {
            return Err(AppError::InvalidInput(format!(
                "invalid workspace_id for remote layout: '{workspace_id}'"
            )));
        }
        let norm_prefix = normalize_prefix(prefix);
        let root = if norm_prefix.is_empty() {
            format!("cloudnotes/{ws}")
        } else {
            format!("{norm_prefix}/cloudnotes/{ws}")
        };
        Ok(Self {
            prefix: norm_prefix,
            workspace_id: ws.to_string(),
            root,
        })
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    /// `<prefix>/cloudnotes/<workspace_id>`
    pub fn root(&self) -> &str {
        &self.root
    }

    /// `<prefix>/cloudnotes/<workspace_id>/vault.meta`
    pub fn vault_meta_path(&self) -> String {
        format!("{}/vault.meta", self.root)
    }

    /// `<prefix>/cloudnotes/<workspace_id>/devices/`
    pub fn devices_prefix(&self) -> String {
        format!("{}/devices/", self.root)
    }

    /// `<prefix>/cloudnotes/<workspace_id>/devices/<device_id>/deltas/`
    pub fn device_deltas_prefix(&self, device_id: &str) -> String {
        format!("{}/devices/{}/deltas/", self.root, device_id)
    }

    /// `<prefix>/cloudnotes/<workspace_id>/devices/<device_id>/deltas/<08-seq>_<hlc>.cnpack`
    pub fn delta_pack_path(&self, device_id: &str, seq: u64, hlc: &str) -> String {
        format!(
            "{}/devices/{}/deltas/{:08}_{}.cnpack",
            self.root, device_id, seq, hlc
        )
    }

    /// `<prefix>/cloudnotes/<workspace_id>/snapshots/`
    pub fn snapshots_prefix(&self) -> String {
        format!("{}/snapshots/", self.root)
    }

    /// `<prefix>/cloudnotes/<workspace_id>/snapshots/snap_<hlc>_<device_id>.cnsnap`
    pub fn snapshot_path(&self, hlc: &str, device_id: &str) -> String {
        format!("{}/snapshots/snap_{}_{}.cnsnap", self.root, hlc, device_id)
    }

    /// `<prefix>/cloudnotes/<workspace_id>/blobs/`
    pub fn blobs_prefix(&self) -> String {
        format!("{}/blobs/", self.root)
    }

    /// `<prefix>/cloudnotes/<workspace_id>/blobs/<2-char-prefix>/<blob_id>.cnblob`
    pub fn blob_path(&self, blob_id: &str) -> AppResult<String> {
        validate_blob_id(blob_id)?;
        let prefix = blob_prefix(blob_id);
        Ok(format!("{}/blobs/{}/{}.cnblob", self.root, prefix, blob_id))
    }

    /// Parse a remote object path if it is a `.cnpack` belonging to this workspace.
    pub fn parse_delta_pack_path(&self, raw_path: &str) -> Option<DeltaPackRef> {
        let path = raw_path.trim_start_matches('/');
        let rest = path.strip_prefix(&self.devices_prefix())?;
        let mut parts = rest.split('/');
        let device_id = parts.next()?;
        let deltas_lit = parts.next()?;
        let filename = parts.next()?;
        if deltas_lit != "deltas" || parts.next().is_some() || device_id.is_empty() {
            return None;
        }
        let stem = filename.strip_suffix(".cnpack")?;
        let (seq_str, hlc) = stem.split_once('_')?;
        let seq: u64 = seq_str.parse().ok()?;
        if hlc.is_empty() {
            return None;
        }
        Some(DeltaPackRef {
            device_id: device_id.to_string(),
            seq,
            hlc: hlc.to_string(),
            path: path.to_string(),
        })
    }

    /// Extract `<device_id>` from a directory entry under `devices/<device_id>/`.
    pub fn parse_device_dir_entry(&self, raw_path: &str) -> Option<String> {
        let path = raw_path.trim_matches('/');
        let prefix = self.devices_prefix();
        let rest = path.strip_prefix(prefix.trim_start_matches('/'))?;
        let device_id = rest.split('/').next()?;
        if device_id.is_empty() {
            None
        } else {
            Some(device_id.to_string())
        }
    }

    /// Parse a remote object path if it is a `.cnsnap` belonging to this workspace.
    pub fn parse_snapshot_path(&self, raw_path: &str) -> Option<SnapshotRef> {
        let path = raw_path.trim_start_matches('/');
        let filename = path.strip_prefix(&self.snapshots_prefix())?;
        if filename.contains('/') {
            return None;
        }
        let stem = filename.strip_suffix(".cnsnap")?;
        let body = stem.strip_prefix("snap_")?;
        let (hlc, device_id) = body.rsplit_once('_')?;
        if hlc.is_empty() || device_id.is_empty() {
            return None;
        }
        Some(SnapshotRef {
            hlc: hlc.to_string(),
            device_id: device_id.to_string(),
            path: path.to_string(),
        })
    }
}

/// Normalize an optional user-supplied remote prefix (trim slashes, collapse duplicates).
pub fn normalize_prefix(prefix: Option<&str>) -> String {
    let Some(raw) = prefix else {
        return String::new();
    };
    raw.split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Compute the 2-character lowercase directory prefix for a `blob_id` (matches `cn-storage`).
pub fn blob_prefix(blob_id: &str) -> String {
    let p: String = blob_id
        .chars()
        .take(2)
        .collect::<String>()
        .to_ascii_lowercase();
    if p.len() < 2 {
        format!("{p:0<2}")
    } else {
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_layout_paths_and_parsers() {
        let layout = RemoteLayout::new("ws_01", Some("/my/prefix/")).unwrap();
        assert_eq!(layout.root(), "my/prefix/cloudnotes/ws_01");
        assert_eq!(
            layout.vault_meta_path(),
            "my/prefix/cloudnotes/ws_01/vault.meta"
        );
        let pack_path = layout.delta_pack_path("dev1", 42, "019412345678-0001-dev1");
        assert_eq!(
            pack_path,
            "my/prefix/cloudnotes/ws_01/devices/dev1/deltas/00000042_019412345678-0001-dev1.cnpack"
        );
        let parsed = layout.parse_delta_pack_path(&pack_path).unwrap();
        assert_eq!(parsed.device_id, "dev1");
        assert_eq!(parsed.seq, 42);
        assert_eq!(parsed.hlc, "019412345678-0001-dev1");

        let snap_path = layout.snapshot_path("019412345678-0002-dev1", "dev1");
        assert_eq!(
            snap_path,
            "my/prefix/cloudnotes/ws_01/snapshots/snap_019412345678-0002-dev1_dev1.cnsnap"
        );
        let parsed_snap = layout.parse_snapshot_path(&snap_path).unwrap();
        assert_eq!(parsed_snap.hlc, "019412345678-0002-dev1");
        assert_eq!(parsed_snap.device_id, "dev1");

        let blob = layout.blob_path("AbCd1234").unwrap();
        assert_eq!(
            blob,
            "my/prefix/cloudnotes/ws_01/blobs/ab/AbCd1234.cnblob"
        );
    }
}
