//! The immutable account ID, never its editable login name, selects a vault.
//! The original installation remains in place as the owner's vault.
use cn_core::{validate_password, AppError, AppResult};
use cn_crypto::{decrypt_aead_packed, encrypt_aead_packed, hkdf_sha256_32, write_bytes_atomic};
use cn_security::{
    pin::{hash_secret_argon2, verify_secret_argon2},
    Argon2HashRecord,
};
use cn_service::AppCoreService;
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const AAD: &[u8] = b"cloudnotes-web-accounts-v1";
pub const OWNER: &str = "owner";
pub const FILE: &str = "accounts.enc";
pub const MIB: u64 = 1024 * 1024;

pub fn invalid(message: &str) -> AppError {
    AppError::InvalidInput(message.into())
}

pub fn random_token<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Factor {
    secret: String,
    last: u64,
    recovery: Vec<[u8; 32]>,
}
impl Factor {
    pub fn bind(secret: String, code: &str) -> AppResult<(Self, Vec<String>)> {
        let last = cn_core::verify_totp(&secret, code, None)?;
        let codes: Vec<_> = (0..8).map(|_| random_token::<10>()).collect();
        let recovery = codes.iter().map(|v| Sha256::digest(v).into()).collect();
        Ok((
            Self {
                secret,
                last,
                recovery,
            },
            codes,
        ))
    }
    pub fn consume_totp(&mut self, code: &str) -> AppResult<()> {
        self.last = cn_core::verify_totp(&self.secret, code.trim(), Some(self.last))?;
        Ok(())
    }
    pub fn consume(&mut self, code: &str) -> AppResult<()> {
        let code = code.trim();
        if code.len() == 20 {
            let hash: [u8; 32] = Sha256::digest(code.to_ascii_lowercase()).into();
            if let Some(i) = self.recovery.iter().position(|x| x == &hash) {
                self.recovery.swap_remove(i);
                return Ok(());
            }
        }
        self.last = cn_core::verify_totp(&self.secret, code, Some(self.last))?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    Read,
    Write,
    Export,
}

/// 绑定到账号的单台设备生物认证凭据（仅保存在加密的 accounts.enc 中）。
#[derive(Clone, Serialize, Deserialize)]
pub struct BiometricDevice {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub secret: [u8; 32],
    pub created_at: i64,
    #[serde(default)]
    pub last_used_at: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub username: String,
    password: Argon2HashRecord,
    pub factor: Option<Factor>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub password_expires_at: Option<i64>,
    #[serde(default)]
    pub login_methods: Vec<String>,
    #[serde(default)]
    pub key_hash: Option<[u8; 32]>,
    #[serde(default)]
    pub key_expires_at: Option<i64>,
    #[serde(default)]
    pub recovery_proofs: Vec<[u8; 32]>,
    #[serde(default)]
    pub biometric_devices: Vec<BiometricDevice>,
    /// Stored only in accounts.enc, bound to this account and PIN generation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_envelope: Option<cn_crypto::WrappedKey>,
    pub disabled: bool,
    pub must_change: bool,
    pub quota_mb: u64,
}
impl User {
    pub fn admin(&self) -> bool {
        self.id == OWNER
    }
    pub fn key_active(&self) -> bool {
        self.key_hash.is_some()
            && self
                .key_expires_at
                .is_none_or(|until| until > cn_core::now_ms())
    }

    pub fn methods(&self) -> Vec<String> {
        if !self.login_methods.is_empty() {
            return self.login_methods.clone();
        }
        let mut methods = vec!["password".into()];
        if self.factor.is_some() {
            methods.push("totp".into());
        }
        methods
    }

    pub fn check(&self, password: &str) -> AppResult<()> {
        if password.len() > 256
            || verify_secret_argon2(password, &self.password.kdf, &self.password.hash_b64)?
                .is_none()
            || self.disabled
            || self
                .password_expires_at
                .is_some_and(|t| t <= cn_core::now_ms())
        {
            return Err(invalid("账号或密码不正确，或账号已停用。"));
        }
        Ok(())
    }
    pub fn change_password(&mut self, new: &str, temporary: bool) -> AppResult<()> {
        validate_password(new)?;
        if new.len() > 256 {
            return Err(invalid("密码不能超过 256 字节。"));
        }
        if self.must_change && !temporary && self.check(new).is_ok() {
            return Err(invalid("新密码不能与临时密码相同。"));
        }
        self.password = hash_secret_argon2(new, None)?.0;
        self.must_change = temporary;
        if temporary {
            self.login_envelope = None;
        }
        // 修改或重置登录密码后自动吊销所有已绑定的生物认证设备
        self.biometric_devices.clear();
        self.password_expires_at = None;
        Ok(())
    }
    pub fn set_quota(&mut self, mb: u64) -> AppResult<()> {
        if mb > 1048576 {
            return Err(invalid("配额需在 0 到 1048576 MiB 之间。"));
        }
        self.quota_mb = mb;
        Ok(())
    }
}

pub struct Accounts {
    root: PathBuf,
    key: Zeroizing<[u8; 32]>,
    registry_key: Zeroizing<[u8; 32]>,
    recovery_key: Zeroizing<[u8; 32]>,
    pub users: Vec<User>,
}
impl Accounts {
    /// Device caches never receive a vault key. A new server installation or
    /// a newly created account with the same name cannot reopen an old cache.
    pub fn offline_factor(&self, user_id: &str) -> AppResult<Zeroizing<[u8; 32]>> {
        hkdf_sha256_32(&*self.key, Some(user_id.as_bytes()), b"cloudnotes-offline-access-v1")
    }

