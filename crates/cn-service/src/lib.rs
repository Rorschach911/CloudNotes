//! CloudNotes application service shared by the Tauri and Web hosts.

mod join;
mod local_backup;
mod pin_security;
mod privacy;
mod restore;
mod starter;
mod web_credentials;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Local;
use cn_core::{
    new_id, now_ms, AppError, AppResult, ApplyBlockMutationsInput, ApplyBlockMutationsResult,
    AttachmentMeta, BackgroundRunConfig, BacklinkItem, BlockMutation, BlockPreview,
    CreateDatabaseFieldInput,
    CreateDatabaseInput, CreateDatabaseRowInput, CreateDatabaseViewInput, CreatePageInput,
    CreateWorkspaceInput, DatabaseFieldDef, DatabaseFullData, DatabaseMeta, DatabaseRowItem,
    DatabaseViewDef, FolderItemsResponse, HlcClock, IngestAttachmentBytesInput,
    IngestAttachmentPathInput, InitMasterSecurityInput, InitMasterSecurityResult, KeyMode,
    LockState, McpServerConfig, MovePageCrossWorkspaceInput, MovePageInput, NodeType,
    PageBlocksResponse, PageMeta, PageNode, PageSnapshotMeta, PinFormat, QuickCaptureInput,
    QuickCaptureResult, QuickCaptureTarget, RotateMasterPasswordInput, RotateMasterPasswordResult,
    RowDatabaseContext, SearchHit, SearchQuery, SecurityLockChangedEvent, SecurityStatus,
    SyncStateKind, TagItem, UnlockRecoveryInput, UpdateDatabaseFieldInput, UpdateDatabaseInput,
    UpdateDatabaseRowInput, UpdateDatabaseViewInput, UpdatePageMetaInput,
    UpdateSecurityPolicyInput, UpdateWorkspaceInput, WorkspaceSummary,
};
use cn_mcp::{generate_mcp_auth_token, McpBackend};
use cn_crypto::{
    derive_kek_password, secure_wipe_dir, secure_wipe_file, unwrap_secret_bytes, wrap_secret_bytes,
    write_bytes_atomic, KdfParams, VaultKeys, VaultMeta, WrappedKey,
};
use cn_security::{
    BiometricVerifier, Clock, CredentialStore, SecurityGuard, SecurityManager, SystemLockEvent,
};
use cn_storage::{
    compute_workspace_disk_usage, key_between, shred_blob_files, CnCryptoBlobCipher, VaultDb,
    WorkspaceProfile, WorkspaceRegistry, WorkspaceRegistryEntry,
};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const RECOVERY_ENVELOPE_FILENAME: &str = "recovery_envelope.meta";
const RECOVERY_ENVELOPE_AAD: &[u8] = b"cn-v1-recovery-envelope";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RecoveryEnvelopeFile {
    version: u32,
    kdf: KdfParams,
    wrapped_words: WrappedKey,
}

/// Manages temporary decrypted files when the user explicitly confirms "Open with External App"
/// (DESIGN-03 §4). Automatically wiped on startup, lock, and exit.
pub struct ExternalTempManager {
    base_dir: PathBuf,
    session_dir: PathBuf,
    tracked_files: Mutex<Vec<PathBuf>>,
}

impl ExternalTempManager {
    pub fn new(data_dir: &Path) -> Self {
        let base_dir = data_dir.join("temp_external");
        // Startup fallback sweep: securely wipe any stale files from previous crashed sessions.
        if base_dir.exists() {
            let _ = secure_wipe_dir(&base_dir);
        }
        let session_dir = base_dir.join(new_id());
        Self {
            base_dir,
            session_dir,
            tracked_files: Mutex::new(Vec::new()),
        }
    }

    pub fn write_temp_file(
        &self,
        attachment_id: &str,
        original_name: &str,
        plaintext: &[u8],
    ) -> AppResult<PathBuf> {
        let sanitized = sanitize_filename(original_name);
        let dir = self.session_dir.join(sanitize_filename(attachment_id));
        fs::create_dir_all(&dir)?;
        let target = dir.join(sanitized);
        fs::write(&target, plaintext)?;
        self.tracked_files.lock().push(target.clone());
        Ok(target)
    }

    pub fn wipe_all(&self) {
        let files: Vec<PathBuf> = {
            let mut guard = self.tracked_files.lock();
            std::mem::take(&mut *guard)
        };
        for f in files {
            let _ = secure_wipe_file(&f);
        }
        if self.session_dir.exists() {
            let _ = secure_wipe_dir(&self.session_dir);
        }
        if self.base_dir.exists() {
            let _ = secure_wipe_dir(&self.base_dir);
        }
    }
}

impl Drop for ExternalTempManager {
    fn drop(&mut self) {
        self.wipe_all();
    }
}

fn sanitize_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "attachment.bin".to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

/// Application state for one user and all their workspaces.
pub struct AppCoreService {
    data_dir: PathBuf,
    security: SecurityManager,
    registry: RwLock<WorkspaceRegistry>,
    open_dbs: RwLock<HashMap<String, Arc<VaultDb>>>,
    hlc_clock: HlcClock,
    unlocked_node_ids: RwLock<HashSet<String>>,
    external_temp: ExternalTempManager,
    kdf_override: Option<KdfParams>,
    sync_states: RwLock<HashMap<String, SyncStateKind>>,
    cached_recovery_words: RwLock<Option<Zeroizing<String>>>,
    background_config: RwLock<BackgroundRunConfig>,
    backup_gate: Mutex<()>,
    snapshot_limit: RwLock<Option<u16>>,
    last_trash_sweep: Mutex<Option<std::time::Instant>>,
}

impl AppCoreService {
    /// Open native application state using the OS keyring.
    #[cfg(feature = "desktop")]
    pub fn open_production(data_dir: PathBuf) -> AppResult<Self> {
        fs::create_dir_all(&data_dir)?;
        let security = SecurityManager::open(&data_dir)?;
        Self::from_security(data_dir, security, None)
    }

    /// Open a Web instance with an external wrapping key that survives container replacement.
    /// Require authenticated metadata on restart, even if the key file was lost.
    pub fn open_web(data_dir: PathBuf, key: [u8; 32]) -> AppResult<Self> {
        let store = web_credentials::WebCredentialStore::new(&data_dir, key)?;
        Self::open_with_dependencies(
            data_dir,
            Arc::new(store),
            Arc::new(cn_security::SystemClock),
            Arc::new(web_credentials::NoBiometrics),
            None,
        )
    }

    /// Construct an isolated instance with injectable keyring/clock/biometric/KDF for tests.
    pub fn open_with_dependencies(
        data_dir: PathBuf,
        keyring: Arc<dyn CredentialStore>,
        clock: Arc<dyn Clock>,
        biometric: Arc<dyn BiometricVerifier>,
        kdf_override: Option<KdfParams>,
    ) -> AppResult<Self> {
        fs::create_dir_all(&data_dir)?;
        let security = SecurityManager::with_dependencies(
            &data_dir,
            keyring,
            clock,
            biometric,
            kdf_override.clone(),
        )?;
        Self::from_security(data_dir, security, kdf_override)
    }

