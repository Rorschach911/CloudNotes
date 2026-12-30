//! Native-only encrypted replicas for authenticated CloudNotes connections.
//! A replica is authoritative for the UI only after the initial pull commits.
mod files;
mod rpc;
#[cfg(test)]
mod tests;
mod vault;

use super::{http, origin, valid_id, Endpoint, RemoteState, Reply, Result, EXPIRED, MISMATCH};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use cn_core::{AppError, AppResult, HlcClock, KeyMode};
use cn_crypto::{hkdf_sha256_32, hmac_sha256, VaultKeys};
use cn_security::OsKeyringStore;
use cn_service::AppCoreService;
use cn_storage::{replica::ReplicaReply, VaultDb};
use parking_lot::{Mutex, RwLock};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::State;
use tokio::sync::Notify;
use vault::{Access, Vault};
use zeroize::Zeroizing;

const LOCKED: &str = "LOCKED";
const SESSION_EXPIRED: &str = "SESSION_EXPIRED";
// Serialize profile creation, unlock attempts and key removal even across
// connection replacements. Never hold this mutex over a network operation.
static PROFILES: Mutex<()> = Mutex::new(());

struct Space {
    db: Arc<VaultDb>,
    keys: Arc<VaultKeys>,
    dir: PathBuf,
    clock: Arc<HlcClock>,
    active: Arc<AtomicBool>,
}

impl Space {
    fn new(vault: &Vault, id: &str, active: Arc<AtomicBool>) -> AppResult<Self> {
        if !valid_id(id) {
            return Err(AppError::InvalidInput("工作区编号无效。".into()));
        }
        let dir = vault.dir.join(format!("space-{id}"));
        vault::check_path(&dir)?;
        for path in ["vault.db", "vault.db-wal", "vault.db-shm", "blobs"] {
            vault::check_path(&dir.join(path))?;
        }
        if vault.details.ready.iter().any(|ws| ws == id) && !dir.join("vault.db").is_file() {
            return Err(AppError::StorageError(
                "离线数据库缺失，已暂停同步。".into(),
            ));
        }
        cn_storage::ensure_workspace_layout(&dir)?;
        let dek = hkdf_sha256_32(&*vault.root, Some(id.as_bytes()), b"cn-offline-space-v1")?;
        let keys = Arc::new(VaultKeys::from_dek(&dek)?);
        let db = Arc::new(VaultDb::open(dir.join("vault.db"), id, &keys.db_key)?);
        db.init_replica_history()?;
        db.with_conn(|conn| {
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_offline_callouts ON blocks(page_id)
               WHERE block_type='callout' AND is_deleted=0",
            )
            .map_err(|e| AppError::StorageError(e.to_string()))
        })?;
        if let Some(limit) = vault.details.limit {
            db.set_snapshot_limit(limit, true)?;
        }
        let device = URL_SAFE_NO_PAD.encode(hmac_sha256(&*vault.root, b"cn-offline-writer-v1"));
        let clock = Arc::new(HlcClock::new(device));
        let last: Option<String> = db.with_conn(|conn| {
            conn.query_row("SELECT max(hlc) FROM (
                SELECT max(hlc) hlc FROM sync_ops UNION ALL SELECT max(hlc) FROM blocks
                UNION ALL SELECT max(hlc) FROM pages UNION ALL SELECT max(hlc) FROM tags
                UNION ALL SELECT max(hlc) FROM attachments UNION ALL SELECT max(hlc) FROM databases
                UNION ALL SELECT max(hlc) FROM database_fields UNION ALL SELECT max(hlc) FROM database_rows
                UNION ALL SELECT max(hlc) FROM database_views
                UNION ALL SELECT max(hlc) FROM workspace_kv WHERE hlc != 'local')", [], |row| row.get(0))
                .map_err(|e| AppError::StorageError(e.to_string()))
        })?;
        if let Some(last) = last {
            clock.observe(&last);
        }
        Ok(Self {
            db,
            keys,
            dir,
            clock,
            active,
        })
    }
}

