//! Validation and migration of isolated, unpublished vault copies.

use std::collections::BTreeSet;
use std::io::Read;

use cn_core::{AppError, AppResult};
use rusqlite::{params, Connection};

use crate::db::{insert_sync_op, map_sql_err, run_migrations, VaultDb, SCHEMA_DDL};
use crate::SyncOpRecord;

/// Archive SQL must be exactly what a local build emits. In particular, never
/// open user-supplied triggers, views, virtual tables or generated expressions
/// for writes. Version 1 archives predate the optional local drafts table.
type SchemaEntry = (String, String, String, Option<String>);
fn schema(conn: &Connection) -> AppResult<BTreeSet<SchemaEntry>> {
    let mut stmt = conn
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_master LIMIT 256")
        .map_err(map_sql_err)?;
    let cursor = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, Option<String>>(3)?
                    .map(|s| s.replace("\r\n", "\n")),
            ))
        })
        .map_err(map_sql_err)?;
    cursor.collect::<Result<_, _>>().map_err(map_sql_err)
}

impl VaultDb {
    /// Include trashed pages, whose live attachments are needed for undo.
    pub fn referenced_blob_ids(&self) -> AppResult<Vec<String>> {
        self.required_attachment_files(true)
    }

    pub fn required_attachment_files(&self, include_originals: bool) -> AppResult<Vec<String>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT blob_id FROM attachments WHERE is_deleted = 0 AND ?1
                 UNION SELECT thumb_blob_id FROM attachments
                 WHERE is_deleted = 0 AND thumb_blob_id IS NOT NULL",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map([include_originals], |r| r.get(0))
                .map_err(map_sql_err)?;
            rows.collect::<Result<_, _>>().map_err(map_sql_err)
        })
    }

    /// Run before open() can create tables in an incomplete backup.
    pub fn verify_backup_db(&self) -> AppResult<()> {
        self.with_conn(|conn| {
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .map_err(map_sql_err)?;
            let mut expected = Connection::open_in_memory().map_err(map_sql_err)?;
            if version == 1 {
                expected.execute_batch(SCHEMA_DDL).map_err(map_sql_err)?;
            } else if version == 2 {
                run_migrations(&mut expected)?;
            } else {
                return Err(AppError::InvalidInput("不支持该备份的数据库版本".into()));
            }
            let actual = schema(conn)?;
            let mut allowed = schema(&expected)?;
            if version == 1 {
                for table in ["page_drafts", "search_history"] {
                    if !actual.iter().any(|row| row.1 == table) {
                        allowed.retain(|row| row.2 != table);
                    }
                }
                if !actual.iter().any(|row| row.1 == "idx_blocks_revision") {
                    allowed.retain(|row| row.1 != "idx_blocks_revision");
                }
            }
            if actual != allowed {
                return Err(AppError::InvalidInput(
                    "备份数据库结构与当前版本不兼容".into(),
                ));
            }
            let integrity: String = conn
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .map_err(map_sql_err)?;
            if integrity != "ok" {
                return Err(AppError::CryptoIntegrityFailed("备份数据库损坏".into()));
            }
            Ok(())
        })
    }

    /// A restored device never inherits another device's upload counter,
    /// credentials or transient sync status. A fork also gets its own history
    /// of sync operations, built from the current contents after migration.
    pub fn prepare_restored_vault(&self, source_id: &str, max_history_size: u64) -> AppResult<()> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM workspace_kv WHERE key LIKE 'local.%' OR key LIKE '%.local' OR hlc = 'local'", [])
                .map_err(map_sql_err)?;
            if self.workspace_id() == source_id {
                return Ok(());
            }
            tx.execute_batch("DELETE FROM sync_cursors; DELETE FROM sync_ops;")
                .map_err(map_sql_err)?;
            let previous = [
                format!("cn-blob://localhost/{source_id}/"),
                format!("https://cn-blob.localhost/{source_id}/"),
                format!("http://cn-blob.localhost/{source_id}/"),
            ];
            let new = format!("cn-blob://localhost/{}/", self.workspace_id());
            for (table, field) in [
                ("blocks", "props_json"), ("blocks", "content_json"),
                ("pages", "cover_json"), ("pages", "page_props_json"),
                ("database_rows", "values_json"), ("database_rows", "cell_hlcs"),
                ("database_fields", "options_json"),
                ("database_views", "config_json"),
                ("page_drafts", "doc_json"),
            ] {
                for old in &previous {
                    tx.execute(
                        &format!("UPDATE {table} SET {field} = replace({field}, ?1, ?2)
                                  WHERE instr({field}, ?1) > 0"),
                        params![old, new],
                    ).map_err(map_sql_err)?;
                }
            }
            let mut snapshots = tx.prepare("SELECT id, blocks_zstd FROM page_snapshots")
                .map_err(map_sql_err)?;
            let mut rows = snapshots.query([]).map_err(map_sql_err)?;
            let mut remaining = max_history_size;
            while let Some(row) = rows.next().map_err(map_sql_err)? {
                let id: String = row.get(0).map_err(map_sql_err)?;
                let bytes: Vec<u8> = row.get(1).map_err(map_sql_err)?;
                let mut decoder = zstd::Decoder::new(&bytes[..])?;
                decoder.window_log_max(26)?;
                let limit = remaining.min(64 * 1024 * 1024);
                let mut raw = Vec::new();
                if decoder.take(limit + 1).read_to_end(&mut raw)? as u64 > limit {
                    return Err(AppError::InvalidInput("备份中的历史版本过大".into()));
                }
                remaining -= raw.len() as u64;
                let json = String::from_utf8(raw)
                    .map_err(|_| AppError::StorageError("历史版本编码损坏".into()))?;
                if previous.iter().any(|old| json.contains(old)) {
                    let rewritten = previous.iter().fold(json, |text, old| text.replace(old, &new));
                    let compressed = zstd::encode_all(rewritten.as_bytes(), 3)?;
                    tx.execute("UPDATE page_snapshots SET blocks_zstd = ?1 WHERE id = ?2",
                               params![compressed, id]).map_err(map_sql_err)?;
                }
            }
            Ok(())
        })
    }

    pub fn enqueue_restored_snapshot(&self, ops: &[SyncOpRecord]) -> AppResult<()> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM sync_ops", [])
                .map_err(map_sql_err)?;
            for op in ops {
                insert_sync_op(
                    tx,
                    &op.hlc,
                    &op.device_id,
                    &op.entity_type,
                    &op.entity_id,
                    &op.op_type,
                    None,
                    &op.payload_json,
                    op.created_at,
                )?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_v1_is_accepted_but_extra_schema_is_rejected_before_migration() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("legacy.db");
        let key = [27; 32];
        // Reconstruct the schema from the previous release of CloudNotes.
        let db = VaultDb::open(&path, "v1", &key).unwrap();
        db.with_conn(|conn| {
            conn.execute_batch(
                "DROP INDEX idx_blocks_revision;
             DROP TABLE page_drafts;
             DROP TABLE search_history;
             ALTER TABLE database_fields DROP COLUMN hlc;
             ALTER TABLE database_views DROP COLUMN hlc;
             ALTER TABLE database_rows DROP COLUMN cell_hlcs;
             PRAGMA user_version = 1;",
            )
            .map_err(map_sql_err)
        })
        .unwrap();
        drop(db);
        let old = VaultDb::open_existing(path, "v1", &key, true).unwrap();
        old.verify_backup_db().unwrap();
        old.with_conn(|conn| conn.execute_batch(
            "CREATE TRIGGER refuse_write BEFORE INSERT ON pages BEGIN SELECT RAISE(ABORT, 'unexpected'); END;"
        ).map_err(map_sql_err)).unwrap();
        assert!(old.verify_backup_db().is_err());
    }
}
