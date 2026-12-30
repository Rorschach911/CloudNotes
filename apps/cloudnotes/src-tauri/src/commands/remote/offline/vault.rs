//! The OS credential alone reveals the server address, never the vault key.
//! Each random device root has an online envelope and an optional local PIN
//! envelope. Neither the server factor nor a PIN verifier is written to disk.
use super::super::{valid_id, Login};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use cn_core::{now_ms, AppError, AppResult, KeyMode, PinFormat, SecurityStatus, WorkspaceSummary};
use cn_crypto::{
    decrypt_aead_packed, derive_kek_password, encrypt_aead_packed, generate_random_key_32,
    hkdf_sha256_32, hmac_sha256, unwrap_key_32, wrap_key_32, write_bytes_atomic, KdfParams,
    WrappedKey,
};
use cn_security::{evaluate_pin_failure, validate_pin_format, CredentialStore, PinFailureAction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};
use zeroize::{Zeroize, Zeroizing};

const HEADER: &str = "profile.enc";
type Key = Zeroizing<[u8; 32]>;

#[derive(Deserialize)]
pub(super) struct Access {
    pub factor: [u8; 32],
    pub user: Value,
    pub security: SecurityStatus,
    pub workspaces: Vec<WorkspaceSummary>,
    pub limit: Option<u16>,
}

