//! In-memory thread-safe `MockTransport` with inspection and optional fault injection.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use cn_core::{now_ms, AppError, ObjectEntry, ObjectMeta, SyncTransport};
use parking_lot::RwLock;

/// Optional fault injection controls for chaos / retry testing.
#[derive(Debug, Clone, Default)]
pub struct MockFaultConfig {
    pub fail_next_puts: u32,
    pub fail_next_gets: u32,
    pub fail_next_lists: u32,
    pub fail_path_prefix: Option<String>,
}

/// Thread-safe in-memory `SyncTransport` backed by `Arc<RwLock<BTreeMap<String, Bytes>>>`.
///
/// Supports inspecting every stored remote key and raw byte payload for zero-plaintext audits
/// and multi-device offline chaos testing.
#[derive(Clone, Default)]
pub struct MockTransport {
    objects: Arc<RwLock<BTreeMap<String, Bytes>>>,
    faults: Arc<RwLock<MockFaultConfig>>,
}

impl MockTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_shared(objects: Arc<RwLock<BTreeMap<String, Bytes>>>) -> Self {
        Self {
            objects,
            faults: Arc::new(RwLock::new(MockFaultConfig::default())),
        }
    }

    /// Direct handle to the underlying remote object store for inspection.
    pub fn store(&self) -> Arc<RwLock<BTreeMap<String, Bytes>>> {
        Arc::clone(&self.objects)
    }

    /// Snapshot every remote object path and its raw bytes.
    pub fn snapshot_all(&self) -> BTreeMap<String, Bytes> {
        self.objects.read().clone()
    }

    /// Return all remote object paths sorted lexicographically.
    pub fn all_paths(&self) -> Vec<String> {
        self.objects.read().keys().cloned().collect()
    }

    pub fn object_count(&self) -> usize {
        self.objects.read().len()
    }

    pub fn clear(&self) {
        self.objects.write().clear();
    }

    pub fn set_faults(&self, config: MockFaultConfig) {
        *self.faults.write() = config;
    }

    fn normalize_key(path: &str) -> String {
        path.trim_start_matches('/').to_string()
    }

    fn check_fault(&self, op: &str, path: &str) -> Result<(), AppError> {
        let mut f = self.faults.write();
        if let Some(ref prefix) = f.fail_path_prefix {
            if path.starts_with(prefix) {
                return Err(AppError::SyncTransportError(format!(
                    "mock injected fault on {op} for path '{path}'"
                )));
            }
        }
        match op {
            "put" if f.fail_next_puts > 0 => {
                f.fail_next_puts -= 1;
                return Err(AppError::SyncTransportError(
                    "mock injected put failure".into(),
                ));
            }
            "get" if f.fail_next_gets > 0 => {
                f.fail_next_gets -= 1;
                return Err(AppError::SyncTransportError(
                    "mock injected get failure".into(),
                ));
            }
            "list" if f.fail_next_lists > 0 => {
                f.fail_next_lists -= 1;
                return Err(AppError::SyncTransportError(
                    "mock injected list failure".into(),
                ));
            }
            _ => {}
        }
        Ok(())
    }
}

#[async_trait]
impl SyncTransport for MockTransport {
    async fn put_object(
        &self,
        path: &str,
        data: Bytes,
        if_none_match: bool,
    ) -> Result<(), AppError> {
        let key = Self::normalize_key(path);
        self.check_fault("put", &key)?;
        let mut guard = self.objects.write();
        if if_none_match && guard.contains_key(&key) {
            return Err(AppError::SyncTransportError(format!(
                "412 precondition failed: object '{key}' already exists"
            )));
        }
        guard.insert(key, data);
        Ok(())
    }

    async fn get_object(&self, path: &str) -> Result<Option<Bytes>, AppError> {
        let key = Self::normalize_key(path);
        self.check_fault("get", &key)?;
        Ok(self.objects.read().get(&key).cloned())
    }

    async fn get_object_range(&self, path: &str, start: u64, end: u64) -> Result<Bytes, AppError> {
        let key = Self::normalize_key(path);
        self.check_fault("get", &key)?;
        let guard = self.objects.read();
        let data = guard
            .get(&key)
            .ok_or_else(|| AppError::NotFound(format!("remote object '{key}' not found")))?;
        if start > end || start as usize >= data.len() {
            return Err(AppError::InvalidInput(format!(
                "invalid range {start}..={end} for object len {}",
                data.len()
            )));
        }
        let end_clamped = (end as usize).min(data.len().saturating_sub(1));
        Ok(data.slice(start as usize..=end_clamped))
    }

    async fn head_object(&self, path: &str) -> Result<Option<ObjectMeta>, AppError> {
        let key = Self::normalize_key(path);
        self.check_fault("head", &key)?;
        let guard = self.objects.read();
        Ok(guard.get(&key).map(|bytes| ObjectMeta {
            path: key.clone(),
            size: bytes.len() as u64,
            etag: Some(format!("\"{}\"", bytes.len())),
            last_modified: Some(now_ms()),
        }))
    }

    async fn list_prefix(&self, prefix: &str) -> Result<Vec<ObjectEntry>, AppError> {
        let norm = Self::normalize_key(prefix);
        self.check_fault("list", &norm)?;
        let guard = self.objects.read();
        let entries = guard
            .iter()
            .filter(|(k, _)| k.starts_with(&norm))
            .map(|(k, v)| ObjectEntry {
                path: k.clone(),
                size: v.len() as u64,
                is_dir: false,
            })
            .collect();
        Ok(entries)
    }

    async fn delete_object(&self, path: &str) -> Result<(), AppError> {
        let key = Self::normalize_key(path);
        self.check_fault("delete", &key)?;
        self.objects.write().remove(&key);
        Ok(())
    }
}
