//! First-party server replicas. The outbox is the encrypted local sync_ops
//! journal. The server tracks only identity and order, never another copy
//! of deleted content. Clock order is not a safe pagination cursor.
mod feed;
mod merge;

use crate::db::map_sql_err;
use crate::sync_store::apply_remote_op_in_tx;
use crate::{AppError, AppResult, SyncOpRecord, VaultDb};
use cn_core::{new_id, now_ms, HlcClock, HlcTimestamp};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const BATCH: usize = 256;
const TARGET_BYTES: usize = 3 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct ReplicaRequest {
    workspace_id: String,
    epoch: Option<String>,
    after: i64,
    pub ops: Vec<SyncOpRecord>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct ReplicaReply {
    workspace_id: String,
    epoch: String,
    after: i64,
    next: i64,
    more: bool,
    accepted: Vec<String>,
    pub ops: Vec<SyncOpRecord>,
    pub conflicts: usize,
}

trait Sql<T> {
    fn sql(self) -> AppResult<T>;
}

impl<T> Sql<T> for rusqlite::Result<T> {
    fn sql(self) -> AppResult<T> {
        self.map_err(map_sql_err)
    }
}

fn invalid() -> AppError {
    AppError::InvalidInput("离线同步数据无效或已失效，本地更改仍保留。".into())
}

fn kv_page(key: &str) -> Option<&str> {
    key.strip_prefix("page_tags:")
        .or_else(|| key.strip_prefix("canvas."))
}

fn public_key(key: &str) -> bool {
    matches!(key, "workspace.profile" | "workbench.preferences.v1")
        || kv_page(key).is_some_and(|id| !id.is_empty())
}

/// A missing ancestor, protected ancestor or cycle makes the page inaccessible.
pub fn page_visible(conn: &Connection, page: &str) -> AppResult<bool> {
    conn.prepare_cached(
        "WITH RECURSIVE chain(id,parent_id) AS (
            SELECT id,parent_id FROM pages WHERE id=?1 AND is_node_locked=0 AND node_lock_meta_json IS NULL
            UNION SELECT p.id,p.parent_id FROM pages p JOIN chain ON p.id=chain.parent_id
                WHERE p.is_node_locked=0 AND p.node_lock_meta_json IS NULL
         ) SELECT EXISTS(SELECT 1 FROM chain WHERE parent_id IS NULL)"
    ).sql()?.query_row([page], |r| r.get(0)).sql()
}

fn cursor(tx: &Transaction<'_>) -> AppResult<(Option<String>, i64)> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS replica_cursor(
        id INTEGER PRIMARY KEY CHECK(id=1),epoch TEXT NOT NULL,seq INTEGER NOT NULL
    )",
    )
    .sql()?;
    Ok(tx
        .query_row("SELECT epoch,seq FROM replica_cursor WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .sql()?
        .unwrap_or_default())
}

impl VaultDb {
    pub fn replica_request(&self) -> AppResult<ReplicaRequest> {
        self.with_tx(|tx| {
            let (epoch, after) = cursor(tx)?;
            let mut ops = vec![];
            // Never transmit the local recovery/lock state or third-party sync secrets.
            tx.execute(
                "DELETE FROM sync_ops WHERE entity_type='kv' AND is_pushed=0
                AND entity_id NOT IN ('workspace.profile','workbench.preferences.v1')
                AND entity_id NOT GLOB 'canvas.?*' AND entity_id NOT GLOB 'page_tags:?*'",
                [],
            )
            .sql()?;
            if epoch.is_some() {
                let mut stmt = tx
                    .prepare(
                        "SELECT op_id, hlc, device_id, entity_type, entity_id,
                    op_type, base_hlc, payload_json, created_at FROM sync_ops
                    WHERE is_pushed=0 ORDER BY rowid LIMIT ?1",
                    )
                    .sql()?;
                let rows = stmt
                    .query_map([BATCH], |r| {
                        Ok(SyncOpRecord {
                            op_id: r.get(0)?,
                            hlc: r.get(1)?,
                            device_id: r.get(2)?,
                            entity_type: r.get(3)?,
                            entity_id: r.get(4)?,
                            op_type: r.get(5)?,
                            base_hlc: r.get(6)?,
                            payload_json: r.get(7)?,
                            created_at: r.get(8)?,
                            is_pushed: false,
                        })
                    })
                    .sql()?;
                let mut bytes = 0;
                for row in rows {
                    let op = row.sql()?;
                    if op.entity_type == "kv" && !public_key(&op.entity_id) {
                        return Err(invalid());
                    }
                    bytes += op.payload_json.len();
                    if bytes > TARGET_BYTES && !ops.is_empty() {
                        break;
                    }
                    ops.push(op);
                }
            }
            Ok(ReplicaRequest {
                workspace_id: self.workspace_id().into(),
                epoch,
                after,
                ops,
            })
        })
    }

