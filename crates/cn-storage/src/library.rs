use crate::{attachments::row_to_attachment_meta, db::map_sql_err, VaultDb};
use cn_core::{now_ms, AppError, AppResult, LibraryIndex};
use rusqlite::params;

impl VaultDb {
    /// Return references only. Do not materialize notes or media bytes for the library.
    pub fn library_index(&self) -> AppResult<LibraryIndex> {
        self.with_conn(|conn| {
            let tx = conn.unchecked_transaction().map_err(map_sql_err)?;
            let visible = "WITH RECURSIVE visible(id) AS (
                SELECT id FROM pages WHERE parent_id IS NULL AND is_deleted=0 AND is_node_locked=0
                UNION SELECT p.id FROM pages p JOIN visible v ON p.parent_id=v.id
                WHERE p.is_deleted=0 AND p.is_node_locked=0) ";
            let attachments = tx.prepare(&format!("{visible}
                SELECT id,page_id,block_id,blob_id,thumb_blob_id,original_name,mime_type,
                    size_bytes,sha256_plain,meta_json,created_at FROM attachments
                WHERE is_deleted=0 AND page_id IN visible ORDER BY size_bytes DESC"))
                .map_err(map_sql_err)?
                .query_map([], |r| row_to_attachment_meta(self.workspace_id(),r))
                .map_err(map_sql_err)?.collect::<Result<_,_>>().map_err(map_sql_err)?;
            let links = tx.prepare(&format!("{visible}
                SELECT DISTINCT source_page_id,target_page_id FROM block_links
                WHERE source_page_id IN visible AND target_page_id IN visible"))
                .map_err(map_sql_err)?.query_map([], |r| Ok((r.get(0)?,r.get(1)?)))
                .map_err(map_sql_err)?.collect::<Result<_,_>>().map_err(map_sql_err)?;
            let positions = tx.prepare(&format!("{visible}
                SELECT v.id,k.value_json FROM visible v JOIN workspace_kv k ON k.key=('canvas.' || v.id)"))
                .map_err(map_sql_err)?.query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))
                .map_err(map_sql_err)?.collect::<Result<Vec<_>,_>>().map_err(map_sql_err)?
                .into_iter().filter_map(|(id,raw)| serde_json::from_str::<(u32,u32)>(&raw).ok().map(|pos|(id,pos))).collect();
            tx.commit().map_err(map_sql_err)?;
            Ok(LibraryIndex { attachments, links, positions })
        })
    }

    /// None reads, an empty term clears. Only explicitly opened results are recorded.
    pub fn search_history(&self, term: Option<&str>) -> AppResult<Vec<String>> {
        self.with_tx(|tx| {
            if let Some(term) = term.map(str::trim) {
                if term.len() > 1024 {
                    return Err(AppError::InvalidInput("搜索词过长".into()));
                }
                if term.is_empty() {
                    tx.execute("DELETE FROM search_history", []).map_err(map_sql_err)?;
                } else {
                    tx.execute("INSERT OR REPLACE INTO search_history(query,used_at) VALUES (?1,?2)",
                        params![term, now_ms()]).map_err(map_sql_err)?;
                    tx.execute("DELETE FROM search_history WHERE rowid IN (
                        SELECT rowid FROM search_history ORDER BY used_at DESC,rowid DESC LIMIT -1 OFFSET 10)",[])
                        .map_err(map_sql_err)?;
                }
            }
            let mut stmt = tx.prepare("SELECT query FROM search_history ORDER BY used_at DESC,rowid DESC").map_err(map_sql_err)?;
            let rows = stmt.query_map([], |row|row.get(0)).map_err(map_sql_err)?;
            rows.collect::<Result<_,_>>().map_err(map_sql_err)
        })
    }
}
