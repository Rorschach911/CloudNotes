//! Multiview tables share the normal sync journal and encrypted transport.
//! A definition, field, view and row each have independent versions. Row titles,
//! icons and contents belong to their backing pages and use normal page/block ops.
use cn_core::{
    new_id, now_ms, AppError, AppResult, DatabaseFieldDef, DatabaseMeta, DatabaseViewDef,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use crate::db::{insert_sync_op, map_sql_err};
use crate::pages::load_page_meta_in_conn;
use crate::{ApplyRemoteOpOutcome, SyncOpRecord};

#[derive(Clone, Copy)]
pub(crate) enum Part {
    Database,
    Field,
    View,
    Item,
}

#[derive(Serialize, Deserialize)]
struct RowState {
    id: String,
    database_id: String,
    page_id: String,
    order_key: String,
    auto_id: i64,
    values_json: String,
    cell_hlcs: String,
    created_at: i64,
    updated_at: i64,
}

/// Keep a version even for removed keys. Otherwise an offline peer can bring back
/// a cleared value when updating a different column in the same row.
pub(crate) fn cell_versions(
    old_versions: &str,
    old_json: &str,
    new_json: &str,
    hlc: &str,
) -> AppResult<String> {
    super::versions::write(old_versions, old_json, new_json, hlc, None)
}

pub(super) fn advance_counter(
    tx: &Transaction<'_>,
    database_id: &str,
    auto_id: i64,
    created_at: i64,
) -> AppResult<()> {
    tx.execute(
        "UPDATE databases SET next_auto_id = max(next_auto_id, ?2), updated_at = max(updated_at, ?3) WHERE id = ?1",
        params![database_id, auto_id.saturating_add(1), created_at],
    ).map_err(map_sql_err)?;
    Ok(())
}

/// The sidebar can trash or restore a backing page independently from the
/// database UI, including restoring a row that was deleted from a view.
pub(crate) fn set_page_deleted(
    tx: &Transaction<'_>,
    page_id: &str,
    deleted: bool,
    now: i64,
    hlc: &str,
    device: &str,
) -> AppResult<()> {
    for (table, part) in [("databases", Part::Database), ("database_rows", Part::Item)] {
        let mut stmt = tx
            .prepare_cached(&format!(
                "SELECT id,hlc FROM {table} WHERE page_id=?1 AND is_deleted<>?2"
            ))
            .map_err(map_sql_err)?;
        let records = stmt
            .query_map(params![page_id, deleted], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(map_sql_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sql_err)?;
        for (id, base) in records {
            tx.execute(
                &format!("UPDATE {table} SET is_deleted=?1,updated_at=?2,hlc=?3 WHERE id=?4"),
                params![deleted, now, hlc, id],
            )
            .map_err(map_sql_err)?;
            part.record(tx, &id, device, Some(&base))?;
        }
    }
    Ok(())
}

pub(crate) fn record_page(
    tx: &Transaction<'_>,
    id: &str,
    device: &str,
    base: Option<&str>,
) -> AppResult<()> {
    let page = load_page_meta_in_conn(tx, id)?;
    insert_sync_op(
        tx,
        &page.hlc,
        device,
        "page",
        id,
        if page.is_deleted { "delete" } else { "upsert" },
        base,
        &serde_json::to_string(&page)?,
        page.updated_at,
    )?;
    Ok(())
}

impl Part {
    fn kind(self) -> &'static str {
        match self {
            Self::Database => "database",
            Self::Field => "database_field",
            Self::View => "database_view",
            Self::Item => "database_row",
        }
    }

    // A single encoder for writes, legacy backfill and snapshots. Keep the
    // projection prefixes aligned with the database API's row decoders.
    pub(crate) fn select(self) -> &'static str {
        match self {
            Self::Database => "SELECT id, page_id, title, icon, description, is_inline,
                auto_id_prefix, next_auto_id, created_at, updated_at, hlc, is_deleted FROM databases",
            Self::Field => "SELECT id, database_id, name, field_type, order_key, options_json,
                width, is_visible, is_primary, hlc, is_deleted FROM database_fields",
            Self::View => "SELECT id, database_id, name, view_type, order_key, config_json,
                hlc, is_deleted FROM database_views",
            Self::Item => "SELECT id, database_id, page_id, order_key, auto_id, values_json,
                cell_hlcs, created_at, updated_at, hlc, is_deleted FROM database_rows",
        }
    }

    pub(crate) fn encode(self, row: &rusqlite::Row<'_>, device: &str) -> AppResult<SyncOpRecord> {
        let payload_json = match self {
            Self::Database => {
                serde_json::to_string(&super::row_to_db_meta(row).map_err(map_sql_err)?)?
            }
            Self::Field => serde_json::to_string(&super::row_to_field(row).map_err(map_sql_err)?)?,
            Self::View => serde_json::to_string(&super::row_to_view(row).map_err(map_sql_err)?)?,
            Self::Item => serde_json::to_string(&RowState {
                id: row.get(0).map_err(map_sql_err)?,
                database_id: row.get(1).map_err(map_sql_err)?,
                page_id: row.get(2).map_err(map_sql_err)?,
                order_key: row.get(3).map_err(map_sql_err)?,
                auto_id: row.get(4).map_err(map_sql_err)?,
                values_json: row.get(5).map_err(map_sql_err)?,
                cell_hlcs: row.get(6).map_err(map_sql_err)?,
                created_at: row.get(7).map_err(map_sql_err)?,
                updated_at: row.get(8).map_err(map_sql_err)?,
            })?,
        };
        let deleted: bool = row.get("is_deleted").map_err(map_sql_err)?;
        Ok(SyncOpRecord {
            op_id: new_id(),
            hlc: row.get("hlc").map_err(map_sql_err)?,
            device_id: device.to_string(),
            entity_type: self.kind().into(),
            entity_id: row.get(0).map_err(map_sql_err)?,
            op_type: if deleted { "delete" } else { "upsert" }.into(),
            base_hlc: None,
            payload_json,
            is_pushed: true,
            created_at: now_ms(),
        })
    }

    pub(crate) fn record(
        self,
        tx: &Transaction<'_>,
        id: &str,
        device: &str,
        base: Option<&str>,
    ) -> AppResult<()> {
        let mut stmt = tx
            .prepare_cached(&format!("{} WHERE id = ?1", self.select()))
            .map_err(map_sql_err)?;
        let mut rows = stmt.query([id]).map_err(map_sql_err)?;
        let row = rows
            .next()
            .map_err(map_sql_err)?
            .ok_or_else(|| AppError::NotFound(format!("missing {} {id}", self.kind())))?;
        enqueue(tx, &self.encode(row, device)?, base)
    }
}

