//! Bounded private-space activity kept inside that space's encrypted DB.

use cn_core::{now_ms, AppError, AppResult, KeyMode};

use crate::AppCoreService;

const ACTIVITY: &str = "local.private_access.v1";
type AccessLog = Vec<(i64, Option<String>)>;

impl AppCoreService {
    pub(crate) fn is_private_workspace(&self, ws: &str) -> bool {
        self.registry
            .read()
            .get(ws)
            .is_some_and(|e| e.key_mode == KeyMode::IndependentPassword)
    }

    pub(crate) fn evict_private_workspaces(&self, except: Option<&str>) {
        let entries = self.registry.read().list().to_vec();
        for entry in entries {
            let id = &entry.workspace_id;
            if entry.key_mode == KeyMode::IndependentPassword && Some(id.as_str()) != except {
                if self.open_dbs.write().remove(id).is_some() {
                    self.wipe_external_temps();
                }
                self.security.evict_workspace_keys(id);
            }
        }
    }

    /// Successful independent unlocks use a null page ID. Do not store titles
    /// or append access history to sync_ops. This is a user-clearable history.
    pub(crate) fn append_private_access(&self, ws: &str, page: Option<&str>) -> AppResult<()> {
        let (db, _, _) = self.get_or_open_db(ws)?;
        db.with_tx(|tx| {
            let raw: String = tx
                .query_row(
                    "SELECT COALESCE((SELECT value_json FROM workspace_kv WHERE key=?1), '[]')",
                    [ACTIVITY],
                    |r| r.get(0),
                )
                .map_err(|e| AppError::StorageError(e.to_string()))?;
            let mut history: AccessLog = serde_json::from_str(&raw).unwrap_or_default();
            let now = now_ms();
            if page.is_some()
                && history
                    .first()
                    .is_some_and(|(t, id)| now.saturating_sub(*t) < 1000 && id.as_deref() == page)
            {
                return Ok(());
            }
            history.insert(0, (now, page.map(str::to_owned)));
            history.truncate(100);
            let data = serde_json::to_string(&history)?;
            tx.execute(
                "INSERT OR REPLACE INTO workspace_kv(key, value_json, updated_at, hlc)
                 VALUES (?1, ?2, ?3, 'local')",
                (ACTIVITY, data, now),
            )
            .map_err(|e| AppError::StorageError(e.to_string()))?;
            Ok(())
        })
    }

    pub fn private_access_history(&self, workspace: &str, clear: bool) -> AppResult<AccessLog> {
        let (db, _, _) = self.get_or_open_db(workspace)?;
        if !self.is_private_workspace(workspace) {
            return Err(AppError::InvalidInput(
                "仅独立密码工作空间记录访问历史".into(),
            ));
        }
        if clear {
            db.with_tx(|tx| {
                tx.execute("DELETE FROM workspace_kv WHERE key=?1", [ACTIVITY])
                    .map_err(|e| AppError::StorageError(e.to_string()))?;
                Ok(())
            })?;
            return Ok(Vec::new());
        }
        Ok(serde_json::from_str(
            db.get_kv(ACTIVITY)?.as_deref().unwrap_or("[]"),
        )?)
    }
}
