use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use parking_lot::Mutex;
use rusqlite::{backup::Backup, params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use cn_core::{
    new_id, now_ms, AppError, AppResult, HlcClock, SearchHit, SearchQuery,
};

/// Encrypted workspace profile stored inside `workspace_kv` (key = `workspace.profile`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceProfile {
    pub name: String,
    pub icon: String,
    pub accent_color: String,
}

impl Default for WorkspaceProfile {
    fn default() -> Self {
        Self {
            name: "Personal".to_string(),
            icon: "📓".to_string(),
            accent_color: "#3b82f6".to_string(),
        }
    }
}

pub const KV_WORKSPACE_PROFILE: &str = "workspace.profile";

/// Full schema DDL from DESIGN-02 §2.1–§2.4.
pub(crate) const SCHEMA_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS workspace_kv (
    key         TEXT PRIMARY KEY,
    value_json  TEXT NOT NULL,
    updated_at  INTEGER NOT NULL,
    hlc         TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pages (
    id                  TEXT PRIMARY KEY,
    parent_id           TEXT,
    order_key           TEXT NOT NULL,
    node_type           TEXT NOT NULL DEFAULT 'document',
    title               TEXT NOT NULL DEFAULT '',
    icon                TEXT,
    cover_json          TEXT,
    page_props_json     TEXT NOT NULL DEFAULT '{}',
    is_favorite         INTEGER NOT NULL DEFAULT 0,
    is_template         INTEGER NOT NULL DEFAULT 0,
    is_node_locked      INTEGER NOT NULL DEFAULT 0,
    node_lock_meta_json TEXT,
    is_deleted          INTEGER NOT NULL DEFAULT 0,
    deleted_at          INTEGER,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    hlc                 TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pages_parent_order ON pages(parent_id, order_key) WHERE is_deleted = 0;
CREATE INDEX IF NOT EXISTS idx_pages_favorite     ON pages(is_favorite, updated_at) WHERE is_deleted = 0;
CREATE INDEX IF NOT EXISTS idx_pages_deleted      ON pages(deleted_at) WHERE is_deleted = 1;

CREATE TABLE IF NOT EXISTS blocks (
    id           TEXT PRIMARY KEY,
    page_id      TEXT NOT NULL,
    parent_id    TEXT,
    order_key    TEXT NOT NULL,
    block_type   TEXT NOT NULL,
    props_json   TEXT NOT NULL DEFAULT '{}',
    content_json TEXT NOT NULL DEFAULT '[]',
    plain_text   TEXT NOT NULL DEFAULT '',
    is_deleted   INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    hlc          TEXT NOT NULL,
    FOREIGN KEY (page_id) REFERENCES pages(id)
);

CREATE INDEX IF NOT EXISTS idx_blocks_page_tree ON blocks(page_id, parent_id, order_key) WHERE is_deleted = 0;
CREATE INDEX IF NOT EXISTS idx_blocks_updated   ON blocks(page_id, updated_at);
CREATE INDEX IF NOT EXISTS idx_blocks_revision  ON blocks(page_id, hlc);

CREATE TABLE IF NOT EXISTS block_links (
    id               TEXT PRIMARY KEY,
    source_page_id   TEXT NOT NULL,
    source_block_id  TEXT NOT NULL,
    target_page_id   TEXT NOT NULL,
    target_block_id  TEXT,
    link_type        TEXT NOT NULL,
    created_at       INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_links_target_page  ON block_links(target_page_id, link_type);
CREATE INDEX IF NOT EXISTS idx_links_target_block ON block_links(target_block_id) WHERE target_block_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_links_source_block ON block_links(source_block_id);

CREATE TABLE IF NOT EXISTS attachments (
    id              TEXT PRIMARY KEY,
    page_id         TEXT NOT NULL,
    block_id        TEXT,
    blob_id         TEXT NOT NULL,
    thumb_blob_id   TEXT,
    original_name   TEXT NOT NULL,
    mime_type       TEXT NOT NULL,
    size_bytes      INTEGER NOT NULL,
    sha256_plain    TEXT NOT NULL,
    meta_json       TEXT NOT NULL DEFAULT '{}',
    is_deleted      INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    hlc             TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_attachments_page ON attachments(page_id) WHERE is_deleted = 0;
CREATE INDEX IF NOT EXISTS idx_attachments_blob ON attachments(blob_id);

CREATE TABLE IF NOT EXISTS tags (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    color       TEXT NOT NULL DEFAULT 'gray',
    created_at  INTEGER NOT NULL,
    hlc         TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS page_tags (
    page_id     TEXT NOT NULL,
    tag_id      TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (page_id, tag_id)
);

CREATE TABLE IF NOT EXISTS page_snapshots (
    id              TEXT PRIMARY KEY,
    page_id         TEXT NOT NULL,
    snapshot_reason TEXT NOT NULL,
    blocks_zstd     BLOB NOT NULL,
    block_count     INTEGER NOT NULL,
    created_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_snapshots_page_time ON page_snapshots(page_id, created_at DESC);

-- Local recovery data only. Never enter workspace_kv, sync packs or FTS.
CREATE TABLE IF NOT EXISTS page_drafts (
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    client_id TEXT NOT NULL,
    id TEXT NOT NULL,
    base_hlc TEXT NOT NULL,
    doc_json TEXT NOT NULL,
    PRIMARY KEY (page_id, client_id)
);

CREATE TABLE IF NOT EXISTS search_history (
    query TEXT PRIMARY KEY,
    used_at INTEGER NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS fts_index USING fts5(
    entity_id UNINDEXED,
    page_id   UNINDEXED,
    entity_type UNINDEXED,
    tokens,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE IF NOT EXISTS sync_ops (
    op_id         TEXT PRIMARY KEY,
    hlc           TEXT NOT NULL,
    device_id     TEXT NOT NULL,
    entity_type   TEXT NOT NULL,
    entity_id     TEXT NOT NULL,
    op_type       TEXT NOT NULL,
    base_hlc      TEXT,
    payload_json  TEXT NOT NULL,
    is_pushed     INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sync_ops_unpushed ON sync_ops(is_pushed, hlc) WHERE is_pushed = 0;
CREATE INDEX IF NOT EXISTS idx_sync_ops_entity   ON sync_ops(entity_type, entity_id, hlc);

CREATE TABLE IF NOT EXISTS sync_cursors (
    remote_device_id  TEXT PRIMARY KEY,
    last_pack_seq     INTEGER NOT NULL DEFAULT 0,
    last_pack_hlc     TEXT NOT NULL DEFAULT '',
    updated_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS databases (
    id             TEXT PRIMARY KEY,
    page_id        TEXT,
    title          TEXT NOT NULL DEFAULT '未命名多维表',
    icon           TEXT,
    description    TEXT NOT NULL DEFAULT '',
    is_inline      INTEGER NOT NULL DEFAULT 0,
    auto_id_prefix TEXT NOT NULL DEFAULT 'REC-',
    next_auto_id   INTEGER NOT NULL DEFAULT 1,
    is_deleted     INTEGER NOT NULL DEFAULT 0,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    hlc            TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_databases_page ON databases(page_id) WHERE is_deleted = 0;

CREATE TABLE IF NOT EXISTS database_fields (
    id           TEXT PRIMARY KEY,
    database_id  TEXT NOT NULL,
    name         TEXT NOT NULL,
    field_type   TEXT NOT NULL,
    order_key    TEXT NOT NULL,
    options_json TEXT NOT NULL DEFAULT '{}',
    width        INTEGER NOT NULL DEFAULT 180,
    is_visible   INTEGER NOT NULL DEFAULT 1,
    is_primary   INTEGER NOT NULL DEFAULT 0,
    is_deleted   INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (database_id) REFERENCES databases(id)
);

CREATE INDEX IF NOT EXISTS idx_db_fields_db ON database_fields(database_id, order_key) WHERE is_deleted = 0;

CREATE TABLE IF NOT EXISTS database_views (
    id          TEXT PRIMARY KEY,
    database_id TEXT NOT NULL,
    name        TEXT NOT NULL,
    view_type   TEXT NOT NULL DEFAULT 'table',
    order_key   TEXT NOT NULL,
    config_json TEXT NOT NULL DEFAULT '{}',
    is_deleted  INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (database_id) REFERENCES databases(id)
);

CREATE INDEX IF NOT EXISTS idx_db_views_db ON database_views(database_id, order_key) WHERE is_deleted = 0;

CREATE TABLE IF NOT EXISTS database_rows (
    id          TEXT PRIMARY KEY,
    database_id TEXT NOT NULL,
    page_id     TEXT NOT NULL,
    order_key   TEXT NOT NULL,
    auto_id     INTEGER NOT NULL,
    values_json TEXT NOT NULL DEFAULT '{}',
    is_deleted  INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    hlc         TEXT NOT NULL,
    FOREIGN KEY (database_id) REFERENCES databases(id),
    FOREIGN KEY (page_id) REFERENCES pages(id)
);

CREATE INDEX IF NOT EXISTS idx_db_rows_db   ON database_rows(database_id, order_key) WHERE is_deleted = 0;
CREATE INDEX IF NOT EXISTS idx_db_rows_page ON database_rows(page_id) WHERE is_deleted = 0;
"#;

/// Validate and normalize a 256-bit key represented as 64 hex characters.
fn normalize_hex_key(db_key_hex: &str) -> AppResult<Zeroizing<String>> {
    let trimmed = db_key_hex.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AppError::InvalidInput(
            "SQLCipher db_key_hex must be exactly 64 hex characters (256-bit)".into(),
        ));
    }
    Ok(Zeroizing::new(trimmed.to_ascii_lowercase()))
}

/// Apply the exact SQLCipher PRAGMA sequence mandated by DESIGN-03 §3.2.
fn configure_sqlcipher_connection(conn: &Connection, db_key_hex: &str) -> AppResult<()> {
    let pragma_sql = Zeroizing::new(format!(
        r#"
        PRAGMA key = "x'{db_key_hex}'";
        PRAGMA cipher_page_size = 4096;
        PRAGMA cipher_hmac_algorithm = HMAC_SHA512;
        PRAGMA cipher_memory_security = ON;
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA secure_delete = ON;
        PRAGMA foreign_keys = ON;
        "#
    ));

    conn.execute_batch(&pragma_sql).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("SQLCipher key/pragma initialization failed: {e}"))
    })?;

    // Immediately verify decryption by reading sqlite_master (DESIGN-03 §3.2)
    let _count: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
        .map_err(|e| {
            AppError::CryptoIntegrityFailed(format!(
                "failed to decrypt vault.db (invalid key or corrupted database): {e}"
            ))
        })?;

    // Host policy must never travel with a synced workspace or an exported vault.
    conn.execute_batch("CREATE TEMP TABLE snapshot_policy (keep INTEGER NOT NULL)")
        .map_err(map_sql_err)?;
    Ok(())
}

/// Thread-safe handle to an encrypted per-workspace SQLCipher `vault.db`.
pub struct VaultDb {
    pub(crate) conn: Mutex<Connection>,
    db_path: PathBuf,
    workspace_id: String,
    /// Retained strictly in `Zeroizing` memory so `online_backup_to` creates an encrypted backup
    /// with the identical SQLCipher key and wipes the key automatically on `Drop`.
    db_key_hex: Zeroizing<String>,
}

impl VaultDb {
    /// Open a pre-existing, initialized database for a delegated operation.
    /// No creation or migration. Enforce read-only grants in SQLite as well.
    pub fn open_existing(
        db_path: PathBuf,
        workspace_id: &str,
        db_key: &[u8; 32],
        writable: bool,
    ) -> AppResult<Self> {
        use rusqlite::OpenFlags;
        let access = if writable {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let conn = Connection::open_with_flags(&db_path, access | OpenFlags::SQLITE_OPEN_NOFOLLOW)
            .map_err(map_sql_err)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(map_sql_err)?;
        let db_key_hex = Zeroizing::new(hex::encode(db_key));
        configure_sqlcipher_connection(&conn, &db_key_hex)?;
        Ok(Self {
            conn: Mutex::new(conn),
            db_path,
            workspace_id: workspace_id.to_owned(),
            db_key_hex,
        })
    }

    /// Open (or create) an encrypted `vault.db` using a raw 256-bit key `[u8; 32]`.
    pub fn open(
        path: impl AsRef<Path>,
        workspace_id: impl Into<String>,
        db_key: &[u8; 32],
    ) -> AppResult<Self> {
        let hex_key = Zeroizing::new(hex::encode(db_key));
        Self::open_with_hex_key(path, workspace_id, &hex_key)
    }

    /// Open (or create) an encrypted `vault.db` using a 64-character hex string key.
    pub fn open_with_hex_key(
        path: impl AsRef<Path>,
        workspace_id: impl Into<String>,
        db_key_hex: &str,
    ) -> AppResult<Self> {
        let normalized_key = normalize_hex_key(db_key_hex)?;
        let db_path = path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut conn = Connection::open(&db_path)
            .map_err(|e| AppError::StorageError(format!("failed to open vault.db: {e}")))?;
        let _ = conn.busy_timeout(Duration::from_secs(5));

        configure_sqlcipher_connection(&conn, &normalized_key)?;
        run_migrations(&mut conn)?;
        let ws_id = workspace_id.into();
        tracing::debug!(workspace_id = %ws_id, "opened SQLCipher vault.db");

        Ok(Self {
            conn: Mutex::new(conn),
            db_path,
            workspace_id: ws_id,
            db_key_hex: normalized_key,
        })
    }

    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Execute a read/write closure holding the underlying encrypted SQLCipher connection.
    pub fn with_conn<F, R>(&self, f: F) -> AppResult<R>
    where
        F: FnOnce(&Connection) -> AppResult<R>,
    {
        let guard = self.conn.lock();
        f(&guard)
    }

    /// Execute a closure inside a single SQLite `IMMEDIATE` transaction.
    pub fn with_tx<F, R>(&self, f: F) -> AppResult<R>
    where
        F: FnOnce(&Transaction<'_>) -> AppResult<R>,
    {
        let mut guard = self.conn.lock();
        let tx = guard
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(map_sql_err)?;
        let res = f(&tx)?;
        tx.commit().map_err(map_sql_err)?;
        Ok(res)
    }

    /// Perform an encrypted SQLite Online Backup to `dest_path` for `.cnote-vault` cold snapshots.
    ///
    /// The destination database is opened with the exact same SQLCipher key and parameters so zero
    /// plaintext ever touches disk.
    pub fn online_backup_to(&self, dest_path: &Path) -> AppResult<()> {
        self.backup_with_key(dest_path, &self.db_key_hex)
    }

    /// Restore an independent copy with a fresh workspace key. The destination
    /// is always encrypted, including while the backup is in progress.
    pub fn copy_to_new_vault(&self, dest_path: &Path, key: &[u8; 32]) -> AppResult<()> {
        let hex_key = Zeroizing::new(hex::encode(key));
        self.backup_with_key(dest_path, &hex_key)
    }

    /// Read inventory from the exact encrypted snapshot being archived. When
    /// a second device joins, it must skip packs already pushed by this one.
    pub fn backup_inventory(&self, path: &Path, device_id: Option<&str>) -> AppResult<Vec<String>> {
        self.online_backup_to(path)?;
        let snapshot = Self::open_with_hex_key(path, &self.workspace_id, &self.db_key_hex)?;
        if let Some(device) = device_id {
            if let Some(raw) = snapshot.get_kv("sync.state.local")? {
                let state: serde_json::Value = serde_json::from_str(&raw)?;
                if let Some(seq) = state["last_pushed_seq"].as_i64().filter(|n| *n > 0) {
                    snapshot.upsert_sync_cursor(device, seq, "")?;
                }
            }
        }
        // Never transfer cached credentials, offline draft keys or device
        // counters. The encrypted content and local page drafts are retained.
        snapshot.prepare_restored_vault(&self.workspace_id, u64::MAX)?;
        let ids = snapshot.referenced_blob_ids()?;
        snapshot.with_conn(|conn| {
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").map_err(map_sql_err)
        })?;
        Ok(ids)
    }

    fn backup_with_key(&self, dest_path: &Path, key_hex: &str) -> AppResult<()> {
        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::File::create_new(dest_path)?;

        let src_guard = self.conn.lock();
        let mut dst_conn = Connection::open(dest_path)
            .map_err(|e| AppError::StorageError(format!("backup open dest failed: {e}")))?;

        let dst_pragma = Zeroizing::new(format!(
            r#"
            PRAGMA key = "x'{}'";
            PRAGMA cipher_page_size = 4096;
            PRAGMA cipher_hmac_algorithm = HMAC_SHA512;
            PRAGMA cipher_memory_security = ON;
            PRAGMA secure_delete = ON;
            "#,
            key_hex
        ));
        dst_conn
            .execute_batch(&dst_pragma)
            .map_err(|e| AppError::CryptoIntegrityFailed(format!("backup cipher init failed: {e}")))?;

        {
            let backup = Backup::new(&src_guard, &mut dst_conn)
                .map_err(|e| AppError::StorageError(format!("backup init failed: {e}")))?;
            backup
                .run_to_completion(128, Duration::from_millis(5), None)
                .map_err(|e| AppError::StorageError(format!("backup step failed: {e}")))?;
        }

        // The replica cursor and receipt log are bound to the original
        // endpoint. Portable vaults must keep their strict schema allowlist.
        crate::replica::strip_state(&dst_conn)?;
        Ok(())
    }

    /// Execute a full-text search across this encrypted workspace vault.
    pub fn search(
        &self,
        query: &SearchQuery,
        unlocked_node_ids: &HashSet<String>,
    ) -> AppResult<Vec<SearchHit>> {
        let guard = self.conn.lock();
        cn_search::search_connection(&guard, &self.workspace_id, query, unlocked_node_ids)
    }

    /// Read a key from `workspace_kv`.
    pub fn get_kv(&self, key: &str) -> AppResult<Option<String>> {
        let guard = self.conn.lock();
        guard
            .query_row(
                "SELECT value_json FROM workspace_kv WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sql_err)
    }

    /// Upsert a key in `workspace_kv` and append a `sync_ops` entry.
    pub fn set_kv(&self, key: &str, value_json: &str, hlc_clock: &HlcClock) -> AppResult<String> {
        self.with_tx(|tx| {
            let base_hlc: Option<String> = tx
                .query_row(
                    "SELECT hlc FROM workspace_kv WHERE key = ?1",
                    params![key],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sql_err)?;

            let now = now_ms();
            let hlc = hlc_clock.tick();

            tx.execute(
                r#"
                INSERT INTO workspace_kv (key, value_json, updated_at, hlc)
                VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(key) DO UPDATE SET
                    value_json = excluded.value_json,
                    updated_at = excluded.updated_at,
                    hlc = excluded.hlc
                "#,
                params![key, value_json, now, hlc],
            )
            .map_err(map_sql_err)?;

            let payload = serde_json::json!({
                "key": key,
                "value_json": value_json,
                "updated_at": now,
                "hlc": hlc,
            });
            insert_sync_op(
                tx,
                &hlc,
                hlc_clock.device_id(),
                "kv",
                key,
                "upsert",
                base_hlc.as_deref(),
                &payload.to_string(),
                now,
            )?;

            Ok(hlc)
        })
    }

    /// Read the encrypted workspace profile (`name`, `icon`, `accent_color`) from `workspace_kv`.
    pub fn get_workspace_profile(&self) -> AppResult<WorkspaceProfile> {
        match self.get_kv(KV_WORKSPACE_PROFILE)? {
            Some(raw) => Ok(serde_json::from_str(&raw)?),
            None => Ok(WorkspaceProfile::default()),
        }
    }

    /// Save the encrypted workspace profile (`name`, `icon`, `accent_color`) inside `workspace_kv`.
    pub fn set_workspace_profile(
        &self,
        profile: &WorkspaceProfile,
        hlc_clock: &HlcClock,
    ) -> AppResult<String> {
        let json = serde_json::to_string(profile)?;
        self.set_kv(KV_WORKSPACE_PROFILE, &json, hlc_clock)
    }
}

pub(crate) fn run_migrations(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(map_sql_err)?;
    tx.execute_batch(SCHEMA_DDL)
        .map_err(|e| AppError::StorageError(format!("schema migration failed: {e}")))?;
    let version: i64 = tx
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(map_sql_err)?;
    if version > 2 {
        return Err(AppError::InvalidInput("此工作空间由更新版本创建，请升级 CloudNotes 后打开".into()));
    }
    if version < 2 {
        crate::databases::sync::migrate(&tx)?;
        tx.execute_batch("PRAGMA user_version = 2;")
            .map_err(map_sql_err)?;
    }
    tx.commit().map_err(map_sql_err)
}

pub(crate) fn map_sql_err(err: rusqlite::Error) -> AppError {
    AppError::StorageError(err.to_string())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn insert_sync_op(
    tx: &Transaction<'_>,
    hlc: &str,
    device_id: &str,
    entity_type: &str,
    entity_id: &str,
    op_type: &str,
    base_hlc: Option<&str>,
    payload_json: &str,
    created_at: i64,
) -> AppResult<String> {
    let op_id = new_id();
    tx.execute(
        r#"
        INSERT INTO sync_ops (
            op_id, hlc, device_id, entity_type, entity_id,
            op_type, base_hlc, payload_json, is_pushed, created_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)
        "#,
        params![
            op_id,
            hlc,
            device_id,
            entity_type,
            entity_id,
            op_type,
            base_hlc,
            payload_json,
            created_at
        ],
    )
    .map_err(map_sql_err)?;
    Ok(op_id)
}