fn enqueue(tx: &Transaction<'_>, op: &SyncOpRecord, base: Option<&str>) -> AppResult<()> {
    insert_sync_op(
        tx,
        &op.hlc,
        &op.device_id,
        &op.entity_type,
        &op.entity_id,
        &op.op_type,
        base,
        &op.payload_json,
        op.created_at,
    )?;
    Ok(())
}

fn visit(
    conn: &Connection,
    device: &str,
    mut consume: impl FnMut(SyncOpRecord) -> AppResult<()>,
) -> AppResult<()> {
    for part in [Part::Database, Part::Field, Part::View, Part::Item] {
        let mut stmt = conn.prepare(part.select()).map_err(map_sql_err)?;
        let mut rows = stmt.query([]).map_err(map_sql_err)?;
        while let Some(row) = rows.next().map_err(map_sql_err)? {
            consume(part.encode(row, device)?)?;
        }
    }
    Ok(())
}

/// Append after pages to respect parent and row-page foreign keys.
pub fn collect_database_snapshot(
    conn: &Connection,
    device: &str,
    out: &mut Vec<SyncOpRecord>,
) -> AppResult<()> {
    visit(conn, device, |op| {
        out.push(op);
        Ok(())
    })
}

/// v1 never journaled these records, including their page nodes. Backfill once,
/// in the same transaction as the schema bump, retaining the original versions.
pub(crate) fn migrate(tx: &Transaction<'_>) -> AppResult<()> {
    tx.execute_batch("
        ALTER TABLE database_fields ADD COLUMN hlc TEXT NOT NULL DEFAULT '';
        ALTER TABLE database_views ADD COLUMN hlc TEXT NOT NULL DEFAULT '';
        ALTER TABLE database_rows ADD COLUMN cell_hlcs TEXT NOT NULL DEFAULT '{}';
        UPDATE databases SET is_deleted = 1
            WHERE page_id IN (SELECT id FROM pages WHERE is_deleted=1);
        UPDATE database_rows SET is_deleted = 1
            WHERE page_id IN (SELECT id FROM pages WHERE is_deleted=1);
        UPDATE database_fields SET hlc = (SELECT hlc FROM databases WHERE id = database_id);
        UPDATE database_views SET hlc = (SELECT hlc FROM databases WHERE id = database_id);
        UPDATE database_rows SET cell_hlcs = (
            SELECT json_group_object(key, database_rows.hlc) FROM json_each(database_rows.values_json)
        ) WHERE json_valid(values_json);
    ").map_err(map_sql_err)?;
    let mut stmt = tx
        .prepare(
            "
        SELECT page_id FROM databases WHERE page_id IS NOT NULL
        UNION SELECT page_id FROM database_rows
    ",
        )
        .map_err(map_sql_err)?;
    let ids = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(map_sql_err)?;
    for id in ids {
        let id = id.map_err(map_sql_err)?;
        // An old full-page table may already have been purged.
        match load_page_meta_in_conn(tx, &id) {
            Ok(page) => {
                insert_sync_op(
                    tx,
                    &page.hlc,
                    "legacy",
                    "page",
                    &id,
                    "upsert",
                    None,
                    &serde_json::to_string(&page)?,
                    page.updated_at,
                )?;
            }
            Err(AppError::NotFound(_)) => continue,
            Err(err) => return Err(err),
        }
    }
    visit(tx, "legacy", |op| enqueue(tx, &op, None))
}

pub(crate) fn apply(tx: &Transaction<'_>, op: &SyncOpRecord) -> AppResult<ApplyRemoteOpOutcome> {
    let deleted = match op.op_type.as_str() {
        "delete" => true,
        "upsert" => false,
        _ => return Err(AppError::InvalidInput("invalid database operation".into())),
    };
    let validate_id = |id: &str| {
        if id == op.entity_id {
            Ok(())
        } else {
            Err(AppError::InvalidInput("database entity id mismatch".into()))
        }
    };
    let (changed, page_id) = match op.entity_type.as_str() {
        "database" => {
            let d: DatabaseMeta = serde_json::from_str(&op.payload_json)?;
            validate_id(&d.id)?;
            let n = tx.execute(
                "INSERT INTO databases (id,page_id,title,icon,description,is_inline,auto_id_prefix,
                    next_auto_id,created_at,updated_at,hlc,is_deleted)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
                 ON CONFLICT(id) DO UPDATE SET
                    title=excluded.title, icon=excluded.icon, description=excluded.description,
                    auto_id_prefix=excluded.auto_id_prefix,
                    next_auto_id=max(next_auto_id,excluded.next_auto_id),
                    updated_at=max(updated_at,excluded.updated_at),
                    hlc=excluded.hlc, is_deleted=excluded.is_deleted
                 WHERE excluded.hlc > databases.hlc",
                params![d.id,d.page_id,d.title,d.icon,d.description,d.is_inline,d.auto_id_prefix,
                    d.next_auto_id,d.created_at,d.updated_at,op.hlc,deleted],
            ).map_err(map_sql_err)?;
            (n, d.page_id)
        }
        "database_field" => {
            let f: DatabaseFieldDef = serde_json::from_str(&op.payload_json)?;
            validate_id(&f.id)?;
            if f.is_primary && deleted {
                return Err(AppError::InvalidInput(
                    "cannot delete primary database field".into(),
                ));
            }
            let n = tx.execute(
                "INSERT INTO database_fields (id,database_id,name,field_type,order_key,options_json,
                    width,is_visible,is_primary,hlc,is_deleted)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                 ON CONFLICT(id) DO UPDATE SET
                    name=excluded.name, field_type=excluded.field_type, order_key=excluded.order_key,
                    options_json=excluded.options_json, width=excluded.width, is_visible=excluded.is_visible,
                    hlc=excluded.hlc, is_deleted=excluded.is_deleted
                 WHERE excluded.hlc > database_fields.hlc AND excluded.database_id=database_fields.database_id",
                params![f.id,f.database_id,f.name,f.field_type.as_str(),f.order_key,f.options_json,
                    f.width,f.is_visible,f.is_primary,op.hlc,deleted],
            ).map_err(map_sql_err)?;
            (n, None)
        }
        "database_view" => {
            let v: DatabaseViewDef = serde_json::from_str(&op.payload_json)?;
            validate_id(&v.id)?;
            let n = tx.execute(
                "INSERT INTO database_views (id,database_id,name,view_type,order_key,config_json,hlc,is_deleted)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(id) DO UPDATE SET
                    name=excluded.name, view_type=excluded.view_type, order_key=excluded.order_key,
                    config_json=excluded.config_json, hlc=excluded.hlc, is_deleted=excluded.is_deleted
                 WHERE excluded.hlc > database_views.hlc AND excluded.database_id=database_views.database_id",
                params![v.id,v.database_id,v.name,v.view_type.as_str(),v.order_key,v.config_json,op.hlc,deleted],
            ).map_err(map_sql_err)?;
            (n, None)
        }
        "database_row" => {
            let mut row: RowState = serde_json::from_str(&op.payload_json)?;
            validate_id(&row.id)?;
            let n = apply_row(tx, &mut row, &op.hlc, deleted)?;
            (n, Some(row.page_id))
        }
        _ => {
            return Err(AppError::InvalidInput(
                "invalid database sync entity".into(),
            ))
        }
    };
    Ok(ApplyRemoteOpOutcome {
        applied: changed != 0,
        conflict: None,
        affected_page_id: page_id,
    })
}

