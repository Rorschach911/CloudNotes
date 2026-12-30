//! 按设备归并的持久化登录历史存储（加密落盘，过往登录信息至多保留 180 天）。
use super::{AppResult, HeaderMap};
use cn_crypto::{decrypt_aead_packed, encrypt_aead_packed, hkdf_sha256_32, write_bytes_atomic};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const FILE: &str = "device-history.enc";
const DOMAIN: &[u8] = b"cloudnotes-device-history-v1";
/// 登录历史最长保留 180 天（毫秒）。
pub const RETENTION_MS: i64 = 180 * 24 * 60 * 60 * 1000;
const MAX_HISTORY_PER_DEVICE: usize = 200;
const MAX_DEVICES_PER_USER: usize = 64;

/// 单次设备登录记录。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoginEntry {
    pub at: i64,
    pub ip: String,
    pub method: String,
    pub device: String,
}

/// 按 `(user_id, device_id)` 归并的持久化设备档案。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceRecord {
    pub id: String,
    pub user_id: String,
    pub device: String,
    pub first_seen: i64,
    pub last_login: i64,
    pub last_active: i64,
    pub last_ip: String,
    pub last_method: String,
    pub login_count: u64,
    pub history: VecDeque<LoginEntry>,
}

/// 读取并校验客户端传入的持久化设备 ID（`X-CloudNotes-Device`）。
pub fn client_device_id(h: &HeaderMap) -> Option<String> {
    let raw = h.get("x-cloudnotes-device")?.to_str().ok()?.trim();
    if (16..=64).contains(&raw.len())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Some(raw.to_owned())
    } else {
        None
    }
}

/// 读取经 HTTP 层规范化后的真实来源 IP。
pub fn client_ip_str(h: &HeaderMap) -> String {
    h.get("x-cn-real-ip")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1")
        .to_owned()
}

pub struct DeviceHistory {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    records: Vec<DeviceRecord>,
}

impl DeviceHistory {
    pub fn open(root: &Path, key: &[u8; 32]) -> AppResult<Self> {
        let path = root.join(FILE);
        let derived = hkdf_sha256_32(key, None, DOMAIN)?;
        let records = if path.try_exists()? {
            let plain = decrypt_aead_packed(&derived, &fs::read(&path)?, DOMAIN)?;
            serde_json::from_slice(&plain)?
        } else {
            vec![]
        };
        Ok(Self {
            path,
            key: derived,
            records,
        })
    }

