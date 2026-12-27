use crate::{
    blocks::row_to_block_record, db::map_sql_err, generate_n_keys, pages::load_page_meta_in_conn,
    VaultDb,
};
use chrono::{Datelike, Duration, NaiveDate};
use cn_core::{
    new_id, now_ms, AppError, AppResult, BlockMutation, BuiltInTemplate, CreatePageInput, HlcClock,
    NodeType, PageMeta, WorkbenchPreferences, WorkspaceOverview,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

const RECENT: &str = "local.recent_pages.v1";
const PREFS: &str = "workbench.preferences.v1";

fn recent(conn: &Connection) -> AppResult<Vec<String>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value_json FROM workspace_kv WHERE key=?1",
            [RECENT],
            |row| row.get(0),
        )
        .optional()
        .map_err(map_sql_err)?;
    Ok(serde_json::from_str(raw.as_deref().unwrap_or("[]"))?)
}

impl VaultDb {
    /// Fetch tasks in one query. No full-document reads or plaintext cache.
    pub fn workspace_overview(&self) -> AppResult<WorkspaceOverview> {
        let preferences = self
            .get_kv(PREFS)?
            .map(|raw| serde_json::from_str(&raw))
            .transpose()?
            .unwrap_or_default();
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT b.id, b.page_id, b.parent_id, b.order_key, b.block_type,
                    b.props_json, b.content_json, b.plain_text, b.is_deleted,
                    b.created_at, b.updated_at, b.hlc
                 FROM blocks b JOIN pages p ON p.id=b.page_id
                 WHERE b.block_type='todo_item' AND b.is_deleted=0 AND p.is_deleted=0
                   AND p.is_template=0 AND p.is_node_locked=0
                 ORDER BY b.updated_at DESC, b.id",
                )
                .map_err(map_sql_err)?;
            let tasks = stmt
                .query_map([], row_to_block_record)
                .map_err(map_sql_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sql_err)?;
            Ok(WorkspaceOverview {
                tasks,
                recent: recent(conn)?,
                preferences,
            })
        })
    }

    /// Visits stay in this vault and are never appended to the sync log.
    pub fn record_page_visit(&self, page_id: &str, clock: &HlcClock) -> AppResult<()> {
        self.with_tx(|tx| {
            let page = load_page_meta_in_conn(tx, page_id)?;
            if page.is_deleted || page.is_node_locked {
                return Ok(());
            }
            let mut ids = recent(tx)?;
            if ids.first().is_some_and(|id| id == page_id) {
                return Ok(());
            }
            ids.retain(|id| id != page_id);
            ids.insert(0, page_id.to_owned());
            ids.truncate(20);
            tx.execute(
                "INSERT OR REPLACE INTO workspace_kv(key,value_json,updated_at,hlc)
                VALUES (?1,?2,?3,?4)",
                params![RECENT, serde_json::to_string(&ids)?, now_ms(), clock.tick()],
            )
            .map_err(map_sql_err)?;
            Ok(())
        })
    }

    pub fn update_workbench_preferences(
        &self,
        prefs: &WorkbenchPreferences,
        clock: &HlcClock,
    ) -> AppResult<()> {
        let mut used = std::collections::HashSet::new();
        for (action, key) in &prefs.shortcuts {
            if !matches!(
                action.as_str(),
                "todo" | "heading" | "duplicate" | "up" | "down"
            ) || key.len() != 1
                || !key.as_bytes()[0].is_ascii_uppercase()
                || !used.insert(key)
            {
                return Err(AppError::InvalidInput("快捷键无效或重复".into()));
            }
        }
        self.set_kv(PREFS, &serde_json::to_string(prefs)?, clock)?;
        Ok(())
    }

    /// Use the client's local date. Page, blocks and creation receipt commit
    /// together, even when multiple server sessions open the home screen.
    pub fn create_template_note(
        &self,
        template: BuiltInTemplate,
        local_date: &str,
        automatic: bool,
        clock: &HlcClock,
    ) -> AppResult<Option<PageMeta>> {
        let day = NaiveDate::parse_from_str(local_date, "%Y-%m-%d")
            .map_err(|_| AppError::InvalidInput("日期格式无效".into()))?;
        let monday = day
            .checked_sub_signed(Duration::days(day.weekday().num_days_from_monday() as i64))
            .ok_or_else(|| AppError::InvalidInput("日期超出范围".into()))?;
        let (title, icon, sections, period): (_, _, &[(&str, &str)], _) = match template {
            BuiltInTemplate::Daily => (
                format!("日记 {day}"),
                "📔",
                &[
                    ("今日计划", "todo_item"),
                    ("随手记", "paragraph"),
                    ("今天的收获", "paragraph"),
                ],
                Some(format!("daily.{day}")),
            ),
            BuiltInTemplate::Weekly => (
                format!("周报 · {monday}"),
                "📅",
                &[
                    ("本周进展", "paragraph"),
                    ("问题与思考", "paragraph"),
                    ("下周计划", "todo_item"),
                ],
                Some(format!("weekly.{monday}")),
            ),
            BuiltInTemplate::Meeting => (
                "会议纪要".into(),
                "💬",
                &[
                    ("参会人", "paragraph"),
                    ("议题与结论", "paragraph"),
                    ("跟进事项", "todo_item"),
                ],
                None,
            ),
            BuiltInTemplate::Project => (
                "项目计划".into(),
                "📐",
                &[
                    ("目标与验收条件", "paragraph"),
                    ("关键节点", "todo_item"),
                    ("风险与应对", "paragraph"),
                ],
                None,
            ),
        };
        self.with_tx(|tx| {
            let key = period.map(|id| format!("local.template.{id}"));
            if let Some(ref key) = key {
                let stored: Option<String> = tx
                    .query_row(
                        "SELECT value_json FROM workspace_kv WHERE key=?1",
                        [key],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(map_sql_err)?;
                if let Some(raw) = stored {
                    let id: String = serde_json::from_str(&raw)?;
                    match load_page_meta_in_conn(tx, &id) {
                        Ok(page) if !page.is_deleted => return Ok(Some(page)),
                        Ok(_) | Err(AppError::NotFound(_)) if automatic => return Ok(None),
                        Ok(_) | Err(AppError::NotFound(_)) => (),
                        Err(err) => return Err(err),
                    }
                }
                // An existing synced note may predate this device's receipt.
                let existing: Option<String> = tx.query_row(
                    "SELECT id FROM pages WHERE title=?1 AND node_type='document' AND is_deleted=0
                        AND is_template=0 AND is_node_locked=0 ORDER BY created_at LIMIT 1",
                    [&title], |row| row.get(0),
                ).optional().map_err(map_sql_err)?;
                if let Some(id) = existing {
                    return Ok(Some(load_page_meta_in_conn(tx, &id)?));
                }
            }
            let page = Self::create_page_in_tx(
                tx,
                &CreatePageInput {
                    workspace_id: self.workspace_id().into(),
                    parent_id: None,
                    after_page_id: None,
                    title,
                    icon: Some(icon.into()),
                    node_type: NodeType::Document,
                    template_id: None,
                    is_template: None,
                },
                clock,
            )?;
            let blocks = sections
                .iter()
                .flat_map(|&(label, kind)| [("heading", label), (kind, "")])
                .zip(generate_n_keys(sections.len() * 2, clock.device_id()))
                .map(|((kind, text), order_key)| BlockMutation::UpsertBlock {
                    id: new_id(),
                    parent_id: None,
                    order_key,
                    block_type: kind.into(),
                    props_json: match kind {
                        "heading" => json!({"level":2}),
                        "todo_item" => json!({"checked":false}),
                        _ => json!({}),
                    }
                    .to_string(),
                    content_json: if text.is_empty() {
                        "[]".into()
                    } else {
                        json!([{"type":"text", "text":text}]).to_string()
                    },
                    plain_text: text.into(),
                })
                .collect::<Vec<_>>();
            Self::apply_block_mutations_in_tx(tx, &page.id, &blocks, clock)?;
            if let Some(key) = key {
                tx.execute(
                    "INSERT OR REPLACE INTO workspace_kv(key,value_json,updated_at,hlc)
                    VALUES (?1,?2,?3,?4)",
                    params![
                        key,
                        serde_json::to_string(&page.id)?,
                        now_ms(),
                        clock.tick()
                    ],
                )
                .map_err(map_sql_err)?;
            }
            Ok(Some(page))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_notes_are_idempotent_and_respect_trash() {
        let dir = tempfile::tempdir().unwrap();
        let db = VaultDb::open(dir.path().join("vault.db"), "ws", &[3; 32]).unwrap();
        let clock = HlcClock::new("workbench-test");
        let weekly = |date| {
            db.create_template_note(BuiltInTemplate::Weekly, date, true, &clock)
                .unwrap()
        };
        let first = weekly("2026-12-21").unwrap();
        assert_eq!(weekly("2026-12-27").unwrap().id, first.id);
        let next = weekly("2026-12-28").unwrap();
        assert_ne!(next.id, first.id);
        assert_eq!(db.get_page_blocks(&first.id).unwrap().blocks.len(), 6);
        for id in [&first.id, &next.id, &first.id] {
            db.record_page_visit(id, &clock).unwrap();
        }
        let summary = db.workspace_overview().unwrap();
        assert_eq!(summary.recent, vec![first.id.clone(), next.id.clone()]);
        assert_eq!(summary.tasks.len(), 2);
        db.trash_page(&first.id, &clock).unwrap();
        assert!(weekly("2026-12-21").is_none());
        assert_eq!(db.workspace_overview().unwrap().tasks.len(), 1);
        let mut prefs = WorkbenchPreferences {
            daily: true,
            ..Default::default()
        };
        prefs.shortcuts.insert("todo".into(), "T".into());
        db.update_workbench_preferences(&prefs, &clock).unwrap();
        assert!(db.workspace_overview().unwrap().preferences.daily);
        prefs.shortcuts.insert("up".into(), "T".into());
        assert!(db.update_workbench_preferences(&prefs, &clock).is_err());
    }
}