    /// The RPC authenticates the user, enforces workspace access and verifies
    /// uploaded blobs before entering this transaction.
    pub fn replica_exchange(
        &self,
        request: &ReplicaRequest,
        clock: &HlcClock,
    ) -> AppResult<ReplicaReply> {
        if request.workspace_id != self.workspace_id()
            || request.ops.len() > BATCH
            || request.after < 0
            || (request.epoch.is_none() && (!request.ops.is_empty() || request.after != 0))
        {
            return Err(invalid());
        }
        self.with_tx(|tx| {
            let epoch = feed::initialize(tx)?;
            let latest: i64 = tx
                .query_row("SELECT coalesce(max(seq),0) FROM replica_feed", [], |r| {
                    r.get(0)
                })
                .sql()?;
            if request.epoch.as_ref().is_some_and(|e| e != &epoch) || request.after > latest {
                return Err(invalid());
            }
            let mut conflicts = 0;
            let mut accepted = Vec::with_capacity(request.ops.len());
            for op in &request.ops {
                let digest = Sha256::digest(serde_json::to_vec(op)?);
                let prior: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT digest FROM replica_seen WHERE op_id=?1",
                        [&op.op_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .sql()?;
                if let Some(prior) = prior {
                    if prior.as_slice() != &digest[..] {
                        return Err(invalid());
                    }
                } else {
                    conflicts += merge::upload(tx, op, request.after, latest, clock)?;
                    tx.execute(
                        "INSERT INTO replica_seen(op_id,digest) VALUES(?1,?2)",
                        params![op.op_id, &digest[..]],
                    )
                    .sql()?;
                }
                accepted.push(op.op_id.clone());
            }
            let (ops, next, more) =
                feed::pull(tx, self.workspace_id(), request.after, clock.device_id())?;
            Ok(ReplicaReply {
                workspace_id: request.workspace_id.clone(),
                epoch,
                after: request.after,
                next,
                more,
                accepted,
                ops,
                conflicts,
            })
        })
    }

    /// Acknowledge and advance atomically. If the editor committed a later
    /// mutation while the request was in flight, drain it first and re-read
    /// from the same cursor so incoming state cannot overwrite a pending edit.
    pub fn replica_accept(
        &self,
        request: &ReplicaRequest,
        reply: &ReplicaReply,
        clock: &HlcClock,
    ) -> AppResult<bool> {
        if request.workspace_id != self.workspace_id()
            || reply.workspace_id != request.workspace_id
            || reply.after != request.after
            || reply.next < request.after
            || request.epoch.as_ref().is_some_and(|e| e != &reply.epoch)
            || !reply
                .accepted
                .iter()
                .eq(request.ops.iter().map(|op| &op.op_id))
        {
            return Err(invalid());
        }
        self.with_tx(|tx| {
            if cursor(tx)? != (request.epoch.clone(), request.after) {
                return Err(invalid());
            }
            for op in &request.ops {
                if tx
                    .execute(
                        "DELETE FROM sync_ops WHERE op_id=?1 AND is_pushed=0",
                        [&op.op_id],
                    )
                    .sql()?
                    != 1
                {
                    return Err(invalid());
                }
            }
            let pending: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sync_ops WHERE is_pushed=0)",
                    [],
                    |r| r.get(0),
                )
                .sql()?;
            if !pending {
                for op in &reply.ops {
                    feed::accept(tx, op, clock)?;
                }
            }
            tx.execute(
                "INSERT OR REPLACE INTO replica_cursor(id,epoch,seq) VALUES(1,?1,?2)",
                params![
                    reply.epoch,
                    if pending { request.after } else { reply.next }
                ],
            )
            .sql()?;
            Ok(pending || reply.more)
        })
    }
}

pub(crate) fn strip_state(conn: &Connection) -> AppResult<()> {
    for &(_, table, _) in feed::TABLES {
        for action in ["INSERT", "UPDATE", "DELETE"] {
            conn.execute_batch(&format!("DROP TRIGGER IF EXISTS replica_{table}_{action};"))
                .sql()?;
        }
    }
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS replica_visibility;
        DROP INDEX IF EXISTS idx_offline_callouts;
        DROP TABLE IF EXISTS replica_recovery;
        DROP TABLE IF EXISTS replica_seen;
        DROP TABLE IF EXISTS replica_feed;
        DROP TABLE IF EXISTS replica_origin;
        DROP TABLE IF EXISTS replica_cursor;
        DROP TABLE IF EXISTS offline_snapshots;",
    )
    .sql()
}