fn apply_row(
    tx: &Transaction<'_>,
    row: &mut RowState,
    hlc: &str,
    deleted: bool,
) -> AppResult<usize> {
    let local = tx
        .query_row(
            "SELECT database_id,page_id,hlc,values_json,cell_hlcs FROM database_rows WHERE id=?1",
            [&row.id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()
        .map_err(map_sql_err)?;
    if let Some((db_id, page_id, local_hlc, values, clocks)) = local {
        if db_id != row.database_id || page_id != row.page_id {
            return Err(AppError::InvalidInput(
                "database row parent mismatch".into(),
            ));
        }
        // Order, deletion status and timestamps follow the newest row operation.
        // Cells are independent registers, including removals, so an older row
        // can still contribute a newer value for a particular column.
        match super::versions::merge(&clocks, &values, &row.cell_hlcs, &row.values_json)? {
            Some((merged_clocks, merged_values)) => {
                row.cell_hlcs = merged_clocks;
                row.values_json = merged_values;
            }
            None if local_hlc.as_str() >= hlc => return Ok(0),
            None => {
                row.cell_hlcs = clocks;
                row.values_json = values;
            }
        }
        if local_hlc.as_str() >= hlc {
            return tx
                .execute(
                    "UPDATE database_rows SET values_json=?2, cell_hlcs=?3 WHERE id=?1",
                    params![row.id, row.values_json, row.cell_hlcs],
                )
                .map_err(map_sql_err);
        }
    }

    let n = tx
        .execute(
            "INSERT INTO database_rows (id,database_id,page_id,order_key,auto_id,values_json,
            cell_hlcs,created_at,updated_at,hlc,is_deleted)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
         ON CONFLICT(id) DO UPDATE SET
            order_key=excluded.order_key, values_json=excluded.values_json,
            cell_hlcs=excluded.cell_hlcs, updated_at=excluded.updated_at,
            hlc=excluded.hlc, is_deleted=excluded.is_deleted",
            params![
                row.id,
                row.database_id,
                row.page_id,
                row.order_key,
                row.auto_id,
                row.values_json,
                row.cell_hlcs,
                row.created_at,
                row.updated_at,
                hlc,
                deleted
            ],
        )
        .map_err(map_sql_err)?;
    advance_counter(tx, &row.database_id, row.auto_id, row.created_at)?;
    Ok(n)
}