    fn from_security(
        data_dir: PathBuf,
        security: SecurityManager,
        kdf_override: Option<KdfParams>,
    ) -> AppResult<Self> {
        let registry = WorkspaceRegistry::load(&data_dir)?;
        let external_temp = ExternalTempManager::new(&data_dir);
        let device_id = load_or_create_device_id(&data_dir)?;
        let bg_cfg = load_background_config_file(&data_dir);
        Ok(Self {
            data_dir,
            security,
            registry: RwLock::new(registry),
            open_dbs: RwLock::new(HashMap::new()),
            hlc_clock: HlcClock::new(device_id),
            unlocked_node_ids: RwLock::new(HashSet::new()),
            external_temp,
            kdf_override,
            sync_states: RwLock::new(HashMap::new()),
            cached_recovery_words: RwLock::new(None),
            background_config: RwLock::new(bg_cfg),
            backup_gate: Mutex::new(()),
            snapshot_limit: RwLock::new(None),
            last_trash_sweep: Mutex::new(None),
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn security(&self) -> &SecurityManager {
        &self.security
    }

    pub fn hlc_clock(&self) -> &HlcClock {
        &self.hlc_clock
    }

    pub fn registry(&self) -> &RwLock<WorkspaceRegistry> {
        &self.registry
    }

    pub fn sync_states(&self) -> &RwLock<HashMap<String, SyncStateKind>> {
        &self.sync_states
    }

    pub fn open_db_count(&self) -> usize {
        self.open_dbs.read().len()
    }

    /// Immediately close & drop all cached SQLCipher connections, clear unlocked node IDs,
    /// wipe cached recovery words, and shred all external temp files.
    pub fn close_all_dbs_and_wipe_temps(&self) {
        self.open_dbs.write().clear();
        self.unlocked_node_ids.write().clear();
        *self.cached_recovery_words.write() = None;
        self.external_temp.wipe_all();
    }

    /// Wipe external temp files (called on both QuickLocked and DeepLocked transitions).
    pub fn wipe_external_temps(&self) {
        self.external_temp.wipe_all();
    }

    /// React to any lock state transition (closing DBs immediately on `DeepLocked`).
    pub fn on_lock_state_changed(&self, state: LockState) {
        match state {
            LockState::DeepLocked => self.close_all_dbs_and_wipe_temps(),
            LockState::QuickLocked => {
                self.evict_private_workspaces(None);
                self.wipe_external_temps();
            }
            LockState::Unlocked => {}
        }
    }

    /// Check grace escalation timer and immediately close DBs if escalated to `DeepLocked`.
    pub fn poll_grace_escalation(&self) -> Option<SecurityLockChangedEvent> {
        let ev = self.security.check_grace_escalation();
        if let Some(ref e) = ev {
            self.on_lock_state_changed(e.lock_state);
        }
        ev
    }

    /// Handle an OS-level lock/sleep/idle/minimize event.
    pub fn handle_system_lock_event(
        &self,
        event: SystemLockEvent,
    ) -> Option<SecurityLockChangedEvent> {
        let ev = self.security.handle_system_event(event);
        if let Some(ref e) = ev {
            self.on_lock_state_changed(e.lock_state);
        }
        ev
    }

    /// Load all registered workspaces' `vault.meta` files from disk.
    pub fn load_all_vault_metas(&self) -> Vec<VaultMeta> {
        let reg = self.registry.read();
        let mut metas = Vec::new();
        for entry in reg.list() {
            let meta_path = PathBuf::from(&entry.local_path).join("vault.meta");
            if let Ok(meta) = VaultMeta::load(&meta_path) {
                metas.push(meta);
            }
        }
        metas
    }

    fn save_vault_metas(&self, metas: &[VaultMeta]) -> AppResult<()> {
        let reg = self.registry.read();
        for meta in metas {
            if let Ok(path) = reg.vault_meta_path(&meta.workspace_id) {
                meta.save_atomic(&path)?;
            }
        }
        Ok(())
    }

    fn persist_recovery_envelope(&self, password: &str, words: &[String]) -> AppResult<()> {
        let kdf = self
            .kdf_override
            .clone()
            .unwrap_or_else(KdfParams::default_with_random_salt);
        let kek = derive_kek_password(password.as_bytes(), &kdf)?;
        let joined = Zeroizing::new(words.join(" "));
        let wrapped_words = wrap_secret_bytes(&kek, joined.as_bytes(), RECOVERY_ENVELOPE_AAD)?;
        let envelope = RecoveryEnvelopeFile {
            version: 1,
            kdf,
            wrapped_words,
        };
        let bytes = serde_json::to_vec_pretty(&envelope)?;
        write_bytes_atomic(&self.data_dir.join(RECOVERY_ENVELOPE_FILENAME), &bytes)?;
        *self.cached_recovery_words.write() = Some(joined);
        Ok(())
    }

    fn load_recovery_words_with_password(&self, password: &str) -> Option<Vec<String>> {
        let path = self.data_dir.join(RECOVERY_ENVELOPE_FILENAME);
        let bytes = fs::read(path).ok()?;
        let env: RecoveryEnvelopeFile = serde_json::from_slice(&bytes).ok()?;
        let kek = derive_kek_password(password.as_bytes(), &env.kdf).ok()?;
        let plain = unwrap_secret_bytes(&kek, &env.wrapped_words, RECOVERY_ENVELOPE_AAD).ok()?;
        let joined = Zeroizing::new(String::from_utf8(plain.to_vec()).ok()?);
        let words: Vec<String> = joined
            .split_whitespace()
            .map(|s| s.to_string())
            .collect();
        if words.len() == cn_crypto::RECOVERY_WORD_COUNT {
            *self.cached_recovery_words.write() = Some(joined);
            Some(words)
        } else {
            None
        }
    }

    fn get_recovery_words_for_new_vault(&self) -> AppResult<Vec<String>> {
        if let Some(ref cached) = *self.cached_recovery_words.read() {
            let words: Vec<String> = cached.split_whitespace().map(|s| s.to_string()).collect();
            if words.len() == cn_crypto::RECOVERY_WORD_COUNT {
                return Ok(words);
            }
        }
        if let Ok(pw) = self.security.get_cached_master_password() {
            if let Some(words) = self.load_recovery_words_with_password(&pw) {
                return Ok(words);
            }
        }
        cn_crypto::generate_recovery_words()
    }

    /// Enforce `SecurityGuard::require_workspace_unlocked` and return `(Arc<VaultDb>, Arc<VaultKeys>, workspace_dir)`.
    pub fn get_or_open_db(
        &self,
        workspace_id: &str,
    ) -> AppResult<(Arc<VaultDb>, Arc<VaultKeys>, PathBuf)> {
        let keys = self.security.require_workspace_unlocked(workspace_id)?;
        let ws_dir = self.registry.read().workspace_dir(workspace_id)?;

        if let Some(db) = self.open_dbs.read().get(workspace_id).cloned() {
            return Ok((db, keys, ws_dir));
        }

        let db_path = ws_dir.join("vault.db");
        let db = Arc::new(VaultDb::open(&db_path, workspace_id, &keys.db_key)?);
        if let Some(limit) = *self.snapshot_limit.read() {
            db.set_snapshot_limit(limit, true)?;
        }
        self.expire_trash(&db, &ws_dir)?;
        self.open_dbs
            .write()
            .insert(workspace_id.to_string(), Arc::clone(&db));
        Ok((db, keys, ws_dir))
    }

    /// Resolve active workspace display title for window privacy mask.
    pub fn active_workspace_display_name(&self) -> Option<String> {
        if self.security.lock_state() != LockState::Unlocked {
            return None;
        }
        let active_id = self
            .security
            .get_security_status()
            .active_workspace_id
            .or_else(|| self.registry.read().active_workspace_id().map(String::from))?;
        let (db, _, _) = self.get_or_open_db(&active_id).ok()?;
        let profile = db.get_workspace_profile().ok()?;
        Some(profile.name)
    }

    // ========================================================================
    // Security Commands
    // ========================================================================

    pub fn get_security_status(&self) -> SecurityStatus {
        let _ = self.poll_grace_escalation();
        let mut status = self.security.get_security_status();
        if status.active_workspace_id.is_none() {
            status.active_workspace_id =
                self.registry.read().active_workspace_id().map(String::from);
        }
        status
    }

    pub fn init_master_security(
        &self,
        input: InitMasterSecurityInput,
    ) -> AppResult<InitMasterSecurityResult> {
        self.initialize_security(input, false)
    }

    fn initialize_security(
        &self,
        input: InitMasterSecurityInput,
        pin_only: bool,
    ) -> AppResult<InitMasterSecurityResult> {
        let pin_format = input.pin_format.unwrap_or(PinFormat::Digits6);
        let pin_ref = input.pin_code.as_deref();
        let credential = Zeroizing::new(input.master_password);

        let (recovery_words, _status) = self.security.init_security(
            &credential,
            pin_ref,
            pin_format,
            input.enable_biometric,
            input.enable_keychain,
            pin_only,
        )?;

        self.persist_recovery_envelope(&credential, &recovery_words)?;

        // Create default encrypted workspace immediately with a welcoming starter page.
        let ws_name = input
            .initial_workspace_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("个人空间")
            .to_string();

        let ws = self.create_workspace_internal(
            CreateWorkspaceInput {
                name: ws_name,
                icon: Some("📓".to_string()),
                accent_color: Some("#2563eb".to_string()),
                custom_path: None,
                independent_password: None,
            },
            Some(&recovery_words),
        )?;

        self.security
            .set_active_workspace_id(Some(ws.id.clone()))?;
        self.registry
            .write()
            .set_active_workspace(Some(ws.id.clone()))?;

        // A failed tutorial write must never prevent users receiving their recovery words.
        let _ = self.install_guides(true);

        let status = self.get_security_status();
        Ok(InitMasterSecurityResult {
            recovery_words,
            default_workspace_id: ws.id,
            status,
        })
    }

    pub fn lock_client(&self, deep: bool, reason: &str) -> (SecurityLockChangedEvent, SecurityStatus) {
        let ev = self.security.lock_client(deep, reason);
        self.on_lock_state_changed(ev.lock_state);
        let status = self.get_security_status();
        (ev, status)
    }

    pub fn unlock_with_pin(&self, pin: &str) -> AppResult<SecurityStatus> {
        let metas = self.load_all_vault_metas();
        let res = self.security.unlock_with_pin(pin, &metas);
        if let Err(AppError::PinDisabledRequireMaster) = &res {
            self.close_all_dbs_and_wipe_temps();
        }
        let status = res?;
        if let Ok(pw) = self.security.get_cached_master_password() {
            let _ = self.load_recovery_words_with_password(&pw);
        }
        self.after_unlock();
        Ok(status)
    }

    pub fn unlock_with_password(&self, master_password: &str) -> AppResult<SecurityStatus> {
        let metas = self.load_all_vault_metas();
        let status = self
            .security
            .unlock_with_password(master_password, &metas)?;
        let _ = self.load_recovery_words_with_password(master_password);
        self.after_unlock();
        Ok(status)
    }

    pub fn unlock_with_biometric(&self, reason: &str) -> AppResult<SecurityStatus> {
        let metas = self.load_all_vault_metas();
        let status = self.security.unlock_with_biometric(reason, &metas)?;
        if let Ok(pw) = self.security.get_cached_master_password() {
            let _ = self.load_recovery_words_with_password(&pw);
        }
        self.after_unlock();
        Ok(status)
    }

    pub fn set_biometric_enabled(&self, enabled: bool) -> AppResult<SecurityStatus> {
        self.security.set_biometric_enabled(enabled)
    }

    pub fn unlock_with_recovery_kit(&self, input: UnlockRecoveryInput) -> AppResult<SecurityStatus> {
        let metas = self.load_all_vault_metas();
        let pin_ref = input.new_pin.as_deref();
        let (updated_metas, status) = self.security.unlock_with_recovery_kit(
            &input.mnemonic_words,
            &input.new_master_password,
            pin_ref,
            input.new_pin_format,
            &metas,
        )?;
        self.save_vault_metas(&updated_metas)?;
        self.persist_recovery_envelope(&input.new_master_password, &input.mnemonic_words)?;
        self.after_unlock();
        Ok(status)
    }

    pub fn update_security_policy(
        &self,
        input: UpdateSecurityPolicyInput,
    ) -> AppResult<SecurityStatus> {
        if self.get_security_status().pin_only && input.new_pin.is_some() {
            return Err(AppError::InvalidInput("请先验证当前 PIN。".into()));
        }
        self.security.update_security_policy(input)
    }

    pub fn rotate_master_password(
        &self,
        input: RotateMasterPasswordInput,
    ) -> AppResult<RotateMasterPasswordResult> {
        let metas = self.load_all_vault_metas();
        let recovery_words = self.load_recovery_words_with_password(&input.current_master_password);
        let (rotated_metas, result) = self.security.rotate_master_password(
            &input.current_master_password,
            &input.new_master_password,
            &metas,
        )?;
        self.save_vault_metas(&rotated_metas)?;
        if let Some(words) = recovery_words {
            self.persist_recovery_envelope(&input.new_master_password, &words)?;
        }
        Ok(result)
    }

    // ========================================================================
    // Workspace Commands
    // ========================================================================

    pub fn list_workspaces(&self) -> AppResult<Vec<WorkspaceSummary>> {
        self.security.require_unlocked()?;
        let entries = self.registry.read().list().to_vec();
        let sync_map = self.sync_states.read().clone();
        let mut out = Vec::with_capacity(entries.len());

        for entry in entries {
            let unlocked = self.security.is_workspace_unlocked(&entry.workspace_id);
            let ws_dir = PathBuf::from(&entry.local_path);
            let disk_usage_bytes = compute_workspace_disk_usage(&ws_dir);

            let (name, icon, accent_color, updated_at) = if unlocked {
                match self.get_or_open_db(&entry.workspace_id) {
                    Ok((db, _, _)) => {
                        let profile = db.get_workspace_profile().unwrap_or_default();
                        (
                            profile.name,
                            profile.icon,
                            profile.accent_color,
                            entry.created_at,
                        )
                    }
                    Err(_) => (
                        format!("加密空间 ({})", &entry.workspace_id[..6.min(entry.workspace_id.len())]),
                        "🔒".to_string(),
                        "#64748b".to_string(),
                        entry.created_at,
                    ),
                }
            } else {
                (
                    format!("高密空间 ({})", &entry.workspace_id[..6.min(entry.workspace_id.len())]),
                    "🔒".to_string(),
                    "#64748b".to_string(),
                    entry.created_at,
                )
            };

            out.push(WorkspaceSummary {
                id: entry.workspace_id.clone(),
                name,
                icon,
                accent_color,
                local_path: entry.local_path,
                key_mode: entry.key_mode,
                is_locked: !unlocked,
                is_encrypted: true,
                sync_provider: entry.sync_provider,
                sync_state: sync_map
                    .get(&entry.workspace_id)
                    .copied()
                    .unwrap_or(SyncStateKind::Idle),
                disk_usage_bytes,
                created_at: entry.created_at,
                updated_at,
            });
        }

        Ok(out)
    }

    pub fn create_workspace(&self, input: CreateWorkspaceInput) -> AppResult<WorkspaceSummary> {
        self.security.require_unlocked()?;
        self.create_workspace_internal(input, None)
    }

    fn create_workspace_internal(
        &self,
        input: CreateWorkspaceInput,
        explicit_recovery_words: Option<&[String]>,
    ) -> AppResult<WorkspaceSummary> {
        self.security.require_unlocked()?;
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(AppError::InvalidInput(
                "workspace name cannot be empty".to_string(),
            ));
        }
        let icon = input
            .icon
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("📓")
            .to_string();
        let accent_color = input
            .accent_color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("#2563eb")
            .to_string();

        let workspace_id = new_id();
        let (key_mode, vault_password) = match input.independent_password.as_deref() {
            Some(ind_pw) => {
                cn_core::validate_password(ind_pw)?;
                (KeyMode::IndependentPassword, Zeroizing::new(ind_pw.to_string()))
            }
            None => (
                KeyMode::SharedMaster,
                self.security.get_cached_master_password()?,
            ),
        };

        let recovery_words = match explicit_recovery_words {
            Some(w) => w.to_vec(),
            None => self.get_recovery_words_for_new_vault()?,
        };

        let (vault_meta, keys) = VaultMeta::create_new(
            &workspace_id,
            key_mode,
            &vault_password,
            &recovery_words,
            self.kdf_override.clone(),
        )?;

        let ws_dir = match input
            .custom_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(custom) => PathBuf::from(custom),
            None => self.registry.read().default_workspace_dir(&workspace_id),
        };

        let now = now_ms();
        let entry = WorkspaceRegistryEntry {
            workspace_id: workspace_id.clone(),
            local_path: ws_dir.to_string_lossy().to_string(),
            key_mode,
            sync_provider: cn_core::SyncProviderKind::None,
            independent_sync: false,
            created_at: now,
        };
        self.registry.write().register(entry)?;
        vault_meta.save_atomic(ws_dir.join("vault.meta"))?;

        let keys_arc = self.security.register_workspace_keys(&workspace_id, keys)?;
        let db = Arc::new(VaultDb::open(
            ws_dir.join("vault.db"),
            &workspace_id,
            &keys_arc.db_key,
        )?);
        let profile = WorkspaceProfile {
            name: name.clone(),
            icon: icon.clone(),
            accent_color: accent_color.clone(),
        };
        if let Some(limit) = *self.snapshot_limit.read() {
            db.set_snapshot_limit(limit, false)?;
        }
        db.set_workspace_profile(&profile, &self.hlc_clock)?;
        self.open_dbs.write().insert(workspace_id.clone(), db);

        Ok(WorkspaceSummary {
            id: workspace_id,
            name,
            icon,
            accent_color,
            local_path: ws_dir.to_string_lossy().to_string(),
            key_mode,
            is_locked: false,
            is_encrypted: true,
            sync_provider: cn_core::SyncProviderKind::None,
            sync_state: SyncStateKind::Idle,
            disk_usage_bytes: compute_workspace_disk_usage(&ws_dir),
            created_at: now,
            updated_at: now,
        })
    }

    pub fn update_workspace(&self, input: UpdateWorkspaceInput) -> AppResult<WorkspaceSummary> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        let mut profile = db.get_workspace_profile().unwrap_or_default();
        if let Some(name) = input.name {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(AppError::InvalidInput(
                    "workspace name cannot be empty".to_string(),
                ));
            }
            profile.name = trimmed.to_string();
        }
        if let Some(icon) = input.icon {
            if !icon.trim().is_empty() {
                profile.icon = icon.trim().to_string();
            }
        }
        if let Some(accent) = input.accent_color {
            if !accent.trim().is_empty() {
                profile.accent_color = accent.trim().to_string();
            }
        }
        db.set_workspace_profile(&profile, &self.hlc_clock)?;
        self.workspace_summary(&input.workspace_id)
    }

    pub fn switch_workspace(&self, workspace_id: &str) -> AppResult<WorkspaceSummary> {
        self.security.require_unlocked()?;

        // Require target workspace to be unlocked (will return WorkspaceLocked for locked independent vaults).
        let _ = self.get_or_open_db(workspace_id)?;

        self.evict_private_workspaces(Some(workspace_id));

        self.security
            .set_active_workspace_id(Some(workspace_id.to_string()))?;
        self.registry
            .write()
            .set_active_workspace(Some(workspace_id.to_string()))?;

        self.workspace_summary(workspace_id)
    }

    pub fn unlock_independent_workspace(
        &self,
        workspace_id: &str,
        password: &str,
    ) -> AppResult<WorkspaceSummary> {
        self.security.require_unlocked()?;
        let meta_path = self.registry.read().vault_meta_path(workspace_id)?;
        let meta = VaultMeta::load(&meta_path)?;
        if meta.key_mode != KeyMode::IndependentPassword || meta.workspace_id != workspace_id {
            return Err(AppError::InvalidInput("请选择独立密码工作空间".into()));
        }
        self.security
            .unlock_independent_workspace(&meta, password)
            .map_err(|_| AppError::InvalidCredentials {
                remaining_attempts: u8::MAX,
            })?;
        if let Err(err) = self.append_private_access(workspace_id, None) {
            self.security.evict_workspace_keys(workspace_id);
            self.open_dbs.write().remove(workspace_id);
            return Err(err);
        }
        self.workspace_summary(workspace_id)
    }

    pub fn workspace_summary(&self, workspace_id: &str) -> AppResult<WorkspaceSummary> {
        let list = self.list_workspaces()?;
        list.into_iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| AppError::NotFound(format!("workspace '{workspace_id}' not found")))
    }

    pub fn move_page_cross_workspace(
        &self,
        input: MovePageCrossWorkspaceInput,
    ) -> AppResult<PageMeta> {
        let (src_db, src_keys, src_dir) = self.get_or_open_db(&input.source_workspace_id)?;
        let (dst_db, dst_keys, dst_dir) = self.get_or_open_db(&input.target_workspace_id)?;
        let stage = tempfile::tempdir_in(&dst_dir)?;
        fs::create_dir(stage.path().join("blobs"))?;
        let check = || -> AppResult<()> {
            self.security.require_workspace_unlocked(&input.source_workspace_id)?;
            self.security.require_workspace_unlocked(&input.target_workspace_id)?;
            Ok(())
        };
        src_db.transfer_page_to(
            &dst_db, &input, &self.hlc_clock,
            |ids| {
                for id in ids {
                    check()?;
                    let src = cn_storage::blob_file_path(&src_dir, id)?;
                    if !src.is_file() {
                        return Err(AppError::InvalidInput("原空间缺少附件或缩略图，请先完成下载".into()));
                    }
                    let path = cn_storage::blob_file_path(stage.path(), id)?;
                    fs::create_dir_all(path.parent().unwrap())?;
                    fs::copy(src, &path)?;
                    restore::verify_or_reencrypt_blob(
                        &path, id, &input.source_workspace_id, &src_keys,
                        &input.target_workspace_id, Some(&dst_keys),
                    )?;
                }
                Ok(())
            },
            || {
                check()?;
                restore::for_each_archived_blob(stage.path(), |path, id| {
                    let dest = cn_storage::blob_file_path(&dst_dir, id)?;
                    if dest.try_exists()? {
                        // Deduplicate only after authenticating the destination.
                        return restore::verify_or_reencrypt_blob(
                            &dest, id, &input.target_workspace_id, &dst_keys,
                            &input.target_workspace_id, None,
                        );
                    }
                    fs::create_dir_all(dest.parent().unwrap())?;
                    tempfile::TempPath::try_from_path(path)?.persist_noclobber(dest)
                        .map_err(|e| e.error)?;
                    Ok(())
                })?;
                check()
            },
        )
    }

    // ========================================================================
    // Page & Folder Commands
    // ========================================================================

    pub fn get_page_tree(&self, workspace_id: &str) -> AppResult<Vec<PageNode>> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.get_page_tree()
    }

    /// Called under the server's single writer lock before dispatching a command.
    pub fn set_snapshot_limit(&self, limit: u16) -> AppResult<()> {
        let mut current = self.snapshot_limit.write();
        if *current != Some(limit) {
            for db in self.open_dbs.read().values() {
                db.set_snapshot_limit(limit, true)?;
            }
            *current = Some(limit);
        }
        Ok(())
    }

    fn expire_trash(&self, db: &VaultDb, dir: &Path) -> AppResult<()> {
        let blobs = db.purge_expired_trash(&self.hlc_clock)?;
        shred_blob_files(dir, &blobs)?;
        Ok(())
    }

    /// Locked vaults catch up when opened. Maintenance never unlocks a vault.
    pub fn sweep_trash_if_due(&self) {
        if self.security.lock_state() != LockState::Unlocked {
            return;
        }
        let mut last = self.last_trash_sweep.lock();
        if last.is_some_and(|t| t.elapsed().as_secs() < 3600) {
            return;
        }
        let ids: Vec<_> = self.open_dbs.read().keys().cloned().collect();
        for id in ids {
            if let Ok((db, _, dir)) = self.get_or_open_db(&id) {
                if let Err(error) = self.expire_trash(&db, &dir) {
                    eprintln!("CloudNotes trash cleanup failed: {error}");
                }
            }
        }
        *last = Some(std::time::Instant::now());
    }

    pub fn list_trash(&self, workspace_id: &str) -> AppResult<Vec<PageNode>> {
        let (db, _, dir) = self.get_or_open_db(workspace_id)?;
        self.expire_trash(&db, &dir)?;
        db.list_trash()
    }

    pub fn create_page(&self, input: CreatePageInput) -> AppResult<PageMeta> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.create_page(&input, &self.hlc_clock)
    }

    pub fn move_page(&self, input: MovePageInput) -> AppResult<PageMeta> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.move_page(&input, &self.hlc_clock)
    }

    pub fn update_page_meta(&self, input: UpdatePageMetaInput) -> AppResult<PageMeta> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.update_page_meta(&input, &self.hlc_clock)
    }

    pub fn trash_page(&self, workspace_id: &str, page_id: &str) -> AppResult<Vec<String>> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.trash_page(page_id, &self.hlc_clock)
    }

    pub fn restore_page(&self, workspace_id: &str, page_id: &str) -> AppResult<Vec<String>> {
        let (db, _, dir) = self.get_or_open_db(workspace_id)?;
        self.expire_trash(&db, &dir)?;
        db.restore_page(page_id, &self.hlc_clock)
    }

    pub fn purge_trash(
        &self,
        workspace_id: &str,
        page_ids: Option<Vec<String>>,
    ) -> AppResult<u32> {
        let (db, _, ws_dir) = self.get_or_open_db(workspace_id)?;
        let orphaned_blobs = db.purge_trash(page_ids.as_deref(), &self.hlc_clock)?;
        let shredded = shred_blob_files(&ws_dir, &orphaned_blobs)?;
        Ok(shredded)
    }

    pub fn get_folder_items(
        &self,
        workspace_id: &str,
        folder_id: &str,
    ) -> AppResult<FolderItemsResponse> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.get_folder_items(folder_id)
    }

    // ========================================================================
    // Block, Backlink & Snapshot Commands
    // ========================================================================

    pub fn workspace_overview(&self, ws: &str) -> AppResult<cn_core::WorkspaceOverview> {
        self.get_or_open_db(ws)?.0.workspace_overview()
    }

    pub fn record_page_visit(&self, ws: &str, page: &str) -> AppResult<()> {
        self.get_or_open_db(ws)?.0.record_page_visit(page, &self.hlc_clock)?;
        if self.is_private_workspace(ws) {
            self.append_private_access(ws, Some(page))?;
        }
        Ok(())
    }

    pub fn update_workbench_preferences(
        &self, ws: &str, prefs: &cn_core::WorkbenchPreferences,
    ) -> AppResult<()> {
        self.get_or_open_db(ws)?.0.update_workbench_preferences(prefs, &self.hlc_clock)
    }

    pub fn create_template_note(
        &self, ws: &str, template: cn_core::BuiltInTemplate, date: &str, automatic: bool,
    ) -> AppResult<Option<PageMeta>> {
        self.get_or_open_db(ws)?.0.create_template_note(template, date, automatic, &self.hlc_clock)
    }

    pub fn get_page_blocks(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> AppResult<PageBlocksResponse> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.get_page_blocks(page_id)
    }

    pub fn apply_block_mutations(
        &self,
        input: ApplyBlockMutationsInput,
    ) -> AppResult<ApplyBlockMutationsResult> {
        // Legacy service clients, including MCP append, may only insert new IDs.
        self.apply_checked_block_mutations(input.into())
    }

    pub fn apply_checked_block_mutations(
        &self,
        input: cn_core::CheckedBlockMutationsInput,
    ) -> AppResult<ApplyBlockMutationsResult> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.apply_checked_block_mutations(&input, &self.hlc_clock)
    }

    pub fn draft_cache_key(&self, ws: &str) -> AppResult<(String, [u8; 32])> {
        self.get_or_open_db(ws)?.0.draft_cache_key()
    }

    pub fn get_page_draft(&self, ws: &str, page: &str, client: &str) -> AppResult<Option<cn_core::PageDraft>> {
        self.get_or_open_db(ws)?.0.get_page_draft(page, client)
    }

    pub fn save_page_draft(&self, ws: &str, page: &str, client: &str, draft: &cn_core::PageDraft) -> AppResult<()> {
        self.get_or_open_db(ws)?.0.save_page_draft(page, client, draft)
    }

    pub fn delete_page_draft(&self, ws: &str, page: &str, client: &str, id: &str) -> AppResult<()> {
        self.get_or_open_db(ws)?.0.delete_page_draft(page, client, id)
    }

    pub fn get_snapshot_blocks(&self, ws: &str, page: &str, id: &str) -> AppResult<Vec<cn_core::BlockRecord>> {
        self.get_or_open_db(ws)?.0.get_snapshot_blocks(page, id)
    }

    pub fn create_snapshot_copy(&self, ws: &str, page: &str, id: &str) -> AppResult<PageMeta> {
        self.get_or_open_db(ws)?.0.copy_snapshot(page, id, &self.hlc_clock)
    }

    pub fn get_backlinks(
        &self,
        workspace_id: &str,
        target_page_id: &str,
        target_block_id: Option<&str>,
    ) -> AppResult<Vec<BacklinkItem>> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.get_backlinks(target_page_id, target_block_id)
    }

    pub fn get_block_preview(
        &self,
        workspace_id: &str,
        target_block_id: &str,
    ) -> AppResult<BlockPreview> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.get_block_preview(target_block_id)
    }

    pub fn list_page_snapshots(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> AppResult<Vec<PageSnapshotMeta>> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.list_page_snapshots(page_id)
    }

    pub fn create_page_snapshot(
        &self,
        workspace_id: &str,
        page_id: &str,
        reason: Option<&str>,
    ) -> AppResult<PageSnapshotMeta> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.create_page_snapshot(page_id, reason.unwrap_or("manual"))
    }

    pub fn restore_page_snapshot(
        &self,
        workspace_id: &str,
        page_id: &str,
        snapshot_id: &str,
        expected_hlcs: &std::collections::BTreeMap<String, String>,
    ) -> AppResult<PageBlocksResponse> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.restore_checked_page_snapshot(page_id, snapshot_id, expected_hlcs, &self.hlc_clock)
    }

    // ========================================================================
    // Attachments Commands
    // ========================================================================

    pub fn ingest_attachment_path(
        &self,
        input: IngestAttachmentPathInput,
    ) -> AppResult<AttachmentMeta> {
        let (db, keys, ws_dir) = self.get_or_open_db(&input.workspace_id)?;
        let path = PathBuf::from(&input.file_path);
        if !path.exists() {
            return Err(AppError::NotFound(format!(
                "file not found: {}",
                path.display()
            )));
        }
        let original_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "attachment.bin".to_string());
        let plaintext = fs::read(&path)?;
        let cipher = CnCryptoBlobCipher::new(keys);
        db.ingest_attachment(
            &ws_dir,
            &cipher,
            &input.page_id,
            input.block_id.as_deref(),
            &original_name,
            None,
            &plaintext,
            &self.hlc_clock,
        )
    }

    pub fn ingest_attachment_bytes(
        &self,
        input: IngestAttachmentBytesInput,
    ) -> AppResult<AttachmentMeta> {
        let (db, keys, ws_dir) = self.get_or_open_db(&input.workspace_id)?;
        let cipher = CnCryptoBlobCipher::new(keys);
        db.ingest_attachment(
            &ws_dir,
            &cipher,
            &input.page_id,
            input.block_id.as_deref(),
            &input.original_name,
            input.mime_type.as_deref(),
            &input.bytes,
            &self.hlc_clock,
        )
    }

    /// Decrypt an attachment to controlled `temp_external/<session>/` for opening with an external app.
    pub fn prepare_attachment_external(
        &self,
        workspace_id: &str,
        attachment_id: &str,
    ) -> AppResult<PathBuf> {
        let (db, keys, ws_dir) = self.get_or_open_db(workspace_id)?;
        let att = db.get_attachment(attachment_id)?;
        let cipher = CnCryptoBlobCipher::new(keys);
        let plaintext = db.read_blob(&ws_dir, &cipher, &att.blob_id)?;
        self.external_temp
            .write_temp_file(&att.id, &att.original_name, &plaintext)
    }

    // ========================================================================
    // Search, Tags & Quick Capture Commands
    // ========================================================================

    pub fn update_canvas_position(&self, ws: &str, page: &str, x: u32, y: u32) -> AppResult<()> {
        let (db, _, _) = self.get_or_open_db(ws)?;
        let meta = db.get_page_meta(page)?;
        if meta.is_deleted || meta.is_node_locked || x > 100_000 || y > 100_000 {
            return Err(AppError::InvalidInput("白板位置无效".into()));
        }
        db.set_kv(&format!("canvas.{page}"), &serde_json::to_string(&(x,y))?, &self.hlc_clock)?;
        Ok(())
    }

    pub fn library_index(&self, ws: &str) -> AppResult<cn_core::LibraryIndex> {
        self.get_or_open_db(ws)?.0.library_index()
    }

    pub fn search_history(&self, ws: &str, term: Option<&str>) -> AppResult<Vec<String>> {
        self.get_or_open_db(ws)?.0.search_history(term)
    }

    pub fn delete_tag(&self, ws: &str, tag: &str) -> AppResult<()> {
        self.get_or_open_db(ws)?.0.delete_tag(tag, &self.hlc_clock)
    }

    pub fn search_workspace(&self, query: SearchQuery) -> AppResult<Vec<SearchHit>> {
        self.security.require_unlocked()?;
        let unlocked_nodes = self.unlocked_node_ids.read().clone();

        let target_ws_ids: Vec<String> = match &query.workspace_ids {
            Some(ids) if !ids.is_empty() => ids
                .iter()
                .filter(|id| self.security.is_workspace_unlocked(id))
                .cloned()
                .collect(),
            _ => {
                // Default: search active workspace if unlocked, else all unlocked workspaces
                if let Some(active_id) = self.get_security_status().active_workspace_id {
                    if self.security.is_workspace_unlocked(&active_id) {
                        vec![active_id]
                    } else {
                        Vec::new()
                    }
                } else {
                    self.registry
                        .read()
                        .list()
                        .iter()
                        .filter(|e| self.security.is_workspace_unlocked(&e.workspace_id))
                        .map(|e| e.workspace_id.clone())
                        .collect()
                }
            }
        };

        let mut all_hits = Vec::new();
        for wid in target_ws_ids {
            if let Ok((db, _, _)) = self.get_or_open_db(&wid) {
                if let Ok(mut hits) = db.search(&query, &unlocked_nodes) {
                    all_hits.append(&mut hits);
                }
            }
        }
        all_hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        let limit = query.limit.unwrap_or(30).clamp(1, 200) as usize;
        all_hits.truncate(limit);
        Ok(all_hits)
    }

    pub fn list_tags(&self, workspace_id: &str) -> AppResult<Vec<TagItem>> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.list_tags()
    }

    pub fn upsert_tag(
        &self,
        workspace_id: &str,
        id: Option<&str>,
        name: &str,
        color: &str,
    ) -> AppResult<TagItem> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.upsert_tag(id, name, color, &self.hlc_clock)
    }

    pub fn list_page_tags(&self, workspace_id: &str) -> AppResult<std::collections::BTreeMap<String, Vec<TagItem>>> {
        self.get_or_open_db(workspace_id)?.0.list_page_tags()
    }

    pub fn change_page_tag(&self, ws: &str, page: &str, tag: &str, assigned: bool) -> AppResult<Vec<TagItem>> {
        self.get_or_open_db(ws)?.0.change_page_tag(page, tag, assigned, &self.hlc_clock)
    }

    pub fn set_page_tags(
        &self,
        workspace_id: &str,
        page_id: &str,
        tag_ids: &[String],
    ) -> AppResult<Vec<TagItem>> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.set_page_tags(page_id, tag_ids, &self.hlc_clock)
    }

    pub fn quick_capture_append(&self, input: QuickCaptureInput) -> AppResult<QuickCaptureResult> {
        let text = input.text.trim();
        if text.is_empty() {
            return Err(AppError::InvalidInput(
                "quick capture text cannot be empty".to_string(),
            ));
        }

        if self.security.lock_state() != LockState::Unlocked {
            let tag = match input.target {
                QuickCaptureTarget::Inbox => "inbox".to_string(),
                QuickCaptureTarget::DailyNote => "daily_note".to_string(),
            };
            let _ = self.security.enqueue_blind_capture(text, vec![tag])?;
            return Ok(QuickCaptureResult {
                queued_blind: true,
                page_id: None,
                block_id: None,
            });
        }

        let target_ws_id = input
            .workspace_id
            .or_else(|| self.get_security_status().active_workspace_id)
            .ok_or_else(|| AppError::NotFound("no active workspace".to_string()))?;

        let (page_id, block_id) =
            self.append_capture_to_workspace(&target_ws_id, input.target, text)?;
        Ok(QuickCaptureResult {
            queued_blind: false,
            page_id: Some(page_id),
            block_id: Some(block_id),
        })
    }

    fn append_capture_to_workspace(
        &self,
        workspace_id: &str,
        target: QuickCaptureTarget,
        text: &str,
    ) -> AppResult<(String, String)> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        Self::append_capture(&db, &self.hlc_clock, target, text)
    }

    /// Reuse the same inbox, ordering and block representation in a local replica.
    pub fn append_capture(
        db: &VaultDb, clock: &HlcClock, target: QuickCaptureTarget, text: &str,
    ) -> AppResult<(String, String)> {
        let workspace_id = db.workspace_id();
        let (page_title, page_icon) = match target {
            QuickCaptureTarget::Inbox => ("收集箱".to_string(), "📥".to_string()),
            QuickCaptureTarget::DailyNote => (
                format!("日记 {}", Local::now().format("%Y-%m-%d")),
                "📅".to_string(),
            ),
        };

        let tree = db.get_page_tree()?;
        let page_id = match tree
            .iter()
            .find(|p| p.parent_id.is_none() && p.title == page_title)
        {
            Some(existing) => existing.id.clone(),
            None => {
                let created = db.create_page(
                    &CreatePageInput {
                        workspace_id: workspace_id.to_string(),
                        parent_id: None,
                        after_page_id: None,
                        node_type: NodeType::Document,
                        title: page_title,
                        icon: Some(page_icon),
                        template_id: None,
                        is_template: Some(false),
                    },
                    clock,
                )?;
                created.id
            }
        };

        let existing_blocks = db.get_page_blocks(&page_id)?;
        let last_order = existing_blocks
            .blocks
            .iter()
            .filter(|b| b.parent_id.is_none())
            .map(|b| b.order_key.as_str())
            .max();
        let order_key = key_between(last_order, None, clock.device_id());
        let block_id = new_id();
        let stamp = Local::now().format("%H:%M").to_string();
        let formatted = format!("[{stamp}] {text}");

        db.apply_block_mutations(
            &page_id,
            &[BlockMutation::UpsertBlock {
                id: block_id.clone(),
                parent_id: None,
                order_key,
                block_type: "paragraph".to_string(),
                props_json: "{}".to_string(),
                content_json: serde_json::json!([{ "type": "text", "text": formatted }]).to_string(),
                plain_text: formatted,
            }],
            clock,
        )?;

        Ok((page_id, block_id))
    }

    fn drain_blind_captures_into_active_workspace(&self) -> AppResult<usize> {
        let entries = self.security.drain_blind_captures()?;
        if entries.is_empty() {
            return Ok(0);
        }
        let Some(active_ws) = self.get_security_status().active_workspace_id else {
            return Ok(0);
        };
        if !self.security.is_workspace_unlocked(&active_ws) {
            return Ok(0);
        }
        let mut count = 0;
        for entry in entries {
            let target = if entry.tags.iter().any(|t| t == "daily_note") {
                QuickCaptureTarget::DailyNote
            } else {
                QuickCaptureTarget::Inbox
            };
            let _ = self.append_capture_to_workspace(&active_ws, target, &entry.content);
            count += 1;
        }
        Ok(count)
    }

    // -----------------------------------------------------------------------
    // Multi-View Databases (SQLCipher encrypted)
    // -----------------------------------------------------------------------

    pub fn list_databases(&self, workspace_id: &str) -> AppResult<Vec<DatabaseMeta>> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.list_databases()
    }

    pub fn get_database(
        &self,
        workspace_id: &str,
        database_id: &str,
    ) -> AppResult<DatabaseFullData> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.get_database(database_id)
    }

    pub fn get_database_by_page_id(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> AppResult<Option<DatabaseFullData>> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.get_database_by_page_id(page_id)
    }

    pub fn get_row_database_context(
        &self,
        workspace_id: &str,
        page_id: &str,
    ) -> AppResult<Option<RowDatabaseContext>> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.get_row_database_context(page_id)
    }

    pub fn create_database(&self, input: CreateDatabaseInput) -> AppResult<DatabaseFullData> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.create_database(&input, &self.hlc_clock)
    }

    pub fn update_database(&self, input: UpdateDatabaseInput) -> AppResult<DatabaseMeta> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.update_database(&input, &self.hlc_clock)
    }

    pub fn create_database_field(
        &self,
        input: CreateDatabaseFieldInput,
    ) -> AppResult<DatabaseFieldDef> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.create_database_field(&input, &self.hlc_clock)
    }

    pub fn update_database_field(
        &self,
        input: UpdateDatabaseFieldInput,
    ) -> AppResult<DatabaseFieldDef> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.update_database_field(&input, &self.hlc_clock)
    }

    pub fn delete_database_field(
        &self,
        workspace_id: &str,
        database_id: &str,
        field_id: &str,
    ) -> AppResult<()> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.delete_database_field(database_id, field_id, &self.hlc_clock)
    }

    pub fn create_database_view(
        &self,
        input: CreateDatabaseViewInput,
    ) -> AppResult<DatabaseViewDef> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.create_database_view(&input, &self.hlc_clock)
    }

    pub fn update_database_view(
        &self,
        input: UpdateDatabaseViewInput,
    ) -> AppResult<DatabaseViewDef> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.update_database_view(&input, &self.hlc_clock)
    }

    pub fn delete_database_view(
        &self,
        workspace_id: &str,
        database_id: &str,
        view_id: &str,
    ) -> AppResult<()> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.delete_database_view(database_id, view_id, &self.hlc_clock)
    }

    pub fn create_database_row(
        &self,
        input: CreateDatabaseRowInput,
    ) -> AppResult<DatabaseRowItem> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.create_database_row(&input, &self.hlc_clock)
    }

    pub fn update_database_row(
        &self,
        input: UpdateDatabaseRowInput,
    ) -> AppResult<DatabaseRowItem> {
        let (db, _, _) = self.get_or_open_db(&input.workspace_id)?;
        db.update_database_row(&input, &self.hlc_clock)
    }

    pub fn delete_database_row(
        &self,
        workspace_id: &str,
        database_id: &str,
        row_id: &str,
    ) -> AppResult<()> {
        let (db, _, _) = self.get_or_open_db(workspace_id)?;
        db.delete_database_row(database_id, row_id, &self.hlc_clock)
    }

    // -----------------------------------------------------------------------
    // Local MCP Server Configuration Persistence
    // -----------------------------------------------------------------------

    pub fn load_mcp_config(&self) -> AppResult<McpServerConfig> {
        let path = self.data_dir.join("mcp_config.json");
        if path.exists() {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(mut cfg) = serde_json::from_str::<McpServerConfig>(&raw) {
                    if cfg.auth_token.trim().is_empty() {
                        cfg.auth_token = generate_mcp_auth_token();
                        let _ = self.save_mcp_config(&cfg);
                    }
                    return Ok(cfg);
                }
            }
        }
        let mut cfg = McpServerConfig::default();
        cfg.auth_token = generate_mcp_auth_token();
        let _ = self.save_mcp_config(&cfg);
        Ok(cfg)
    }

    pub fn save_mcp_config(&self, cfg: &McpServerConfig) -> AppResult<()> {
        let path = self.data_dir.join("mcp_config.json");
        let bytes = serde_json::to_vec_pretty(cfg)?;
        write_bytes_atomic(&path, &bytes)?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Background Run & OS Startup Preferences
    // -----------------------------------------------------------------------

    pub fn get_background_config(&self) -> BackgroundRunConfig {
        self.background_config.read().clone()
    }

    pub fn update_background_config(
        &self,
        next: BackgroundRunConfig,
        apply_os_startup: bool,
    ) -> AppResult<BackgroundRunConfig> {
        let path = self.data_dir.join("background_config.json");
        let bytes = serde_json::to_vec_pretty(&next)?;
        write_bytes_atomic(&path, &bytes)?;
        *self.background_config.write() = next.clone();
        if apply_os_startup {
            apply_os_launch_at_startup(next.launch_at_startup)?;
        }
        Ok(next)
    }
}

