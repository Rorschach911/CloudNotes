use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use cn_core::{AppError, AppResult, KeyMode, SyncProviderKind};

/// Non-sensitive workspace registry entry persisted in `workspace_registry.json` (DESIGN-02 §1).
///
/// Privacy invariant: NEVER stores real workspace name, icon, accent color, or sync credentials.
/// All user-facing metadata lives encrypted inside `workspace_kv` in `vault.db`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceRegistryEntry {
    pub workspace_id: String,
    pub local_path: String,
    pub key_mode: KeyMode,
    pub sync_provider: SyncProviderKind,
    #[serde(default)]
    pub independent_sync: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkspaceRegistryFile {
    version: u32,
    active_workspace_id: Option<String>,
    workspaces: Vec<WorkspaceRegistryEntry>,
}

impl Default for WorkspaceRegistryFile {
    fn default() -> Self {
        Self {
            version: 1,
            active_workspace_id: None,
            workspaces: Vec::new(),
        }
    }
}

/// Manages `<AppDataDir>/CloudNotes/workspace_registry.json` and per-workspace isolated directory layout.
#[derive(Debug, Clone)]
pub struct WorkspaceRegistry {
    root_dir: PathBuf,
    registry_path: PathBuf,
    data: WorkspaceRegistryFile,
}

impl WorkspaceRegistry {
    /// Load (or initialize in-memory) the registry under `<app_data_dir>/CloudNotes`.
    ///
    /// Note: Pass the `CloudNotes` root directory directly (or parent dir — this helper uses `root_dir` as the
    /// directory containing `workspace_registry.json` and `workspaces/`).
    pub fn load(cloudnotes_root: impl AsRef<Path>) -> AppResult<Self> {
        let root_dir = cloudnotes_root.as_ref().to_path_buf();
        fs::create_dir_all(&root_dir)?;
        let registry_path = root_dir.join("workspace_registry.json");

        let data = if registry_path.exists() {
            let raw = fs::read_to_string(&registry_path)?;
            serde_json::from_str(&raw).map_err(|e| {
                AppError::StorageError(format!("corrupted workspace_registry.json: {e}"))
            })?
        } else {
            WorkspaceRegistryFile::default()
        };

        Ok(Self {
            root_dir,
            registry_path,
            data,
        })
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn registry_path(&self) -> &Path {
        &self.registry_path
    }

    /// Default isolated directory for a workspace UUID: `<root>/workspaces/<workspace_id>`.
    pub fn default_workspace_dir(&self, workspace_id: &str) -> PathBuf {
        self.root_dir.join("workspaces").join(workspace_id)
    }

    /// Persist `workspace_registry.json` atomically.
    pub fn save(&self) -> AppResult<()> {
        fs::create_dir_all(&self.root_dir)?;
        let json = serde_json::to_string_pretty(&self.data)?;
        let tmp = self.registry_path.with_extension("json.tmp");
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, &self.registry_path)?;
        Ok(())
    }

    pub fn list(&self) -> &[WorkspaceRegistryEntry] {
        &self.data.workspaces
    }

    pub fn get(&self, workspace_id: &str) -> Option<&WorkspaceRegistryEntry> {
        self.data
            .workspaces
            .iter()
            .find(|w| w.workspace_id == workspace_id)
    }

    pub fn active_workspace_id(&self) -> Option<&str> {
        self.data.active_workspace_id.as_deref()
    }

    pub fn set_active_workspace(&mut self, workspace_id: Option<String>) -> AppResult<()> {
        if let Some(ref wid) = workspace_id {
            if self.get(wid).is_none() {
                return Err(AppError::NotFound(format!("workspace '{wid}' not registered")));
            }
        }
        self.data.active_workspace_id = workspace_id;
        self.save()
    }

    /// Register a workspace and ensure its isolated physical directory layout exists:
    /// `<local_path>/`, `<local_path>/blobs/`, `<local_path>/backups/`.
    pub fn register(&mut self, entry: WorkspaceRegistryEntry) -> AppResult<()> {
        if entry.workspace_id.trim().is_empty() {
            return Err(AppError::InvalidInput("workspace_id cannot be empty".into()));
        }
        let ws_dir = PathBuf::from(&entry.local_path);
        ensure_workspace_layout(&ws_dir)?;

        if let Some(existing) = self
            .data
            .workspaces
            .iter_mut()
            .find(|w| w.workspace_id == entry.workspace_id)
        {
            *existing = entry;
        } else {
            if self.data.active_workspace_id.is_none() {
                self.data.active_workspace_id = Some(entry.workspace_id.clone());
            }
            self.data.workspaces.push(entry);
        }
        self.save()
    }

    /// Remove a workspace entry from the registry (does not delete files on disk).
    pub fn unregister(&mut self, workspace_id: &str) -> AppResult<Option<WorkspaceRegistryEntry>> {
        let pos = self
            .data
            .workspaces
            .iter()
            .position(|w| w.workspace_id == workspace_id);
        let removed = pos.map(|i| self.data.workspaces.remove(i));
        if self.data.active_workspace_id.as_deref() == Some(workspace_id) {
            self.data.active_workspace_id = self
                .data
                .workspaces
                .first()
                .map(|w| w.workspace_id.clone());
        }
        self.save()?;
        Ok(removed)
    }

    pub fn update_sync_provider(
        &mut self,
        workspace_id: &str,
        provider: SyncProviderKind,
        independent_sync: bool,
    ) -> AppResult<()> {
        let entry = self
            .data
            .workspaces
            .iter_mut()
            .find(|w| w.workspace_id == workspace_id)
            .ok_or_else(|| AppError::NotFound(format!("workspace '{workspace_id}' not found")))?;
        entry.sync_provider = provider;
        entry.independent_sync = independent_sync;
        self.save()
    }

    pub fn workspace_dir(&self, workspace_id: &str) -> AppResult<PathBuf> {
        let entry = self
            .get(workspace_id)
            .ok_or_else(|| AppError::NotFound(format!("workspace '{workspace_id}' not found")))?;
        Ok(PathBuf::from(&entry.local_path))
    }

    pub fn vault_db_path(&self, workspace_id: &str) -> AppResult<PathBuf> {
        Ok(self.workspace_dir(workspace_id)?.join("vault.db"))
    }

    pub fn vault_meta_path(&self, workspace_id: &str) -> AppResult<PathBuf> {
        Ok(self.workspace_dir(workspace_id)?.join("vault.meta"))
    }

    pub fn blobs_dir(&self, workspace_id: &str) -> AppResult<PathBuf> {
        Ok(self.workspace_dir(workspace_id)?.join("blobs"))
    }

    pub fn backups_dir(&self, workspace_id: &str) -> AppResult<PathBuf> {
        Ok(self.workspace_dir(workspace_id)?.join("backups"))
    }
}

/// Ensure isolated per-workspace directories exist (`blobs/`, `backups/`).
pub fn ensure_workspace_layout(workspace_dir: &Path) -> AppResult<()> {
    fs::create_dir_all(workspace_dir)?;
    fs::create_dir_all(workspace_dir.join("blobs"))?;
    fs::create_dir_all(workspace_dir.join("backups"))?;
    Ok(())
}

/// Compute total disk usage in bytes for a workspace directory recursively.
pub fn compute_workspace_disk_usage(workspace_dir: &Path) -> u64 {
    fn walk(dir: &Path, acc: &mut u64) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    walk(&path, acc);
                } else {
                    *acc = acc.saturating_add(meta.len());
                }
            }
        }
    }
    let mut total = 0u64;
    walk(workspace_dir, &mut total);
    total
}