impl Drop for Access {
    fn drop(&mut self) {
        self.factor.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
struct Pin {
    kdf: KdfParams,
    envelope: WrappedKey,
    attempts: u8,
    until: i64,
}

#[derive(Serialize, Deserialize)]
struct Header {
    address: String,
    online: WrappedKey,
    pin: Option<Pin>,
    #[serde(default)]
    biometric: Option<WrappedKey>,
    #[serde(default)]
    bio_domain: Option<String>,
    sealed: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Details {
    pub user: Value,
    pub security: SecurityStatus,
    #[serde(serialize_with = "public_workspaces")]
    pub workspaces: Vec<WorkspaceSummary>,
    pub limit: Option<u16>,
    pub ready: Vec<String>,
    token: String,
}

pub(super) fn mask_private(workspaces: &mut [WorkspaceSummary]) {
    for ws in workspaces {
        if ws.key_mode != KeyMode::SharedMaster {
            ws.is_locked = true;
            ws.name = format!("高密空间 ({})", ws.id.chars().take(6).collect::<String>());
            ws.icon = "🔒".into();
            ws.accent_color = "#64748b".into();
        }
    }
}

// A private workspace can be unlocked on the server while a periodic
// manifest refresh runs. Never persist its title under the ordinary PIN.
fn public_workspaces<S: serde::Serializer>(
    items: &[WorkspaceSummary],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut items = items.to_vec();
    mask_private(&mut items);
    items.serialize(serializer)
}

impl Drop for Details {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

pub(super) struct Vault {
    pub id: String,
    pub dir: PathBuf,
    pub root: Key,
    pub details: Details,
    device: Key,
    header: Header,
}

fn invalid() -> AppError {
    AppError::CryptoIntegrityFailed("本机离线凭据缺失或已损坏，已保留原有数据。".into())
}

pub(super) fn check_path(path: &Path) -> AppResult<()> {
    match path.symlink_metadata() {
        Ok(info) if info.is_symlink() => Err(invalid()),
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}

fn directory(base: &Path, id: &str) -> AppResult<PathBuf> {
    if !valid_id(id) || id.len() != 43 {
        return Err(invalid());
    }
    let dir = base.join(id);
    check_path(base)?;
    check_path(&dir)?;
    check_path(&dir.join(HEADER))?;
    check_path(&dir.join("profile.enc.tmp"))?;
    Ok(dir)
}

pub(super) fn cache_id(factor: &[u8; 32], address: &str) -> String {
    URL_SAFE_NO_PAD.encode(hmac_sha256(factor, address.as_bytes()))
}

fn slot(id: &str) -> String {
    format!("offline-{id}")
}

fn bio_slot(id: &str) -> String {
    format!("offline-bio-{id}")
}

fn read_header(store: &dyn CredentialStore, dir: &Path, id: &str) -> AppResult<(Key, Header)> {
    let secret = store.get_secret(&slot(id))?.ok_or_else(invalid)?;
    let device = Zeroizing::new(secret.as_slice().try_into().map_err(|_| invalid())?);
    let bytes = fs::read(dir.join(HEADER))?;
    let plain = decrypt_aead_packed(&device, &bytes, id.as_bytes()).map_err(|_| invalid())?;
    Ok((
        device,
        serde_json::from_slice(&plain).map_err(|_| invalid())?,
    ))
}

fn write_header(dir: &Path, id: &str, device: &Key, header: &Header) -> AppResult<()> {
    check_path(dir)?;
    check_path(&dir.join(HEADER))?;
    check_path(&dir.join("profile.enc.tmp"))?;
    let packed = encrypt_aead_packed(device, &serde_json::to_vec(header)?, id.as_bytes())?;
    write_bytes_atomic(&dir.join(HEADER), &packed)
}

fn pin_key(device: &Key, pin: &str, kdf: &KdfParams) -> AppResult<Key> {
    validate_pin_format(pin, PinFormat::Digits6)?;
    let digest = derive_kek_password(pin.as_bytes(), kdf)?;
    hkdf_sha256_32(&**device, Some(&*digest), b"cn-offline-pin-v1")
}

fn details(root: &Key, header: &Header, id: &str) -> AppResult<Details> {
    let bytes = decrypt_aead_packed(root, &header.sealed, id.as_bytes()).map_err(|_| invalid())?;
    serde_json::from_slice(&bytes).map_err(|_| invalid())
}

pub(super) fn list(base: &Path, store: &dyn CredentialStore) -> AppResult<Value> {
    check_path(base)?;
    if !base.try_exists()? {
        return Ok(json!([]));
    }
    let mut result = vec![];
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        let Ok(dir) = directory(base, &id) else {
            continue;
        };
        if !dir.join(HEADER).try_exists()? {
            continue;
        }
        // An unavailable OS credential for one account must not block others.
        if let Ok((_, header)) = read_header(store, &dir, &id) {
            result.push(json!({
                "id": id,
                "address": header.address,
                "pin": header.pin.is_some(),
                "biometric": header.biometric.is_some(),
            }));
        }
    }
    Ok(Value::Array(result))
}

impl Vault {
    pub fn online(
        base: &Path,
        store: &dyn CredentialStore,
        address: &str,
        login: &Login,
        access: &Access,
        pin: Option<&str>,
    ) -> AppResult<Self> {
        if access.user["session_id"].as_str() != Some(&login.id)
            || access.security.lock_state != cn_core::LockState::Unlocked
            || !access.security.pin_only
        {
            return Err(invalid());
        }
        let id = cache_id(&access.factor, address);
        let dir = directory(base, &id)?;
        let existing = dir.join(HEADER).try_exists()?;
        let (device, mut header, root, ready) = if existing {
            let (device, header) = read_header(store, &dir, &id)?;
            if header.address != address {
                return Err(invalid());
            }
            let key = hkdf_sha256_32(&*device, Some(&access.factor), b"cn-offline-login-v1")?;
            let root = unwrap_key_32(&key, &header.online, id.as_bytes()).map_err(|_| invalid())?;
            let old = details(&root, &header, &id)?;
            // Do not silently discard unacknowledged edits after a server restore.
            if old.workspaces.iter().any(|ws| {
                ws.key_mode == KeyMode::SharedMaster
                    && !access
                        .workspaces
                        .iter()
                        .any(|new| new.id == ws.id && new.key_mode == ws.key_mode)
            }) {
                return Err(AppError::InvalidInput(
                    "服务器工作区已变化，原离线数据已保留，请检查服务器备份。".into(),
                ));
            }
            (device, header, root, old.ready.clone())
        } else {
            fs::create_dir_all(&dir)?;
            if fs::read_dir(&dir)?.next().is_some() {
                return Err(invalid());
            }
            let device = generate_random_key_32();
            let key = hkdf_sha256_32(&*device, Some(&access.factor), b"cn-offline-login-v1")?;
            let root = generate_random_key_32();
            let online = wrap_key_32(&key, &root, id.as_bytes())?;
            store.set_secret(&slot(&id), &*device)?;
            (
                device,
                Header {
                    address: address.into(),
                    online,
                    pin: None,
                    biometric: None,
                    bio_domain: None,
                    sealed: vec![],
                },
                root,
                vec![],
            )
        };
        if let Some(p) = header.pin.as_mut() {
            p.until = 0;
            p.attempts = 0;
        }
        let details = Details {
            user: access.user.clone(),
            security: access.security.clone(),
            workspaces: access.workspaces.clone(),
            limit: access.limit,
            ready,
            token: login.token.to_string(),
        };
        let mut vault = Self {
            id,
            dir,
            device,
            header,
            root,
            details,
        };
        if let Some(pin) = pin {
            vault.configure_pin(pin)?;
        } else {
            vault.save()?;
        }
        Ok(vault)
    }

    pub fn unlock(
        base: &Path,
        store: &dyn CredentialStore,
        id: String,
        pin: &str,
    ) -> AppResult<Self> {
        let dir = directory(base, &id)?;
        let (device, mut header) = read_header(store, &dir, &id)?;
        let guard = header
            .pin
            .as_mut()
            .ok_or(AppError::PinDisabledRequireMaster)?;
        let now = now_ms();
        if guard.until > now {
            return Err(AppError::LockoutCooldown {
                retry_after_sec: ((guard.until - now) as u64).div_ceil(1000),
            });
        }
        let key = pin_key(&device, pin, &guard.kdf)?;
        let Ok(root) = unwrap_key_32(&key, &guard.envelope, id.as_bytes()) else {
            guard.attempts = guard.attempts.saturating_add(1);
            let error = match evaluate_pin_failure(guard.attempts, now) {
                PinFailureAction::AllowRetry { remaining_attempts } => {
                    AppError::InvalidCredentials { remaining_attempts }
                }
                PinFailureAction::Cooldown {
                    retry_after_sec,
                    lockout_until_ms,
                } => {
                    guard.until = lockout_until_ms;
                    AppError::LockoutCooldown { retry_after_sec }
                }
                PinFailureAction::RevokePinAndPurgeKeyring => {
                    // Preserve the online envelope and pending outbox for account recovery.
                    header.pin = None;
                    AppError::PinDisabledRequireMaster
                }
            };
            write_header(&dir, &id, &device, &header)?;
            return Err(error);
        };
        guard.attempts = 0;
        guard.until = 0;
        let details = details(&root, &header, &id)?;
        write_header(&dir, &id, &device, &header)?;
        Ok(Self {
            id,
            dir,
            root,
            details,
            device,
            header,
        })
    }

    pub fn login(&self) -> AppResult<Login> {
        let id = self.details.user["session_id"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or_else(invalid)?;
        Ok(Login {
            id: id.to_owned(),
            token: Zeroizing::new(self.details.token.clone()),
        })
    }

    pub fn address(&self) -> &str {
        &self.header.address
    }
    pub fn has_pin(&self) -> bool {
        self.header.pin.is_some()
    }
    pub fn has_biometric(&self) -> bool {
        self.header.biometric.is_some()
    }

    /// 配置或关闭本机离线加密缓存的生物认证解封信封。
    pub fn configure_biometric(
        &mut self,
        store: &dyn CredentialStore,
        enabled: bool,
        domain_state: Option<&str>,
    ) -> AppResult<()> {
        if enabled {
            let bio_secret = generate_random_key_32();
            let wrap_key =
                hkdf_sha256_32(&*self.device, Some(&*bio_secret), b"cn-offline-bio-v1")?;
            let envelope = wrap_key_32(&wrap_key, &self.root, self.id.as_bytes())?;
            store.set_secret(&bio_slot(&self.id), &*bio_secret)?;
            let prev_bio = self.header.biometric.replace(envelope);
            let prev_domain = self
                .header
                .bio_domain
                .replace(domain_state.map(str::to_owned).unwrap_or_default())
                .filter(|s| !s.is_empty());
            if domain_state.is_none() {
                self.header.bio_domain = None;
            }
            if let Err(err) = self.save() {
                self.header.biometric = prev_bio;
                self.header.bio_domain = prev_domain;
                let _ = store.delete_secret(&bio_slot(&self.id));
                return Err(err);
            }
        } else {
            let _ = store.delete_secret(&bio_slot(&self.id));
            self.header.biometric = None;
            self.header.bio_domain = None;
            self.save()?;
        }
        Ok(())
    }

    /// 使用本机生物认证验证后的域状态解封离线加密缓存（替代离线 PIN）。
    pub fn unlock_biometric(
        base: &Path,
        store: &dyn CredentialStore,
        id: String,
        current_domain_state: Option<&str>,
    ) -> AppResult<Self> {
        let dir = directory(base, &id)?;
        let (device, mut header) = read_header(store, &dir, &id)?;
        let envelope = header
            .biometric
            .clone()
            .ok_or_else(|| AppError::InvalidInput("此离线缓存尚未开启生物认证解锁。".into()))?;
        if !crate::biometric::domain_state_matches(
            header.bio_domain.as_deref(),
            current_domain_state,
        ) {
            let _ = store.delete_secret(&bio_slot(&id));
            header.biometric = None;
            header.bio_domain = None;
            let _ = write_header(&dir, &id, &device, &header);
            return Err(AppError::InvalidInput(
                "检测到系统指纹或面容记录已变更，请先使用离线 PIN 解锁并重新开启生物认证。"
                    .into(),
            ));
        }
        let bio_bytes = store
            .get_secret(&bio_slot(&id))?
            .ok_or_else(|| AppError::InvalidInput("离线生物认证凭据缺失，请改用离线 PIN。".into()))?;
        let bio_secret: [u8; 32] = bio_bytes
            .as_slice()
            .try_into()
            .map_err(|_| invalid())?;
        let wrap_key = hkdf_sha256_32(&*device, Some(&bio_secret), b"cn-offline-bio-v1")?;
        let root = unwrap_key_32(&wrap_key, &envelope, id.as_bytes()).map_err(|_| invalid())?;
        if let Some(guard) = header.pin.as_mut() {
            guard.attempts = 0;
            guard.until = 0;
        }
        let details = details(&root, &header, &id)?;
        write_header(&dir, &id, &device, &header)?;
        Ok(Self {
            id,
            dir,
            root,
            details,
            device,
            header,
        })
    }

    pub fn configure_pin(&mut self, pin: &str) -> AppResult<()> {
        let kdf = if cfg!(test) {
            KdfParams::fast_for_tests()
        } else {
            KdfParams::default_with_random_salt()
        };
        let key = pin_key(&self.device, pin, &kdf)?;
        let envelope = wrap_key_32(&key, &self.root, self.id.as_bytes())?;
        let previous = self.header.pin.replace(Pin {
            kdf,
            envelope,
            attempts: 0,
            until: 0,
        });
        if let Err(err) = self.save() {
            self.header.pin = previous;
            return Err(err);
        }
        Ok(())
    }

    pub fn save(&mut self) -> AppResult<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(&self.details)?);
        self.header.sealed = encrypt_aead_packed(&self.root, &bytes, self.id.as_bytes())?;
        write_header(&self.dir, &self.id, &self.device, &self.header)
    }

    pub fn erase(&self, store: &dyn CredentialStore) -> AppResult<()> {
        check_path(&self.dir)?;
        store.delete_secret(&slot(&self.id))?;
        let _ = store.delete_secret(&bio_slot(&self.id));
        fs::remove_dir_all(&self.dir)?;
        Ok(())
    }
}