pub(super) struct Cache {
    id: String,
    session: String,
    active: Arc<AtomicBool>,
    cancelled: Notify,
    vault: Mutex<Vault>,
    spaces: RwLock<BTreeMap<String, Arc<Space>>>,
    operations: RwLock<()>,
    syncing: tokio::sync::Mutex<()>,
    refreshed: Mutex<Option<Instant>>,
    online: AtomicBool,
    last_input: Mutex<Instant>,
}

fn readable(err: AppError) -> String {
    match err {
        AppError::InvalidInput(msg) | AppError::SyncTransportError(msg) => msg,
        AppError::CryptoIntegrityFailed(_) => {
            "本机凭据或加密数据完整性校验失败，已保留缓存。".into()
        }
        AppError::ClientLocked { .. } => LOCKED.into(),
        AppError::IoError(_) | AppError::StorageError(_) => {
            "无法访问加密缓存，请检查系统钥匙串和磁盘空间。".into()
        }
        _ => serde_json::to_string(&err).unwrap_or_else(|_| "离线操作失败。".into()),
    }
}

fn response<T: DeserializeOwned>(reply: Reply) -> Result<T> {
    let body = Zeroizing::new(reply.body);
    match reply.status {
        200 => serde_json::from_str(&body).map_err(|_| MISMATCH.into()),
        401 => Err(SESSION_EXPIRED.into()),
        423 => Err(LOCKED.into()),
        404 => Err("服务器尚不支持离线同步，请升级服务端。".into()),
        status => Err(serde_json::from_str::<AppError>(&body)
            .map(readable)
            .unwrap_or_else(|_| format!("同步失败 (HTTP {status})，本机修改已保留。"))),
    }
}

async fn access(endpoint: &Endpoint, session: &str) -> Result<Access> {
    if !endpoint
        .session
        .lock()
        .as_ref()
        .is_some_and(|s| s.id == session)
    {
        return Err(SESSION_EXPIRED.into());
    }
    response(
        endpoint
            .request("account/offline", None, Some(session))
            .await?,
    )
}

fn base(core: &AppCoreService) -> (PathBuf, OsKeyringStore) {
    (
        core.data_dir().join("offline-v1"),
        OsKeyringStore::for_data_dir(core.data_dir()),
    )
}

fn allowed(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| {
        url.scheme() == "https"
            || match url.host() {
                Some(url::Host::Domain("localhost")) => true,
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                _ => false,
            }
    })
}

impl Cache {
    fn new(vault: Vault, online: bool) -> AppResult<Arc<Self>> {
        let active = Arc::new(AtomicBool::new(true));
        let mut spaces = BTreeMap::new();
        for ws in &vault.details.workspaces {
            if ws.key_mode == KeyMode::SharedMaster && !ws.is_locked {
                spaces.insert(
                    ws.id.clone(),
                    Arc::new(Space::new(&vault, &ws.id, active.clone())?),
                );
            }
        }
        Ok(Arc::new(Self {
            id: vault.id.clone(),
            session: vault.login()?.id,
            active,
            cancelled: Notify::new(),
            last_input: Mutex::new(Instant::now()),
            spaces: RwLock::new(spaces),
            vault: Mutex::new(vault),
            operations: RwLock::new(()),
            syncing: tokio::sync::Mutex::new(()),
            refreshed: Mutex::new(online.then(Instant::now)),
            online: AtomicBool::new(online),
        }))
    }

    pub(super) fn close(&self) {
        self.active.store(false, Ordering::Release);
        self.cancelled.notify_one();
        let _drain = self.operations.write();
    }

    pub(super) fn activity(&self, session: Option<&str>) {
        if session == Some(&self.session) && self.check().is_ok() {
            *self.last_input.lock() = Instant::now();
        }
    }

