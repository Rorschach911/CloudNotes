use rusqlite::{params, OptionalExtension};

use cn_core::{new_id, now_ms, AppError, AppResult, HlcClock, TagItem};

use crate::db::{insert_sync_op, map_sql_err, VaultDb};
use crate::pages::load_page_meta_in_conn;

impl VaultDb {
    /// List all tags ordered alphabetically by name.
    pub fn list_tags(&self) -> AppResult<Vec<TagItem>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT id, name, color, created_at FROM tags ORDER BY name ASC")
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(TagItem {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        color: r.get(2)?,
                        created_at: r.get(3)?,
                    })
                })
                .map_err(map_sql_err)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(map_sql_err)?);
            }
            Ok(out)
        })
    }

    /// Create or update a tag (by `id`, or matching existing `name` if `id` is `None`).
    pub fn upsert_tag(
        &self,
        id: Option<&str>,
        name: &str,
        color: &str,
        hlc_clock: &HlcClock,
    ) -> AppResult<TagItem> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput("tag name cannot be empty".into()));
        }
        let color = if color.trim().is_empty() {
            "gray"
        } else {
            color.trim()
        };

        self.with_tx(|tx| {
            let now = now_ms();
            let hlc = hlc_clock.tick();

            let existing: Option<(String, i64, String)> = match id {
                Some(tid) => tx
                    .query_row(
                        "SELECT id, created_at, hlc FROM tags WHERE id = ?1",
                        params![tid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .map_err(map_sql_err)?,
                None => tx
                    .query_row(
                        "SELECT id, created_at, hlc FROM tags WHERE name = ?1",
                        params![trimmed],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .map_err(map_sql_err)?,
            };

            let (tag_id, created_at, base_hlc) = match existing {
                Some((eid, ec, ehlc)) => (eid, ec, Some(ehlc)),
                None => (id.map(|s| s.to_string()).unwrap_or_else(new_id), now, None),
            };

            tx.execute(
                r#"
                INSERT INTO tags (id, name, color, created_at, hlc)
                VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    color = excluded.color,
                    hlc = excluded.hlc
                "#,
                params![tag_id, trimmed, color, created_at, hlc],
            )
            .map_err(map_sql_err)?;

            let item = TagItem {
                id: tag_id.clone(),
                name: trimmed.to_string(),
                color: color.to_string(),
                created_at,
            };

            let payload = serde_json::json!({
                "id": item.id,
                "name": item.name,
                "color": item.color,
                "created_at": item.created_at,
                "hlc": hlc,
            });
            insert_sync_op(
                tx,
                &hlc,
                hlc_clock.device_id(),
                "tag",
                &tag_id,
                "upsert",
                base_hlc.as_deref(),
                &payload.to_string(),
                now,
            )?;

            Ok(item)
        })
    }

    /// Delete a tag and its associations from `page_tags`.
    pub fn delete_tag(&self, tag_id: &str, hlc_clock: &HlcClock) -> AppResult<()> {
        self.with_tx(|tx| {
            let base_hlc: Option<String> = tx
                .query_row("SELECT hlc FROM tags WHERE id = ?1", params![tag_id], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(map_sql_err)?;

            let Some(base_hlc) = base_hlc else {
                return Err(AppError::NotFound(format!("tag '{tag_id}' not found")));
            };

            let now = now_ms();
            let hlc = hlc_clock.tick();

            tx.execute("DELETE FROM page_tags WHERE tag_id = ?1", params![tag_id])
                .map_err(map_sql_err)?;
            tx.execute("DELETE FROM tags WHERE id = ?1", params![tag_id])
                .map_err(map_sql_err)?;

            let tombstone = serde_json::json!({
                "id": tag_id,
                "is_deleted": true,
                "hlc": hlc,
            });
            insert_sync_op(
                tx,
                &hlc,
                hlc_clock.device_id(),
                "tag",
                tag_id,
                "delete",
                Some(&base_hlc),
                &tombstone.to_string(),
                now,
            )?;

            Ok(())
        })
    }

    /// Replace the tag set assigned to a page.
    pub fn set_page_tags(
        &self,
        page_id: &str,
        tag_ids: &[String],
        hlc_clock: &HlcClock,
    ) -> AppResult<Vec<TagItem>> {
        self.with_tx(|tx| {
            let _ = load_page_meta_in_conn(tx, page_id)?;
            let now = now_ms();

            tx.execute("DELETE FROM page_tags WHERE page_id = ?1", params![page_id])
                .map_err(map_sql_err)?;

            for tid in tag_ids {
                tx.execute(
                    "INSERT OR IGNORE INTO page_tags (page_id, tag_id, created_at) VALUES (?1, ?2, ?3)",
                    params![page_id, tid, now],
                )
                .map_err(map_sql_err)?;
            }

            let hlc = hlc_clock.tick();
            let payload = serde_json::json!({
                "page_id": page_id,
                "tag_ids": tag_ids,
                "updated_at": now,
                "hlc": hlc,
            });
            insert_sync_op(
                tx,
                &hlc,
                hlc_clock.device_id(),
                "kv",
                &format!("page_tags:{page_id}"),
                "upsert",
                None,
                &payload.to_string(),
                now,
            )?;

            load_page_tags_in_conn(tx, page_id)
        })
    }

    /// Get all tags assigned to a page.
    pub fn get_page_tags(&self, page_id: &str) -> AppResult<Vec<TagItem>> {
        self.with_conn(|conn| load_page_tags_in_conn(conn, page_id))
    }
}

fn load_page_tags_in_conn(
    conn: &rusqlite::Connection,
    page_id: &str,
) -> AppResult<Vec<TagItem>> {
    let mut stmt = conn
        .prepare(
            r#"
            SELECT t.id, t.name, t.color, t.created_at
            FROM tags t
            INNER JOIN page_tags pt ON pt.tag_id = t.id
            WHERE pt.page_id = ?1
            ORDER BY t.name ASC
            "#,
        )
        .map_err(map_sql_err)?;
    let rows = stmt
        .query_map(params![page_id], |r| {
            Ok(TagItem {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
                created_at: r.get(3)?,
            })
        })
        .map_err(map_sql_err)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(map_sql_err)?);
    }
    Ok(out)
}