impl McpBackend for AppCoreService {
    fn require_unlocked(&self) -> AppResult<()> {
        self.security.require_unlocked()
    }

    fn list_workspaces(&self) -> AppResult<Vec<WorkspaceSummary>> {
        AppCoreService::list_workspaces(self)
    }

    fn get_page_tree(&self, workspace_id: &str) -> AppResult<Vec<PageNode>> {
        AppCoreService::get_page_tree(self, workspace_id)
    }

    fn get_page_blocks(&self, workspace_id: &str, page_id: &str) -> AppResult<PageBlocksResponse> {
        AppCoreService::get_page_blocks(self, workspace_id, page_id)
    }

    fn get_backlinks(
        &self,
        workspace_id: &str,
        target_page_id: &str,
        target_block_id: Option<&str>,
    ) -> AppResult<Vec<BacklinkItem>> {
        AppCoreService::get_backlinks(self, workspace_id, target_page_id, target_block_id)
    }

    fn search_workspace(&self, query: SearchQuery) -> AppResult<Vec<SearchHit>> {
        AppCoreService::search_workspace(self, query)
    }

    fn create_page(&self, input: CreatePageInput) -> AppResult<PageMeta> {
        AppCoreService::create_page(self, input)
    }

    fn apply_block_mutations(&self, input: ApplyBlockMutationsInput) -> AppResult<u32> {
        let res = AppCoreService::apply_block_mutations(self, input)?;
        Ok(res.applied_count)
    }