    pub(super) fn invalidate_manifest(&self) {
        *self.refreshed.lock() = None;
    }

    fn check(&self) -> Result<()> {
        let idle = self
            .vault
            .lock()
            .details
            .security
            .policy
            .auto_lock_idle_secs;
        // The UI coalesces trusted activity events. The native guard also
        // rejects late IPC when the WebView was suspended during a timeout.
        if idle != 0 && self.last_input.lock().elapsed().as_secs() >= idle.saturating_add(30) {
            self.active.store(false, Ordering::Release);
            self.cancelled.notify_one();
        }
        if self.active.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(LOCKED.into())
        }
    }

    fn ready(&self, id: &str) -> AppResult<Arc<Space>> {
        let locked = || AppError::WorkspaceLocked {
            workspace_id: id.to_owned(),
        };
        if !self.active.load(Ordering::Acquire)
            || !self.vault.lock().details.ready.iter().any(|ws| ws == id)
        {
            return Err(locked());
        }
        self.spaces.read().get(id).cloned().ok_or_else(locked)
    }

    fn pending(&self) -> AppResult<u64> {
        self.spaces.read().values().try_fold(0u64, |sum, space| {
            Ok(sum + space.db.count_unpushed_ops()? + space.db.pending_snapshots()?)
        })
    }

    fn status(&self, changed: &[String], more: bool, error: Option<String>) -> Result<Value> {
        self.check()?;
        let pending = self.pending().map_err(readable)?;
        let mut conflicts = 0;
        for space in self.spaces.read().values() {
            conflicts += space.db.list_sync_conflicts().map_err(readable)?.len();
        }
        let vault = self.vault.lock();
        let d = &vault.details;
        let initial = d.workspaces.iter().any(|ws| {
            ws.key_mode == KeyMode::SharedMaster && !ws.is_locked && !d.ready.contains(&ws.id)
        });
        Ok(json!({
            "id":self.id, "address":vault.address(), "session":self.session, "workspaces":d.workspaces,
            "ready":d.ready, "pending":pending, "pin":vault.has_pin(), "biometric":vault.has_biometric(), "conflicts":conflicts,
            "changed":changed, "more":error.is_none() && (more || initial || pending>0),
            "online":self.online.load(Ordering::Acquire), "error":error,
        }))
    }

    fn refresh(&self, access: &Access) -> AppResult<()> {
        let _guard = self.operations.read();
        let mut vault = self.vault.lock();
        if !self.active.load(Ordering::Acquire)
            || self.id != vault::cache_id(&access.factor, vault.address())
            || access.user["session_id"].as_str() != Some(&self.session)
        {
            return Err(AppError::InvalidInput(SESSION_EXPIRED.into()));
        }
        let mut spaces = self.spaces.write();
        if spaces.keys().any(|id| {
            !access
                .workspaces
                .iter()
                .any(|w| w.id == *id && w.key_mode == KeyMode::SharedMaster && !w.is_locked)
        }) {
            return Err(AppError::InvalidInput(
                "工作区访问权限已变化，已暂停同步，请重新登录。".into(),
            ));
        }
        if vault.details.limit != access.limit {
            if let Some(limit) = access.limit {
                for space in spaces.values() {
                    space.db.set_snapshot_limit(limit, true)?;
                }
            }
        }
        vault.details.limit = access.limit;
        for ws in &access.workspaces {
            if ws.key_mode == KeyMode::SharedMaster && !ws.is_locked && !spaces.contains_key(&ws.id)
            {
                spaces.insert(
                    ws.id.clone(),
                    Arc::new(Space::new(&vault, &ws.id, self.active.clone())?),
                );
            }
        }
        let active = vault.details.security.active_workspace_id.clone();
        vault.details.security = access.security.clone();
        vault.details.security.active_workspace_id = active;
        vault.details.workspaces = access.workspaces.clone();
        vault.details.user = access.user.clone();
        vault.save()
    }

    async fn exchange(&self, endpoint: &Endpoint, changed: &mut Vec<String>) -> Result<bool> {
        if !endpoint
            .session
            .lock()
            .as_ref()
            .is_some_and(|s| s.id == self.session)
        {
            return Err(SESSION_EXPIRED.into());
        }
        if self
            .refreshed
            .lock()
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            let manifest = access(endpoint, &self.session).await?;
            self.refresh(&manifest).map_err(readable)?;
            *self.refreshed.lock() = Some(Instant::now());
        }
        let spaces = self.spaces.read().values().cloned().collect::<Vec<_>>();
        let mut more = false;
        let mut failure = None;
        for space in spaces {
            match self.exchange_space(endpoint, &space, changed).await {
                Ok(next) => more |= next,
                Err(err) if matches!(err.as_str(), SESSION_EXPIRED | LOCKED) => return Err(err),
                Err(err) => {
                    // A rejected edit or damaged attachment in one workspace
                    // must not permanently stall the others.
                    failure.get_or_insert(err);
                }
            }
        }
        failure.map_or(Ok(more), Err)
    }

    async fn exchange_space(
        &self,
        endpoint: &Endpoint,
        space: &Space,
        changed: &mut Vec<String>,
    ) -> Result<bool> {
        self.check()?;
        let ws = space.db.workspace_id();
        let request = space.db.replica_request().map_err(readable)?;
        files::upload(endpoint, &self.session, space, &request.ops).await?;
        self.check()?;
        let body = json!({"workspaceId":ws,"request":request}).to_string();
        let reply: ReplicaReply = response(
            endpoint
                .request("rpc/offline_sync", Some(body), Some(&self.session))
                .await?,
        )?;
        let next = {
            let _guard = self.operations.read();
            self.check()?;
            let next = space
                .db
                .replica_accept(&request, &reply, &space.clock)
                .map_err(readable)?;
            let mut vault = self.vault.lock();
            let ready = vault.details.ready.iter().any(|id| id == ws);
            if !next && !ready {
                vault.details.ready.push(ws.into());
                if let Err(err) = vault.save() {
                    vault.details.ready.pop();
                    return Err(readable(err));
                }
            }
            if !reply.ops.is_empty() || reply.conflicts > 0 || (!next && !ready) {
                changed.push(ws.into());
            }
            next
        };
        let mut more = next;
        if !next {
            let history = space.db.history_request().map_err(readable)?;
            let body = json!({"workspaceId":ws,"request":history}).to_string();
            let versions: cn_storage::snapshots::offline::HistoryReply = response(
                endpoint
                    .request("rpc/offline_history", Some(body), Some(&self.session))
                    .await?,
            )?;
            {
                let _guard = self.operations.read();
                self.check()?;
                space
                    .db
                    .history_accept(&history, &versions)
                    .map_err(readable)?;
                more |= versions.more;
            }
            more |= files::sync(endpoint, &self.session, space).await?;
        }
        Ok(more)
    }
}