    fn persist(&self) -> AppResult<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(&self.records)?);
        let packed = encrypt_aead_packed(&self.key, &bytes, DOMAIN)?;
        write_bytes_atomic(&self.path, &packed)
    }

    /// 裁剪超过 180 天的过往登录记录；无在线会话且无有效记录的过期设备一并清理。
    fn prune_in_memory(&mut self, now: i64, active: &HashSet<(String, String)>) -> bool {
        let cutoff = now.saturating_sub(RETENTION_MS);
        let mut changed = false;
        for rec in &mut self.records {
            let before = rec.history.len();
            rec.history.retain(|entry| entry.at >= cutoff);
            if rec.history.len() != before {
                changed = true;
            }
        }
        let before_devices = self.records.len();
        self.records.retain(|rec| {
            !rec.history.is_empty()
                || active.contains(&(rec.user_id.clone(), rec.id.clone()))
                || rec.last_active >= cutoff
        });
        if self.records.len() != before_devices {
            changed = true;
        }
        changed
    }

    pub fn prune(&mut self, now: i64, active: &HashSet<(String, String)>) -> AppResult<()> {
        if self.prune_in_memory(now, active) {
            self.persist()?;
        }
        Ok(())
    }

    /// 记录一次设备登录：同一设备复用原有条目，仅追加过往登录记录并更新活跃状态。
    pub fn record_login(
        &mut self,
        user_id: &str,
        device_id: &str,
        device: &str,
        ip: &str,
        method: &str,
        at: i64,
    ) -> AppResult<()> {
        let empty = HashSet::new();
        self.prune_in_memory(at, &empty);
        let entry = LoginEntry {
            at,
            ip: ip.to_owned(),
            method: method.to_owned(),
            device: device.to_owned(),
        };
        if let Some(existing) = self
            .records
            .iter_mut()
            .find(|r| r.user_id == user_id && r.id == device_id)
        {
            existing.device = device.to_owned();
            existing.last_login = at;
            existing.last_active = existing.last_active.max(at);
            existing.last_ip = ip.to_owned();
            existing.last_method = method.to_owned();
            existing.login_count = existing.login_count.saturating_add(1);
            existing.history.push_front(entry);
            existing.history.truncate(MAX_HISTORY_PER_DEVICE);
        } else {
            let mut history = VecDeque::with_capacity(1);
            history.push_front(entry);
            self.records.push(DeviceRecord {
                id: device_id.to_owned(),
                user_id: user_id.to_owned(),
                device: device.to_owned(),
                first_seen: at,
                last_login: at,
                last_active: at,
                last_ip: ip.to_owned(),
                last_method: method.to_owned(),
                login_count: 1,
                history,
            });
            // 限制单账号持久化设备数量，淘汰最久未活跃的旧记录
            let count = self.records.iter().filter(|r| r.user_id == user_id).count();
            if count > MAX_DEVICES_PER_USER {
                if let Some((idx, _)) = self
                    .records
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.user_id == user_id)
                    .min_by_key(|(_, r)| r.last_active)
                {
                    self.records.remove(idx);
                }
            }
        }
        self.persist()
    }

    pub fn remove_user(&mut self, user_id: &str) -> AppResult<()> {
        let before = self.records.len();
        self.records.retain(|r| r.user_id != user_id);
        if self.records.len() != before {
            self.persist()?;
        }
        Ok(())
    }

    /// 获取过滤并裁剪至 180 天内的设备档案列表。
    pub fn list(&self, user_id: Option<&str>, now: i64) -> Vec<DeviceRecord> {
        let cutoff = now.saturating_sub(RETENTION_MS);
        self.records
            .iter()
            .filter(|r| user_id.is_none_or(|uid| r.user_id == uid))
            .map(|r| {
                let mut cloned = r.clone();
                cloned.history.retain(|e| e.at >= cutoff);
                cloned
            })
            .filter(|r| !r.history.is_empty() || r.last_active >= cutoff)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn merges_logins_per_device_and_prunes_entries_older_than_180_days() {
        let tmp = tempdir().unwrap();
        let key = [42u8; 32];
        let mut store = DeviceHistory::open(tmp.path(), &key).unwrap();
        let now = 2_000_000_000_000i64;
        let old_181d = now - RETENTION_MS - 86_400_000;
        let within_179d = now - RETENTION_MS + 86_400_000;

        // 同一设备连续三次登录（其中一次超过 180 天）
        store
            .record_login("u1", "dev_aaaabbbbccccdddd", "CloudNotes/0.2.0 (android)", "10.0.0.1", "密码登录", old_181d)
            .unwrap();
        store
            .record_login("u1", "dev_aaaabbbbccccdddd", "CloudNotes/0.2.0 (android)", "10.0.0.2", "生物认证登录", within_179d)
            .unwrap();
        store
            .record_login("u1", "dev_aaaabbbbccccdddd", "CloudNotes/0.2.0 (android)", "10.0.0.3", "生物认证登录", now)
            .unwrap();

        // 重新从磁盘加载，验证加密持久化与按设备归并
        let reloaded = DeviceHistory::open(tmp.path(), &key).unwrap();
        let list = reloaded.list(Some("u1"), now);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "dev_aaaabbbbccccdddd");
        assert_eq!(list[0].login_count, 3);
        assert_eq!(list[0].last_ip, "10.0.0.3");
        // 超过 180 天的那条已被裁剪，保留 180 天内的 2 条且最新在前
        assert_eq!(list[0].history.len(), 2);
        assert_eq!(list[0].history[0].ip, "10.0.0.3");
        assert_eq!(list[0].history[1].ip, "10.0.0.2");
    }
}
