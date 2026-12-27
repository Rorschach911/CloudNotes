use cn_core::{AppError, AppResult, PageDraft};
use rusqlite::{params, OptionalExtension};

use crate::db::{map_sql_err, VaultDb};

impl VaultDb {
    /// Dedicated recovery cache key. Never derive it from the vault's own
    /// keys, append it to the sync log or carry it into a restored vault.
    pub fn draft_cache_key(&self) -> AppResult<(String, [u8; 32])> {
        const KEY: &str = "local.draft_key.v1";
        self.with_tx(|tx| {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT value_json FROM workspace_kv WHERE key=?1 AND hlc='local'",
                    [KEY],
                    |row| row.get(0),
                )
                .optional()
                .map_err(map_sql_err)?;
            if let Some(raw) = existing {
                return Ok(serde_json::from_str(&zeroize::Zeroizing::new(raw))?);
            }
            let entry = (cn_core::new_id(), *cn_crypto::generate_random_key_32());
            let raw = zeroize::Zeroizing::new(serde_json::to_string(&entry)?);
            tx.execute(
                "INSERT INTO workspace_kv(key,value_json,updated_at,hlc) VALUES (?1,?2,?3,'local')",
                params![KEY, raw.as_str(), cn_core::now_ms()],
            )
            .map_err(map_sql_err)?;
            Ok(entry)
        })
    }

    pub fn get_page_draft(&self, page: &str, client: &str) -> AppResult<Option<PageDraft>> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT id, base_hlc, doc_json FROM page_drafts WHERE page_id=?1 AND client_id=?2",
                params![page, client],
                |row| {
                    Ok(PageDraft {
                        id: row.get(0)?,
                        base_hlc: row.get(1)?,
                        doc_json: row.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(map_sql_err)
        })
    }

    pub fn save_page_draft(&self, page: &str, client: &str, draft: &PageDraft) -> AppResult<()> {
        if client.is_empty()
            || client.len() > 128
            || draft.id.is_empty()
            || draft.id.len() > 128
            || draft.base_hlc.len() > 128
            || serde_json::from_str::<serde_json::Value>(&draft.doc_json)
                .map_or(true, |v| v["type"] != "doc")
        {
            return Err(AppError::InvalidInput("草稿格式不正确".into()));
        }
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO page_drafts (page_id,client_id,id,base_hlc,doc_json)
                 VALUES (?1,?2,?3,?4,?5)
                 ON CONFLICT(page_id,client_id) DO UPDATE SET id=excluded.id,
                 base_hlc=excluded.base_hlc, doc_json=excluded.doc_json",
                params![page, client, draft.id, draft.base_hlc, draft.doc_json],
            )
            .map_err(map_sql_err)?;
            Ok(())
        })
    }

    pub fn delete_page_draft(&self, page: &str, client: &str, id: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM page_drafts WHERE page_id=?1 AND client_id=?2 AND id=?3",
                params![page, client, id],
            )
            .map_err(map_sql_err)?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_cache_key_is_local_to_the_vault() {
        let dir = tempfile::tempdir().unwrap();
        let first = VaultDb::open(dir.path().join("a.db"), "a", &[5; 32]).unwrap();
        let second = VaultDb::open(dir.path().join("b.db"), "b", &[7; 32]).unwrap();
        let before = first.count_unpushed_ops().unwrap();
        let key = first.draft_cache_key().unwrap();
        assert!(key == first.draft_cache_key().unwrap());
        assert!(key != second.draft_cache_key().unwrap());
        assert_eq!(before, first.count_unpushed_ops().unwrap());
        first.prepare_restored_vault("a", 0).unwrap();
        assert!(key != first.draft_cache_key().unwrap());
    }
}