fn current(state: &RemoteState, id: &str) -> Result<(Arc<Endpoint>, Arc<Cache>)> {
    let endpoint = state.current()?;
    let cache = endpoint
        .cache
        .lock()
        .clone()
        .filter(|c| c.id == id)
        .ok_or(LOCKED)?;
    cache.check()?;
    Ok((endpoint, cache))
}

pub(super) fn serve_blob_cached(
    state: &RemoteState,
    req: &http::Request<Vec<u8>>,
) -> Option<http::Response<Vec<u8>>> {
    if req.method() != http::Method::GET {
        return None;
    }
    let path = req
        .uri()
        .path()
        .trim_start_matches('/')
        .split('/')
        .collect::<Vec<_>>();
    if path.len() != 3 || !path.iter().all(|s| valid_id(s)) {
        return None;
    }
    let endpoint = state.current().ok()?;
    let cache = endpoint
        .cache
        .lock()
        .clone()
        .filter(|c| c.session == path[0])?;
    let _guard = cache.operations.read();
    cache.check().ok()?;
    let space = cache.ready(path[1]).ok()?;
    let reply = files::serve(&space, path[2], req)?;
    cache.check().ok()?;
    Some(reply)
}

#[tauri::command]
pub async fn offline_open(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    address: String,
    session: String,
    pin: Option<String>,
) -> Result<Value> {
    let pin = pin.map(Zeroizing::new);
    let endpoint = state.current()?;
    if endpoint.origin != address {
        return Err(EXPIRED.into());
    }
    if !allowed(&address) {
        return Err("离线同步需要 HTTPS 或本机回环地址。".into());
    }
    let generation = endpoint.generation.load(Ordering::Acquire);
    let manifest = access(&endpoint, &session).await?;
    state.unchanged(&endpoint)?;
    let _profiles = PROFILES.lock();
    let mut slot = endpoint.cache.lock();
    if endpoint.generation.load(Ordering::Acquire) != generation {
        return Err(LOCKED.into());
    }
    let login = endpoint
        .session
        .lock()
        .clone()
        .filter(|login| login.id == session)
        .ok_or(EXPIRED)?;
    if let Some(current) = slot.as_ref().filter(|cache| {
        cache.session == session
            && cache.id == vault::cache_id(&manifest.factor, &address)
            && cache.active.load(Ordering::Acquire)
    }) {
        current.refresh(&manifest).map_err(readable)?;
        if let Some(pin) = pin.as_ref() {
            current.vault.lock().configure_pin(pin).map_err(readable)?;
        }
        return current.status(&[], true, None);
    }
    if let Some(old) = slot.take() {
        old.close();
    }
    let (dir, store) = base(&core);
    let vault = Vault::online(
        &dir,
        &store,
        &address,
        &login,
        &manifest,
        pin.as_ref().map(|s| s.as_str()),
    )
    .map_err(readable)?;
    let cache = Cache::new(vault, true).map_err(readable)?;
    let status = cache.status(&[], true, None)?;
    *slot = Some(cache);
    Ok(status)
}