    fn quick_capture_append(&self, input: QuickCaptureInput) -> AppResult<QuickCaptureResult> {
        AppCoreService::quick_capture_append(self, input)
    }

    fn list_databases(&self, workspace_id: &str) -> AppResult<Vec<DatabaseMeta>> {
        AppCoreService::list_databases(self, workspace_id)
    }

    fn get_database(&self, workspace_id: &str, database_id: &str) -> AppResult<DatabaseFullData> {
        AppCoreService::get_database(self, workspace_id, database_id)
    }

    fn create_database_row(&self, input: CreateDatabaseRowInput) -> AppResult<DatabaseRowItem> {
        AppCoreService::create_database_row(self, input)
    }

    fn update_database_row(&self, input: UpdateDatabaseRowInput) -> AppResult<DatabaseRowItem> {
        AppCoreService::update_database_row(self, input)
    }
}

fn load_background_config_file(data_dir: &Path) -> BackgroundRunConfig {
    let path = data_dir.join("background_config.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<BackgroundRunConfig>(&raw) {
            return cfg;
        }
    }
    BackgroundRunConfig::default()
}

fn apply_os_launch_at_startup(enable: bool) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x08000000;
        const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        const VALUE_NAME: &str = "CloudNotes";

        if enable {
            let exe = std::env::current_exe()?;
            let quoted = format!("\"{}\"", exe.display());
            let status = Command::new("reg")
                .args(["add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", &quoted, "/f"])
                .creation_flags(CREATE_NO_WINDOW)
                .status()?;
            if !status.success() {
                return Err(AppError::IoError("注册 Windows 开机自启动失败".to_string()));
            }
        } else {
            let _ = Command::new("reg")
                .args(["delete", RUN_KEY, "/v", VALUE_NAME, "/f"])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enable;
    }
    Ok(())
}

fn load_or_create_device_id(data_dir: &Path) -> AppResult<String> {
    let path = data_dir.join("device.id");
    if path.exists() {
        let existing = fs::read_to_string(&path)?.trim().to_string();
        if !existing.is_empty() {
            return Ok(existing);
        }
    }
    // HLC keeps the first eight characters. ULID's prefix is a timestamp,
    // which would give two devices initialized together the same sync ID.
    let id: String = new_id().chars().rev().take(8).collect();
    write_bytes_atomic(&path, id.as_bytes())?;
    Ok(id)
}