    pub fn open(root: &Path, key: [u8; 32], bootstrap: Option<&str>) -> AppResult<Self> {
        let mut accounts = Self {
            root: root.into(),
            key: Zeroizing::new(key),
            registry_key: hkdf_sha256_32(&key, None, AAD)?,
            recovery_key: hkdf_sha256_32(&key, None, b"cloudnotes-recovery-login-v1")?,
            users: vec![],
        };
        let path = root.join(FILE);
        if path.try_exists()? {
            let plain = decrypt_aead_packed(&accounts.registry_key, &fs::read(path)?, AAD)?;
            accounts.users = serde_json::from_slice(&plain)?;
            accounts.by_id(OWNER)?;
            accounts.core(OWNER)?;
        } else {
            if root.join("users").try_exists()? {
                return Err(AppError::StorageError(
                    "accounts.enc 缺失，请从备份恢复。".into(),
                ));
            }
            let password =
                bootstrap.ok_or_else(|| invalid("首次启动请设置 CLOUDNOTES_PASSWORD。"))?;
            let weak = validate_password(password).is_err();
            // Previous releases generated a 40-digit hex bootstrap secret.
            if password.len() > 256
                || (weak
                    && !(password.len() == 40 && password.bytes().all(|b| b.is_ascii_hexdigit())
                        || root.join("security.meta").try_exists()?
                            && password.trim().chars().count() >= 16))
            {
                return Err(invalid("CLOUDNOTES_PASSWORD 必须为 12 字符以上、最多 256 字节，包含大小写字母、数字、标点中的至少三类。"));
            }
            accounts.core(OWNER)?;
            accounts.save(User {
                id: OWNER.into(),
                username: "admin".into(),
                password: hash_secret_argon2(password, None)?.0,
                factor: None,
                email: None,
                password_expires_at: None,
                login_methods: vec![],
                key_hash: None,
                key_expires_at: None,
                recovery_proofs: vec![],
                biometric_devices: vec![],
                login_envelope: None,
                disabled: false,
                must_change: weak,
                quota_mb: 0,
            })?;
        }
        fs::create_dir_all(root.join("users"))?;
        Ok(accounts)
    }
    pub fn word_proof(&self, id: &str, position: usize, word: &str) -> [u8; 32] {
        let input = Zeroizing::new(format!(
            "cloudnotes-login-word-v1:{id}:{position}:{}",
            word.trim().to_ascii_lowercase()
        ));
        cn_crypto::hmac_sha256(&*self.recovery_key, input.as_bytes())
    }
    pub fn by_id(&self, id: &str) -> AppResult<&User> {
        self.users
            .iter()
            .find(|u| u.id == id)
            .ok_or_else(|| invalid("账号不存在。"))
    }
    pub fn by_name(&self, name: &str) -> Option<&User> {
        let name = name.trim().to_lowercase();
        self.users
            .iter()
            .find(|u| u.username.to_lowercase() == name)
    }
    pub fn save(&mut self, user: User) -> AppResult<()> {
        let name = &user.username;
        if !(2..=40).contains(&name.chars().count())
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || "._-".contains(c))
        {
            return Err(invalid(
                "用户名需为 2 到 40 个字母、数字、点、下划线或短横线。",
            ));
        }
        if self.by_name(name).is_some_and(|u| u.id != user.id)
            || (!user.admin() && name.eq_ignore_ascii_case("admin"))
        {
            return Err(invalid("用户名已被占用。"));
        }
        if let Some(email) = &user.email {
            if self.users.iter().any(|u| {
                u.id != user.id
                    && u.email
                        .as_ref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(email))
            }) {
                return Err(invalid("邮箱已绑定其他账号。"));
            }
        }
        let mut users = self.users.clone();
        if let Some(old) = users.iter_mut().find(|u| u.id == user.id) {
            *old = user;
        } else {
            users.push(user)
        }
        self.persist(users)
    }
    fn persist(&mut self, users: Vec<User>) -> AppResult<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(&users)?);
        let packed = encrypt_aead_packed(&self.registry_key, &bytes, AAD)?;
        write_bytes_atomic(&self.root.join(FILE), &packed)?;
        self.users = users;
        Ok(())
    }
    pub fn delete(&mut self, id: &str) -> AppResult<()> {
        if self.by_id(id)?.admin()
            || id.len() != 26
            || !id.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(invalid("不能删除管理员或无效账号。"));
        }
        let path = self.dir(id);
        let mut users = self.users.clone();
        users.retain(|u| u.id != id);
        if !path.try_exists()? {
            return self.persist(users);
        }
        if path.canonicalize()? != self.root.canonicalize()?.join("users").join(id) {
            return Err(invalid("账号数据目录无效。"));
        }
        // A failed registry update must not orphan a live user's vault.
        let staged = self.root.join(format!(".deleted-{}", random_token::<16>()));
        fs::rename(&path, &staged)?;
        if let Err(err) = self.persist(users) {
            fs::rename(staged, path)?;
            return Err(err);
        }
        fs::remove_dir_all(staged)?;
        Ok(())
    }
    pub fn create(&mut self, name: &str, password: &str, quota: u64) -> AppResult<()> {
        validate_password(password)?;
        if password.len() > 256 {
            return Err(invalid("密码不能超过 256 字节。"));
        }
        let mut user = User {
            id: cn_core::new_id(),
            username: name.trim().into(),
            factor: None,
            email: None,
            password_expires_at: None,
            login_methods: vec![],
            key_hash: None,
            key_expires_at: None,
            recovery_proofs: vec![],
            biometric_devices: vec![],
            login_envelope: None,
            disabled: false,
            password: hash_secret_argon2(password, None)?.0,
            must_change: true,
            quota_mb: 0,
        };
        user.set_quota(quota)?;
        self.save(user)
    }
    fn dir(&self, id: &str) -> PathBuf {
        if id == OWNER {
            self.root.clone()
        } else {
            self.root.join("users").join(id)
        }
    }
    // Resolve from the authenticated account ID and registered workspace only.
    // Ignore absolute paths stored by another installation during a restore.
    pub(super) fn mcp_database(&self, id: &str, workspace: &str) -> AppResult<PathBuf> {
        self.by_id(id)?;
        let denied = || invalid("授权工作区不可用。");
        if workspace.len() != 26 || !workspace.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(denied());
        }
        let root = self.dir(id);
        let canonical = self.root.canonicalize()?;
        let expected = if id == OWNER {
            canonical
        } else {
            canonical.join("users").join(id)
        };
        if root.canonicalize()? != expected {
            return Err(denied());
        }
        let registry = cn_storage::WorkspaceRegistry::load(&root)?;
        registry.get(workspace).ok_or_else(denied)?;
        let db = registry.default_workspace_dir(workspace).join("vault.db");
        let canonical_db = db.canonicalize()?;
        if canonical_db != expected.join("workspaces").join(workspace).join("vault.db")
            || !db.symlink_metadata()?.is_file()
        {
            return Err(denied());
        }
        Ok(canonical_db)
    }
    pub fn core(&self, id: &str) -> AppResult<AppCoreService> {
        let key = if id == OWNER {
            self.key.clone()
        } else {
            self.by_id(id)?;
            hkdf_sha256_32(&*self.key, Some(b"cloudnotes-web-user-v1"), id.as_bytes())?
        };
        let dir = self.dir(id);
        let core = AppCoreService::open_web(dir.clone(), *key)?;
        // Absolute paths in a restored registry might still point to another
        // live server. Web workspaces always belong to this installation.
        let mut registry = core.registry().write();
        for mut entry in registry.list().to_vec() {
            if entry.workspace_id.len() != 26
                || !entry
                    .workspace_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric())
            {
                return Err(AppError::StorageError("工作区标识无效。".into()));
            }
            let local = registry.default_workspace_dir(&entry.workspace_id);
            if !local.canonicalize()?.starts_with(dir.canonicalize()?)
                || local.symlink_metadata()?.is_symlink()
            {
                return Err(AppError::StorageError("工作区路径无效。".into()));
            }
            if Path::new(&entry.local_path) != local {
                entry.local_path = local.to_string_lossy().into_owned();
                registry.register(entry)?;
            }
        }
        drop(registry);
        Ok(core)
    }
    pub fn used(&self, id: &str) -> AppResult<u64> {
        let path = self.dir(id).join("workspaces");
        if !path.try_exists()? {
            return Ok(0);
        }
        let mut size = 0;
        for entry in walkdir::WalkDir::new(path) {
            let entry = entry.map_err(|e| AppError::IoError(e.to_string()))?;
            if entry.file_type().is_file() {
                size += fs::metadata(entry.path())?.len();
            }
        }
        Ok(size)
    }
    pub fn info(&self, u: &User) -> AppResult<Value> {
        Ok(
            json!({"id":u.id,"username":u.username,"admin":u.admin(),"disabled":u.disabled,
            "totp":u.factor.is_some(),"email":u.email,"login_methods":u.methods(),"has_key":u.key_hash.is_some(),"key_expires_at":u.key_expires_at,"biometric_count":u.biometric_devices.len(),"must_change":u.must_change,"quota_mb":u.quota_mb,
            "used_bytes":self.used(&u.id)?}),
        )
    }
}