#[tauri::command]
pub async fn offline_sync(state: State<'_, RemoteState>, id: String) -> Result<Value> {
    let (endpoint, cache) = current(&state, &id)?;
    let _sync = cache.syncing.lock().await;
    cache.check()?;
    let mut changed = vec![];
    let result = tokio::select! {
        biased;
        _ = cache.cancelled.notified() => return Err(LOCKED.into()),
        result = cache.exchange(&endpoint,&mut changed) => result,
    };
    state.unchanged(&endpoint)?;
    cache.online.store(result.is_ok(), Ordering::Release);
    match result {
        Ok(more) => cache.status(&changed, more, None),
        Err(err) => cache.status(&changed, false, Some(err)),
    }
}

#[tauri::command]
pub async fn offline_status(state: State<'_, RemoteState>, id: String) -> Result<Value> {
    current(&state, &id)?.1.status(&[], false, None)
}

#[tauri::command]
pub async fn offline_rpc(
    state: State<'_, RemoteState>,
    id: String,
    cmd: String,
    args: Value,
) -> Result<Value> {
    let (endpoint, cache) = current(&state, &id)?;
    if cmd == "switch_workspace"
        && cache
            .vault
            .lock()
            .details
            .workspaces
            .iter()
            .any(|w| w.key_mode == KeyMode::IndependentPassword && !w.is_locked)
    {
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            endpoint.request(
                "rpc/switch_workspace",
                Some(args.to_string()),
                Some(&cache.session),
            ),
        )
        .await;
        cache.invalidate_manifest();
    }
    let _guard = cache.operations.read();
    cache.check()?;
    let reply = rpc::dispatch(&cache, &cmd, args)
        .map_err(|e| serde_json::to_string(&e).unwrap_or_else(|_| readable(e)))?;
    cache.check()?;
    Ok(reply)
}

#[tauri::command]
pub async fn offline_set_pin(
    state: State<'_, RemoteState>,
    id: String,
    pin: String,
) -> Result<Value> {
    let pin = Zeroizing::new(pin);
    let (endpoint, cache) = current(&state, &id)?;
    let manifest = access(&endpoint, &cache.session).await?;
    if vault::cache_id(&manifest.factor, &endpoint.origin) != cache.id {
        return Err(EXPIRED.into());
    }
    let _guard = cache.operations.read();
    cache.check()?;
    cache.vault.lock().configure_pin(&pin).map_err(readable)?;
    cache.status(&[], false, None)
}

#[tauri::command]
pub async fn offline_list(core: State<'_, Arc<AppCoreService>>) -> Result<Value> {
    let _profiles = PROFILES.lock();
    let (dir, store) = base(&core);
    vault::list(&dir, &store).map_err(readable)
}

/// 在当前已打开的离线加密缓存上同步开启或关闭生物认证解封。
pub(super) fn sync_offline_biometric_for_current(
    endpoint: &Endpoint,
    core: &AppCoreService,
    enabled: bool,
    domain_state: Option<&str>,
) -> Result<()> {
    let cache = endpoint.cache.lock().clone();
    let Some(cache) = cache else {
        return Ok(());
    };
    let _guard = cache.operations.read();
    cache.check()?;
    let (_, store) = base(core);
    let result = cache
        .vault
        .lock()
        .configure_biometric(&store, enabled, domain_state)
        .map_err(readable);
    result
}

#[tauri::command]
pub async fn offline_set_biometric(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    id: String,
    enabled: bool,
) -> Result<Value> {
    let (_, cache) = current(&state, &id)?;
    let domain_state = if enabled {
        let cap = crate::biometric::capability();
        if !cap.available {
            return Err("当前设备不支持或未开启生物认证。".into());
        }
        let reason = format!("验证{}以为离线缓存开启生物认证解锁", cap.label);
        match tauri::async_runtime::spawn_blocking(move || crate::biometric::authenticate(&reason))
            .await
            .map_err(|_| "生物认证线程异常中断。".to_string())?
        {
            crate::biometric::BiometricOutcome::Verified { domain_state } => domain_state,
            crate::biometric::BiometricOutcome::Canceled => return Err("BIOMETRIC_CANCELED".into()),
            crate::biometric::BiometricOutcome::Invalidated => {
                return Err("系统生物特征记录已变更，请重试。".into())
            }
            crate::biometric::BiometricOutcome::Unavailable(msg)
            | crate::biometric::BiometricOutcome::Failed(msg) => return Err(msg),
        }
    } else {
        None
    };
    let _guard = cache.operations.read();
    cache.check()?;
    let (_, store) = base(&core);
    cache
        .vault
        .lock()
        .configure_biometric(&store, enabled, domain_state.as_deref())
        .map_err(readable)?;
    cache.status(&[], false, None)
}

#[tauri::command]
pub async fn offline_unlock_biometric(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    id: String,
) -> Result<Value> {
    let cap = crate::biometric::capability();
    if !cap.available {
        return Err("当前设备不支持或未开启生物认证。".into());
    }
    let reason = format!("使用{}解锁本地离线加密缓存", cap.label);
    let domain_state = match tauri::async_runtime::spawn_blocking(move || {
        crate::biometric::authenticate(&reason)
    })
    .await
    .map_err(|_| "生物认证线程异常中断。".to_string())?
    {
        crate::biometric::BiometricOutcome::Verified { domain_state } => domain_state,
        crate::biometric::BiometricOutcome::Canceled => return Err("BIOMETRIC_CANCELED".into()),
        crate::biometric::BiometricOutcome::Invalidated => {
            return Err("检测到系统指纹或面容记录已变更，请改用离线 PIN 解锁。".into())
        }
        crate::biometric::BiometricOutcome::Unavailable(msg)
        | crate::biometric::BiometricOutcome::Failed(msg) => return Err(msg),
    };
    let _profiles = PROFILES.lock();
    let (dir, store) = base(&core);
    let vault =
        Vault::unlock_biometric(&dir, &store, id, domain_state.as_deref()).map_err(readable)?;
    let (address, private) = origin(vault.address())?;
    if !allowed(&address) {
        return Err(MISMATCH.into());
    }
    let login = vault.login().map_err(readable)?;
    let mut result = json!({"user":vault.details.user,"security":vault.details.security});
    let cache = Cache::new(vault, false).map_err(readable)?;
    result["status"] = cache.status(&[], false, None)?;
    let device_id = super::persistent_device_id(core.data_dir());
    let endpoint = Endpoint {
        origin: address,
        client: Endpoint::client(private, reqwest::Client::builder(), device_id.as_deref())?,
        session: Mutex::new(Some(login)),
        cache: Mutex::new(Some(cache)),
        generation: Default::default(),
        sealed: Default::default(),
    };
    state.replace(Some(Arc::new(endpoint)));
    Ok(result)
}

#[tauri::command]
pub async fn offline_unlock(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    id: String,
    pin: String,
) -> Result<Value> {
    let pin = Zeroizing::new(pin);
    let _profiles = PROFILES.lock();
    let (dir, store) = base(&core);
    let vault = Vault::unlock(&dir, &store, id, &pin).map_err(readable)?;
    let (address, private) = origin(vault.address())?;
    if !allowed(&address) {
        return Err(MISMATCH.into());
    }
    let login = vault.login().map_err(readable)?;
    let mut result = json!({"user":vault.details.user,"security":vault.details.security});
    let cache = Cache::new(vault, false).map_err(readable)?;
    result["status"] = cache.status(&[], false, None)?;
    let device_id = super::persistent_device_id(core.data_dir());
    let endpoint = Endpoint {
        origin: address,
        client: Endpoint::client(private, reqwest::Client::builder(), device_id.as_deref())?,
        session: Mutex::new(Some(login)),
        cache: Mutex::new(Some(cache)),
        generation: Default::default(),
        sealed: Default::default(),
    };
    state.replace(Some(Arc::new(endpoint)));
    Ok(result)
}

#[tauri::command]
pub async fn offline_lock(state: State<'_, RemoteState>, id: String) -> Result<()> {
    let endpoint = state.current()?;
    let mut slot = endpoint.cache.lock();
    if slot.as_ref().is_some_and(|c| c.id == id) {
        endpoint.sealed.store(true, Ordering::Release);
        endpoint.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(cache) = slot.take() {
            cache.close();
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn offline_forget(
    state: State<'_, RemoteState>,
    core: State<'_, Arc<AppCoreService>>,
    id: String,
) -> Result<()> {
    let _profiles = PROFILES.lock();
    let (endpoint, cache) = current(&state, &id)?;
    let (_, store) = base(&core);
    forget(&endpoint, &cache, &store)
}

fn forget(
    endpoint: &Endpoint,
    cache: &Arc<Cache>,
    store: &dyn cn_security::CredentialStore,
) -> Result<()> {
    let mut slot = endpoint.cache.lock();
    if !slot.as_ref().is_some_and(|c| Arc::ptr_eq(c, cache)) {
        return Err(LOCKED.into());
    }
    let _guard = cache.operations.write();
    if cache.pending().map_err(readable)? > 0 {
        return Err("仍有未同步的修改，请联网同步后再退出登录。".into());
    }
    endpoint.sealed.store(true, Ordering::Release);
    endpoint.generation.fetch_add(1, Ordering::AcqRel);
    cache.active.store(false, Ordering::Release);
    cache.cancelled.notify_one();
    slot.take();
    cache.spaces.write().clear();
    cache.vault.lock().erase(store).map_err(readable)
}
