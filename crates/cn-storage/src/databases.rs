use cn_core::{
    new_id, now_ms, AppError, AppResult, CreateDatabaseFieldInput, CreateDatabaseInput,
    CreateDatabaseRowInput, CreateDatabaseViewInput, DatabaseFieldDef, DatabaseFieldType,
    DatabaseFullData, DatabaseMeta, DatabaseRowItem, DatabaseViewDef, DatabaseViewType, HlcClock,
    NodeType, PageProps, RowDatabaseContext, UpdateDatabaseFieldInput, UpdateDatabaseInput,
    UpdateDatabaseRowInput, UpdateDatabaseViewInput,
};
use cn_search::{delete_fts_entry, upsert_fts_entry};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::json;

use crate::db::{map_sql_err, VaultDb};
use crate::fractional::{generate_n_keys, key_between};

fn row_to_db_meta(row: &Row<'_>) -> rusqlite::Result<DatabaseMeta> {
    Ok(DatabaseMeta {
        id: row.get(0)?,
        page_id: row.get(1)?,
        title: row.get(2)?,
        icon: row.get(3)?,
        description: row.get(4)?,
        is_inline: row.get::<_, i64>(5)? != 0,
        auto_id_prefix: row.get(6)?,
        next_auto_id: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        hlc: row.get(10)?,
    })
}

fn row_to_field(row: &Row<'_>) -> rusqlite::Result<DatabaseFieldDef> {
    let ft: String = row.get(3)?;
    Ok(DatabaseFieldDef {
        id: row.get(0)?,
        database_id: row.get(1)?,
        name: row.get(2)?,
        field_type: DatabaseFieldType::from_db(&ft),
        order_key: row.get(4)?,
        options_json: row.get(5)?,
        width: row.get(6)?,
        is_visible: row.get::<_, i64>(7)? != 0,
        is_primary: row.get::<_, i64>(8)? != 0,
    })
}

fn row_to_view(row: &Row<'_>) -> rusqlite::Result<DatabaseViewDef> {
    let vt: String = row.get(3)?;
    Ok(DatabaseViewDef {
        id: row.get(0)?,
        database_id: row.get(1)?,
        name: row.get(2)?,
        view_type: DatabaseViewType::from_db(&vt),
        order_key: row.get(4)?,
        config_json: row.get(5)?,
    })
}

fn row_to_item(row: &Row<'_>) -> rusqlite::Result<DatabaseRowItem> {
    Ok(DatabaseRowItem {
        id: row.get(0)?,
        database_id: row.get(1)?,
        page_id: row.get(2)?,
        order_key: row.get(3)?,
        auto_id: row.get(4)?,
        title: row.get(5)?,
        icon: row.get(6)?,
        cover_json: row.get(7)?,
        values_json: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        hlc: row.get(11)?,
    })
}

impl VaultDb {
    pub fn list_databases(&self) -> AppResult<Vec<DatabaseMeta>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT id, page_id, title, icon, description, is_inline,
                           auto_id_prefix, next_auto_id, created_at, updated_at, hlc
                    FROM databases
                    WHERE is_deleted = 0
                    ORDER BY updated_at DESC
                    "#,
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map([], row_to_db_meta)
                .map_err(map_sql_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sql_err)?;
            Ok(rows)
        })
    }

    pub fn get_database_by_page_id(&self, page_id: &str) -> AppResult<Option<DatabaseFullData>> {
        let db_id: Option<String> = self.with_conn(|conn| {
            conn.query_row(
                "SELECT id FROM databases WHERE page_id = ?1 AND is_deleted = 0 LIMIT 1",
                params![page_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sql_err)
        })?;
        match db_id {
            Some(id) => Ok(Some(self.get_database(&id)?)),
            None => Ok(None),
        }
    }

    pub fn get_database(&self, database_id: &str) -> AppResult<DatabaseFullData> {
        self.with_conn(|conn| {
            let database = conn
                .query_row(
                    r#"
                    SELECT id, page_id, title, icon, description, is_inline,
                           auto_id_prefix, next_auto_id, created_at, updated_at, hlc
                    FROM databases
                    WHERE id = ?1 AND is_deleted = 0
                    "#,
                    params![database_id],
                    row_to_db_meta,
                )
                .optional()
                .map_err(map_sql_err)?
                .ok_or_else(|| AppError::NotFound(format!("database '{database_id}' not found")))?;

            let mut f_stmt = conn
                .prepare(
                    r#"
                    SELECT id, database_id, name, field_type, order_key, options_json, width, is_visible, is_primary
                    FROM database_fields
                    WHERE database_id = ?1 AND is_deleted = 0
                    ORDER BY order_key ASC
                    "#,
                )
                .map_err(map_sql_err)?;
            let fields = f_stmt
                .query_map(params![database_id], row_to_field)
                .map_err(map_sql_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sql_err)?;

            let mut v_stmt = conn
                .prepare(
                    r#"
                    SELECT id, database_id, name, view_type, order_key, config_json
                    FROM database_views
                    WHERE database_id = ?1 AND is_deleted = 0
                    ORDER BY order_key ASC
                    "#,
                )
                .map_err(map_sql_err)?;
            let views = v_stmt
                .query_map(params![database_id], row_to_view)
                .map_err(map_sql_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sql_err)?;

            let mut r_stmt = conn
                .prepare(
                    r#"
                    SELECT r.id, r.database_id, r.page_id, r.order_key, r.auto_id,
                           p.title, p.icon, p.cover_json, r.values_json,
                           r.created_at, r.updated_at, r.hlc
                    FROM database_rows r
                    JOIN pages p ON p.id = r.page_id
                    WHERE r.database_id = ?1 AND r.is_deleted = 0 AND p.is_deleted = 0
                    ORDER BY r.order_key ASC
                    "#,
                )
                .map_err(map_sql_err)?;
            let rows = r_stmt
                .query_map(params![database_id], row_to_item)
                .map_err(map_sql_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sql_err)?;

            Ok(DatabaseFullData {
                database,
                fields,
                views,
                rows,
            })
        })
    }

    /// Look up whether a page is a row inside a multi-view database (for Row Properties Header in DocumentView).
    pub fn get_row_database_context(&self, page_id: &str) -> AppResult<Option<RowDatabaseContext>> {
        let pair: Option<(String, String)> = self.with_conn(|conn| {
            conn.query_row(
                r#"
                SELECT r.id, r.database_id
                FROM database_rows r
                JOIN databases d ON d.id = r.database_id
                WHERE r.page_id = ?1 AND r.is_deleted = 0 AND d.is_deleted = 0
                LIMIT 1
                "#,
                params![page_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_sql_err)
        })?;

        let Some((row_id, database_id)) = pair else {
            return Ok(None);
        };
        let full = self.get_database(&database_id)?;
        let Some(row) = full.rows.into_iter().find(|r| r.id == row_id) else {
            return Ok(None);
        };
        Ok(Some(RowDatabaseContext {
            database: full.database,
            fields: full.fields,
            row,
        }))
    }

    /// Create a full-page or inline multi-view database with sensible starter fields, views, and sample rows.
    pub fn create_database(
        &self,
        input: &CreateDatabaseInput,
        hlc_clock: &HlcClock,
    ) -> AppResult<DatabaseFullData> {
        let db_id = new_id();
        let now = now_ms();
        let hlc = hlc_clock.tick();
        let device_id = hlc_clock.device_id();

        let title = if input.title.trim().is_empty() {
            "未命名多维表".to_string()
        } else {
            input.title.trim().to_string()
        };
        let icon = input.icon.clone().or_else(|| Some("🗂️".to_string()));
        let description = input.description.clone().unwrap_or_default();
        let auto_id_prefix = input
            .auto_id_prefix
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("REC-")
            .to_string();

        self.with_tx(|tx| {
            // For full-page databases without an explicit page_id, create the backing `database` page node in the sidebar tree.
            let hosting_page_id = if !input.is_inline && input.page_id.is_none() {
                let page_id = new_id();
                let last_order: Option<String> = tx
                    .query_row(
                        "SELECT order_key FROM pages WHERE parent_id IS ?1 AND is_deleted = 0 ORDER BY order_key DESC LIMIT 1",
                        params![input.parent_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(map_sql_err)?;
                let order_key = key_between(last_order.as_deref(), None, device_id);
                let props_json = serde_json::to_string(&PageProps::default())?;
                tx.execute(
                    r#"
                    INSERT INTO pages (
                        id, parent_id, order_key, node_type, title, icon, cover_json,
                        page_props_json, is_favorite, is_template, is_node_locked,
                        node_lock_meta_json, is_deleted, deleted_at, created_at, updated_at, hlc
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, 0, 0, 0, NULL, 0, NULL, ?8, ?9, ?10)
                    "#,
                    params![
                        page_id,
                        input.parent_id,
                        order_key,
                        NodeType::Database.as_str(),
                        title,
                        icon,
                        props_json,
                        now,
                        now,
                        hlc
                    ],
                )
                .map_err(map_sql_err)?;
                upsert_fts_entry(tx, &page_id, &page_id, "page_title", &title)?;
                Some(page_id)
            } else {
                input.page_id.clone()
            };

            tx.execute(
                r#"
                INSERT INTO databases (
                    id, page_id, title, icon, description, is_inline,
                    auto_id_prefix, next_auto_id, is_deleted, created_at, updated_at, hlc
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, 0, ?8, ?9, ?10)
                "#,
                params![
                    db_id,
                    hosting_page_id,
                    title,
                    icon,
                    description,
                    if input.is_inline { 1 } else { 0 },
                    auto_id_prefix,
                    now,
                    now,
                    hlc
                ],
            )
            .map_err(map_sql_err)?;

            // Seed starter fields: Title, Status (Select), Priority (Select), Tags (MultiSelect), Due Date (Date), Done (Checkbox), Amount (Number)
            let field_keys = generate_n_keys(7, device_id);
            let f_title_id = new_id();
            let f_status_id = new_id();
            let f_priority_id = new_id();
            let f_tags_id = new_id();
            let f_date_id = new_id();
            let f_done_id = new_id();
            let f_num_id = new_id();

            let status_opts = json!({
                "choices": [
                    { "id": "todo", "label": "待办", "color": "gray" },
                    { "id": "doing", "label": "进行中", "color": "blue" },
                    { "id": "done", "label": "已完成", "color": "green" }
                ]
            })
            .to_string();
            let priority_opts = json!({
                "choices": [
                    { "id": "high", "label": "高优先级", "color": "red" },
                    { "id": "medium", "label": "中优先级", "color": "yellow" },
                    { "id": "low", "label": "低优先级", "color": "teal" }
                ]
            })
            .to_string();
            let tag_opts = json!({
                "choices": [
                    { "id": "work", "label": "工作", "color": "blue" },
                    { "id": "personal", "label": "个人", "color": "purple" },
                    { "id": "idea", "label": "灵感", "color": "orange" }
                ]
            })
            .to_string();
            let num_opts = json!({ "format": "plain" }).to_string();

            let starter_fields: Vec<(&str, &str, DatabaseFieldType, &str, &str, i32, bool)> = vec![
                (&f_title_id, "名称", DatabaseFieldType::Title, &field_keys[0], "{}", 240, true),
                (&f_status_id, "状态", DatabaseFieldType::Select, &field_keys[1], &status_opts, 130, false),
                (&f_priority_id, "优先级", DatabaseFieldType::Select, &field_keys[2], &priority_opts, 120, false),
                (&f_tags_id, "标签", DatabaseFieldType::MultiSelect, &field_keys[3], &tag_opts, 170, false),
                (&f_date_id, "日期", DatabaseFieldType::Date, &field_keys[4], "{}", 140, false),
                (&f_done_id, "完成", DatabaseFieldType::Checkbox, &field_keys[5], "{}", 80, false),
                (&f_num_id, "数值", DatabaseFieldType::Number, &field_keys[6], &num_opts, 110, false),
            ];

            for (fid, name, ftype, okey, opts, width, is_primary) in starter_fields {
                tx.execute(
                    r#"
                    INSERT INTO database_fields (
                        id, database_id, name, field_type, order_key, options_json, width, is_visible, is_primary, is_deleted
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, 0)
                    "#,
                    params![
                        fid,
                        db_id,
                        name,
                        ftype.as_str(),
                        okey,
                        opts,
                        width,
                        if is_primary { 1 } else { 0 }
                    ],
                )
                .map_err(map_sql_err)?;
            }

            // Seed 4 starter views: Table, Board (grouped by Status), Calendar (by Date), Gallery
            let view_keys = generate_n_keys(4, device_id);
            let starter_views = vec![
                ("表格视图", DatabaseViewType::Table, &view_keys[0], json!({ "filters": [], "sorts": [], "aggregations": {} }).to_string()),
                ("看板视图", DatabaseViewType::Board, &view_keys[1], json!({ "groupByFieldId": f_status_id, "filters": [], "sorts": [] }).to_string()),
                ("日历视图", DatabaseViewType::Calendar, &view_keys[2], json!({ "dateFieldId": f_date_id, "filters": [], "sorts": [] }).to_string()),
                ("画廊视图", DatabaseViewType::Gallery, &view_keys[3], json!({ "cardSize": "medium", "filters": [], "sorts": [] }).to_string()),
            ];
            for (vname, vtype, vkey, vcfg) in starter_views {
                tx.execute(
                    r#"
                    INSERT INTO database_views (id, database_id, name, view_type, order_key, config_json, is_deleted)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)
                    "#,
                    params![new_id(), db_id, vname, vtype.as_str(), vkey, vcfg],
                )
                .map_err(map_sql_err)?;
            }

            // Seed 2 helpful sample rows (each backed by a real document page!)
            let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
            let row_keys = generate_n_keys(2, device_id);
            let sample_rows = vec![
                (
                    "🚀 规划本周核心目标",
                    "🚀",
                    json!({
                        &f_status_id: "doing",
                        &f_priority_id: "high",
                        &f_tags_id: ["work"],
                        &f_date_id: today,
                        &f_done_id: false,
                        &f_num_id: 100
                    })
                    .to_string(),
                ),
                (
                    "📚 整理加密知识库资料",
                    "📚",
                    json!({
                        &f_status_id: "todo",
                        &f_priority_id: "medium",
                        &f_tags_id: ["personal", "idea"],
                        &f_date_id: today,
                        &f_done_id: false,
                        &f_num_id: 60
                    })
                    .to_string(),
                ),
            ];

            let mut next_auto = 1i64;
            for (idx, (rtitle, ricon, rvals)) in sample_rows.into_iter().enumerate() {
                let row_page_id = new_id();
                let row_id = new_id();
                let r_hlc = hlc_clock.tick();
                let props_json = serde_json::to_string(&PageProps::default())?;
                tx.execute(
                    r#"
                    INSERT INTO pages (
                        id, parent_id, order_key, node_type, title, icon, cover_json,
                        page_props_json, is_favorite, is_template, is_node_locked,
                        node_lock_meta_json, is_deleted, deleted_at, created_at, updated_at, hlc
                    ) VALUES (?1, ?2, ?3, 'document', ?4, ?5, NULL, ?6, 0, 0, 0, NULL, 0, NULL, ?7, ?8, ?9)
                    "#,
                    params![
                        row_page_id,
                        hosting_page_id,
                        row_keys[idx],
                        rtitle,
                        ricon,
                        props_json,
                        now,
                        now,
                        r_hlc
                    ],
                )
                .map_err(map_sql_err)?;
                upsert_fts_entry(tx, &row_page_id, &row_page_id, "page_title", rtitle)?;

                tx.execute(
                    r#"
                    INSERT INTO database_rows (
                        id, database_id, page_id, order_key, auto_id, values_json,
                        is_deleted, created_at, updated_at, hlc
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8, ?9)
                    "#,
                    params![
                        row_id,
                        db_id,
                        row_page_id,
                        row_keys[idx],
                        next_auto,
                        rvals,
                        now,
                        now,
                        r_hlc
                    ],
                )
                .map_err(map_sql_err)?;
                next_auto += 1;
            }

            tx.execute(
                "UPDATE databases SET next_auto_id = ?1 WHERE id = ?2",
                params![next_auto, db_id],
            )
            .map_err(map_sql_err)?;

            Ok(())
        })?;

        self.get_database(&db_id)
    }

    pub fn update_database(
        &self,
        input: &UpdateDatabaseInput,
        hlc_clock: &HlcClock,
    ) -> AppResult<DatabaseMeta> {
        let now = now_ms();
        let hlc = hlc_clock.tick();
        self.with_tx(|tx| {
            let current = tx
                .query_row(
                    "SELECT id, page_id, title, icon, description, is_inline, auto_id_prefix, next_auto_id, created_at, updated_at, hlc FROM databases WHERE id = ?1 AND is_deleted = 0",
                    params![input.database_id],
                    row_to_db_meta,
                )
                .optional()
                .map_err(map_sql_err)?
                .ok_or_else(|| AppError::NotFound(format!("database '{}' not found", input.database_id)))?;

            let next_title = input.title.clone().unwrap_or(current.title);
            let next_icon = match &input.icon {
                Some(opt) => opt.clone(),
                None => current.icon,
            };
            let next_desc = input.description.clone().unwrap_or(current.description);
            let next_prefix = input
                .auto_id_prefix
                .clone()
                .unwrap_or(current.auto_id_prefix);

            tx.execute(
                "UPDATE databases SET title = ?1, icon = ?2, description = ?3, auto_id_prefix = ?4, updated_at = ?5, hlc = ?6 WHERE id = ?7",
                params![next_title, next_icon, next_desc, next_prefix, now, hlc, input.database_id],
            )
            .map_err(map_sql_err)?;

            // Keep backing full-page node title/icon in sync
            if !current.is_inline {
                if let Some(ref pid) = current.page_id {
                    tx.execute(
                        "UPDATE pages SET title = ?1, icon = ?2, updated_at = ?3, hlc = ?4 WHERE id = ?5",
                        params![next_title, next_icon, now, hlc, pid],
                    )
                    .map_err(map_sql_err)?;
                    upsert_fts_entry(tx, pid, pid, "page_title", &next_title)?;
                }
            }

            Ok(DatabaseMeta {
                id: current.id,
                page_id: current.page_id,
                title: next_title,
                icon: next_icon,
                description: next_desc,
                is_inline: current.is_inline,
                auto_id_prefix: next_prefix,
                next_auto_id: current.next_auto_id,
                created_at: current.created_at,
                updated_at: now,
                hlc,
            })
        })
    }

    pub fn create_database_field(
        &self,
        input: &CreateDatabaseFieldInput,
        hlc_clock: &HlcClock,
    ) -> AppResult<DatabaseFieldDef> {
        let field_id = new_id();
        let name = if input.name.trim().is_empty() {
            "新属性".to_string()
        } else {
            input.name.trim().to_string()
        };
        let options_json = input
            .options_json
            .clone()
            .unwrap_or_else(|| "{}".to_string());
        let width = input.width.unwrap_or(160).clamp(80, 520);

        self.with_tx(|tx| {
            let last_key: Option<String> = tx
                .query_row(
                    "SELECT order_key FROM database_fields WHERE database_id = ?1 AND is_deleted = 0 ORDER BY order_key DESC LIMIT 1",
                    params![input.database_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sql_err)?;
            let order_key = key_between(last_key.as_deref(), None, hlc_clock.device_id());
            tx.execute(
                r#"
                INSERT INTO database_fields (
                    id, database_id, name, field_type, order_key, options_json, width, is_visible, is_primary, is_deleted
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, 0, 0)
                "#,
                params![
                    field_id,
                    input.database_id,
                    name,
                    input.field_type.as_str(),
                    order_key,
                    options_json,
                    width
                ],
            )
            .map_err(map_sql_err)?;
            Ok(DatabaseFieldDef {
                id: field_id,
                database_id: input.database_id.clone(),
                name,
                field_type: input.field_type,
                order_key,
                options_json,
                width,
                is_visible: true,
                is_primary: false,
            })
        })
    }

    pub fn update_database_field(
        &self,
        input: &UpdateDatabaseFieldInput,
    ) -> AppResult<DatabaseFieldDef> {
        self.with_tx(|tx| {
            let current = tx
                .query_row(
                    "SELECT id, database_id, name, field_type, order_key, options_json, width, is_visible, is_primary FROM database_fields WHERE id = ?1 AND database_id = ?2 AND is_deleted = 0",
                    params![input.field_id, input.database_id],
                    row_to_field,
                )
                .optional()
                .map_err(map_sql_err)?
                .ok_or_else(|| AppError::NotFound(format!("field '{}' not found", input.field_id)))?;

            let name = input.name.clone().unwrap_or(current.name);
            let field_type = if current.is_primary {
                DatabaseFieldType::Title
            } else {
                input.field_type.unwrap_or(current.field_type)
            };
            let order_key = input.order_key.clone().unwrap_or(current.order_key);
            let options_json = input.options_json.clone().unwrap_or(current.options_json);
            let width = input.width.unwrap_or(current.width).clamp(80, 520);
            let is_visible = if current.is_primary {
                true
            } else {
                input.is_visible.unwrap_or(current.is_visible)
            };

            tx.execute(
                "UPDATE database_fields SET name = ?1, field_type = ?2, order_key = ?3, options_json = ?4, width = ?5, is_visible = ?6 WHERE id = ?7",
                params![
                    name,
                    field_type.as_str(),
                    order_key,
                    options_json,
                    width,
                    if is_visible { 1 } else { 0 },
                    input.field_id
                ],
            )
            .map_err(map_sql_err)?;

            Ok(DatabaseFieldDef {
                id: current.id,
                database_id: current.database_id,
                name,
                field_type,
                order_key,
                options_json,
                width,
                is_visible,
                is_primary: current.is_primary,
            })
        })
    }

    pub fn delete_database_field(&self, database_id: &str, field_id: &str) -> AppResult<()> {
        self.with_tx(|tx| {
            let is_primary: Option<i64> = tx
                .query_row(
                    "SELECT is_primary FROM database_fields WHERE id = ?1 AND database_id = ?2 AND is_deleted = 0",
                    params![field_id, database_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sql_err)?;
            match is_primary {
                None => return Err(AppError::NotFound(format!("field '{field_id}' not found"))),
                Some(1) => {
                    return Err(AppError::InvalidInput(
                        "cannot delete primary title column".to_string(),
                    ))
                }
                _ => {}
            }
            tx.execute(
                "UPDATE database_fields SET is_deleted = 1 WHERE id = ?1",
                params![field_id],
            )
            .map_err(map_sql_err)?;
            Ok(())
        })
    }

    pub fn create_database_view(
        &self,
        input: &CreateDatabaseViewInput,
        hlc_clock: &HlcClock,
    ) -> AppResult<DatabaseViewDef> {
        let view_id = new_id();
        let name = if input.name.trim().is_empty() {
            "新视图".to_string()
        } else {
            input.name.trim().to_string()
        };
        let config_json = input
            .config_json
            .clone()
            .unwrap_or_else(|| "{}".to_string());

        self.with_tx(|tx| {
            let last_key: Option<String> = tx
                .query_row(
                    "SELECT order_key FROM database_views WHERE database_id = ?1 AND is_deleted = 0 ORDER BY order_key DESC LIMIT 1",
                    params![input.database_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sql_err)?;
            let order_key = key_between(last_key.as_deref(), None, hlc_clock.device_id());
            tx.execute(
                "INSERT INTO database_views (id, database_id, name, view_type, order_key, config_json, is_deleted) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
                params![
                    view_id,
                    input.database_id,
                    name,
                    input.view_type.as_str(),
                    order_key,
                    config_json
                ],
            )
            .map_err(map_sql_err)?;
            Ok(DatabaseViewDef {
                id: view_id,
                database_id: input.database_id.clone(),
                name,
                view_type: input.view_type,
                order_key,
                config_json,
            })
        })
    }

    pub fn update_database_view(
        &self,
        input: &UpdateDatabaseViewInput,
    ) -> AppResult<DatabaseViewDef> {
        self.with_tx(|tx| {
            let current = tx
                .query_row(
                    "SELECT id, database_id, name, view_type, order_key, config_json FROM database_views WHERE id = ?1 AND database_id = ?2 AND is_deleted = 0",
                    params![input.view_id, input.database_id],
                    row_to_view,
                )
                .optional()
                .map_err(map_sql_err)?
                .ok_or_else(|| AppError::NotFound(format!("view '{}' not found", input.view_id)))?;

            let name = input.name.clone().unwrap_or(current.name);
            let view_type = input.view_type.unwrap_or(current.view_type);
            let order_key = input.order_key.clone().unwrap_or(current.order_key);
            let config_json = input.config_json.clone().unwrap_or(current.config_json);

            tx.execute(
                "UPDATE database_views SET name = ?1, view_type = ?2, order_key = ?3, config_json = ?4 WHERE id = ?5",
                params![name, view_type.as_str(), order_key, config_json, input.view_id],
            )
            .map_err(map_sql_err)?;

            Ok(DatabaseViewDef {
                id: current.id,
                database_id: current.database_id,
                name,
                view_type,
                order_key,
                config_json,
            })
        })
    }

    pub fn delete_database_view(&self, database_id: &str, view_id: &str) -> AppResult<()> {
        self.with_tx(|tx| {
            let count: i64 = tx
                .query_row(
                    "SELECT count(*) FROM database_views WHERE database_id = ?1 AND is_deleted = 0",
                    params![database_id],
                    |r| r.get(0),
                )
                .map_err(map_sql_err)?;
            if count <= 1 {
                return Err(AppError::InvalidInput(
                    "a database must retain at least one view".to_string(),
                ));
            }
            tx.execute(
                "UPDATE database_views SET is_deleted = 1 WHERE id = ?1 AND database_id = ?2",
                params![view_id, database_id],
            )
            .map_err(map_sql_err)?;
            Ok(())
        })
    }

    pub fn create_database_row(
        &self,
        input: &CreateDatabaseRowInput,
        hlc_clock: &HlcClock,
    ) -> AppResult<DatabaseRowItem> {
        let row_id = new_id();
        let page_id = new_id();
        let now = now_ms();
        let hlc = hlc_clock.tick();
        let title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("新记录")
            .to_string();
        let icon = input.icon.clone();
        let values_json = input
            .values_json
            .clone()
            .unwrap_or_else(|| "{}".to_string());

        self.with_tx(|tx| {
            let (db_page_id, next_auto_id): (Option<String>, i64) = tx
                .query_row(
                    "SELECT page_id, next_auto_id FROM databases WHERE id = ?1 AND is_deleted = 0",
                    params![input.database_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(map_sql_err)?
                .ok_or_else(|| AppError::NotFound(format!("database '{}' not found", input.database_id)))?;

            let last_key: Option<String> = tx
                .query_row(
                    "SELECT order_key FROM database_rows WHERE database_id = ?1 AND is_deleted = 0 ORDER BY order_key DESC LIMIT 1",
                    params![input.database_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sql_err)?;
            let order_key = key_between(last_key.as_deref(), None, hlc_clock.device_id());

            let props_json = serde_json::to_string(&PageProps::default())?;
            tx.execute(
                r#"
                INSERT INTO pages (
                    id, parent_id, order_key, node_type, title, icon, cover_json,
                    page_props_json, is_favorite, is_template, is_node_locked,
                    node_lock_meta_json, is_deleted, deleted_at, created_at, updated_at, hlc
                ) VALUES (?1, ?2, ?3, 'document', ?4, ?5, NULL, ?6, 0, 0, 0, NULL, 0, NULL, ?7, ?8, ?9)
                "#,
                params![
                    page_id,
                    db_page_id,
                    order_key,
                    title,
                    icon,
                    props_json,
                    now,
                    now,
                    hlc
                ],
            )
            .map_err(map_sql_err)?;
            upsert_fts_entry(tx, &page_id, &page_id, "page_title", &title)?;

            tx.execute(
                r#"
                INSERT INTO database_rows (
                    id, database_id, page_id, order_key, auto_id, values_json,
                    is_deleted, created_at, updated_at, hlc
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8, ?9)
                "#,
                params![
                    row_id,
                    input.database_id,
                    page_id,
                    order_key,
                    next_auto_id,
                    values_json,
                    now,
                    now,
                    hlc
                ],
            )
            .map_err(map_sql_err)?;

            tx.execute(
                "UPDATE databases SET next_auto_id = ?1, updated_at = ?2, hlc = ?3 WHERE id = ?4",
                params![next_auto_id + 1, now, hlc, input.database_id],
            )
            .map_err(map_sql_err)?;

            Ok(DatabaseRowItem {
                id: row_id,
                database_id: input.database_id.clone(),
                page_id,
                order_key,
                auto_id: next_auto_id,
                title,
                icon,
                cover_json: None,
                values_json,
                created_at: now,
                updated_at: now,
                hlc,
            })
        })
    }

    pub fn update_database_row(
        &self,
        input: &UpdateDatabaseRowInput,
        hlc_clock: &HlcClock,
    ) -> AppResult<DatabaseRowItem> {
        let now = now_ms();
        let hlc = hlc_clock.tick();

        self.with_tx(|tx| {
            let current = tx
                .query_row(
                    r#"
                    SELECT r.id, r.database_id, r.page_id, r.order_key, r.auto_id,
                           p.title, p.icon, p.cover_json, r.values_json,
                           r.created_at, r.updated_at, r.hlc
                    FROM database_rows r
                    JOIN pages p ON p.id = r.page_id
                    WHERE r.id = ?1 AND r.database_id = ?2 AND r.is_deleted = 0
                    "#,
                    params![input.row_id, input.database_id],
                    row_to_item,
                )
                .optional()
                .map_err(map_sql_err)?
                .ok_or_else(|| AppError::NotFound(format!("row '{}' not found", input.row_id)))?;

            let next_title = input.title.clone().unwrap_or(current.title);
            let next_icon = match &input.icon {
                Some(opt) => opt.clone(),
                None => current.icon,
            };
            let next_order = input.order_key.clone().unwrap_or(current.order_key);
            let next_values = input.values_json.clone().unwrap_or(current.values_json);

            tx.execute(
                "UPDATE pages SET title = ?1, icon = ?2, updated_at = ?3, hlc = ?4 WHERE id = ?5",
                params![next_title, next_icon, now, hlc, current.page_id],
            )
            .map_err(map_sql_err)?;
            upsert_fts_entry(tx, &current.page_id, &current.page_id, "page_title", &next_title)?;

            tx.execute(
                "UPDATE database_rows SET order_key = ?1, values_json = ?2, updated_at = ?3, hlc = ?4 WHERE id = ?5",
                params![next_order, next_values, now, hlc, input.row_id],
            )
            .map_err(map_sql_err)?;

            Ok(DatabaseRowItem {
                id: current.id,
                database_id: current.database_id,
                page_id: current.page_id,
                order_key: next_order,
                auto_id: current.auto_id,
                title: next_title,
                icon: next_icon,
                cover_json: current.cover_json,
                values_json: next_values,
                created_at: current.created_at,
                updated_at: now,
                hlc,
            })
        })
    }

    pub fn delete_database_row(
        &self,
        database_id: &str,
        row_id: &str,
        hlc_clock: &HlcClock,
    ) -> AppResult<()> {
        let now = now_ms();
        let hlc = hlc_clock.tick();
        self.with_tx(|tx| {
            let page_id: Option<String> = tx
                .query_row(
                    "SELECT page_id FROM database_rows WHERE id = ?1 AND database_id = ?2 AND is_deleted = 0",
                    params![row_id, database_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sql_err)?;
            let Some(pid) = page_id else {
                return Err(AppError::NotFound(format!("row '{row_id}' not found")));
            };
            tx.execute(
                "UPDATE database_rows SET is_deleted = 1, updated_at = ?1, hlc = ?2 WHERE id = ?3",
                params![now, hlc, row_id],
            )
            .map_err(map_sql_err)?;
            tx.execute(
                "UPDATE pages SET is_deleted = 1, deleted_at = ?1, updated_at = ?2, hlc = ?3 WHERE id = ?4",
                params![now, now, hlc, pid],
            )
            .map_err(map_sql_err)?;
            delete_fts_entry(tx, &pid, "page")?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::db::VaultDb;
    use cn_core::{
        CreateDatabaseFieldInput, CreateDatabaseInput, CreateDatabaseRowInput,
        CreateDatabaseViewInput, DatabaseFieldType, DatabaseViewType, HlcClock,
        UpdateDatabaseFieldInput, UpdateDatabaseInput, UpdateDatabaseRowInput,
        UpdateDatabaseViewInput,
    };
    use tempfile::TempDir;

    fn open_test_db() -> (TempDir, VaultDb, HlcClock) {
        let dir = TempDir::new().unwrap();
        let db_key = [0x42u8; 32];
        let db = VaultDb::open(&dir.path().join("vault.db"), "ws1", &db_key).unwrap();
        (dir, db, HlcClock::new("dev1"))
    }

    #[test]
    fn full_page_and_inline_database_crud_and_zero_plaintext() {
        let (dir, db, clock) = open_test_db();
        let canary = "CANARY_MULTIVIEW_DB_SECRET_9911";

        // 1. Create full-page database
        let full = db
            .create_database(
                &CreateDatabaseInput {
                    workspace_id: "ws1".into(),
                    parent_id: None,
                    page_id: None,
                    title: format!("项目看板 {canary}"),
                    icon: Some("🗂️".into()),
                    description: Some("季度追踪".into()),
                    is_inline: false,
                    auto_id_prefix: Some("TASK".into()),
                },
                &clock,
            )
            .unwrap();
        assert_eq!(full.database.icon.as_deref(), Some("🗂️"));
        assert!(!full.database.is_inline);
        assert!(full.database.page_id.is_some());
        assert_eq!(full.fields.len(), 7);
        assert_eq!(full.views.len(), 4);
        assert_eq!(full.rows.len(), 2);

        // Lookup by page_id works
        let by_page = db
            .get_database_by_page_id(full.database.page_id.as_deref().unwrap())
            .unwrap()
            .expect("database should be found by page_id");
        assert_eq!(by_page.database.id, full.database.id);

        // 2. Add a custom field, view, and row
        let url_field = db
            .create_database_field(
                &CreateDatabaseFieldInput {
                    workspace_id: "ws1".into(),
                    database_id: full.database.id.clone(),
                    name: "文档链接".into(),
                    field_type: DatabaseFieldType::Url,
                    options_json: None,
                    width: Some(200),
                },
                &clock,
            )
            .unwrap();
        assert_eq!(url_field.field_type, DatabaseFieldType::Url);

        let updated_field = db
            .update_database_field(&UpdateDatabaseFieldInput {
                workspace_id: "ws1".into(),
                database_id: full.database.id.clone(),
                field_id: url_field.id.clone(),
                name: Some("参考地址".into()),
                field_type: None,
                order_key: None,
                options_json: None,
                width: Some(260),
                is_visible: None,
            })
            .unwrap();
        assert_eq!(updated_field.name, "参考地址");
        assert_eq!(updated_field.width, 260);

        let list_view = db
            .create_database_view(
                &CreateDatabaseViewInput {
                    workspace_id: "ws1".into(),
                    database_id: full.database.id.clone(),
                    name: "精简列表".into(),
                    view_type: DatabaseViewType::List,
                    config_json: Some("{\"sorts\":[]}".into()),
                },
                &clock,
            )
            .unwrap();
        assert_eq!(list_view.view_type, DatabaseViewType::List);

        let renamed_view = db
            .update_database_view(&UpdateDatabaseViewInput {
                workspace_id: "ws1".into(),
                database_id: full.database.id.clone(),
                view_id: list_view.id.clone(),
                name: Some("列表视图".into()),
                view_type: None,
                order_key: None,
                config_json: None,
            })
            .unwrap();
        assert_eq!(renamed_view.name, "列表视图");

        let new_row = db
            .create_database_row(
                &CreateDatabaseRowInput {
                    workspace_id: "ws1".into(),
                    database_id: full.database.id.clone(),
                    title: Some(format!("🔥 秘密任务 {canary}")),
                    icon: Some("🔥".into()),
                    values_json: Some(
                        serde_json::json!({ &url_field.id: "https://example.com" }).to_string(),
                    ),
                },
                &clock,
            )
            .unwrap();
        assert_eq!(new_row.icon.as_deref(), Some("🔥"));

        // Row reverse context from backing page_id
        let ctx = db
            .get_row_database_context(&new_row.page_id)
            .unwrap()
            .expect("row page should resolve its parent database context");
        assert_eq!(ctx.database.id, full.database.id);
        assert_eq!(ctx.row.id, new_row.id);

        // Update row title & cells
        let updated_row = db
            .update_database_row(
                &UpdateDatabaseRowInput {
                    workspace_id: "ws1".into(),
                    database_id: full.database.id.clone(),
                    row_id: new_row.id.clone(),
                    title: Some("🎯 已更新任务".into()),
                    icon: Some(Some("🎯".into())),
                    order_key: None,
                    values_json: Some(
                        serde_json::json!({ &url_field.id: "https://cloudnotes.local" }).to_string(),
                    ),
                },
                &clock,
            )
            .unwrap();
        assert_eq!(updated_row.title, "🎯 已更新任务");

        // Update database metadata
        let updated_meta = db
            .update_database(
                &UpdateDatabaseInput {
                    workspace_id: "ws1".into(),
                    database_id: full.database.id.clone(),
                    title: Some("🚀 产品路线图".into()),
                    icon: Some(Some("🚀".into())),
                    description: Some("2026".into()),
                    auto_id_prefix: None,
                },
                &clock,
            )
            .unwrap();
        assert_eq!(updated_meta.title, "🚀 产品路线图");

        // Create inline database (no top-level page_id)
        let inline_db = db
            .create_database(
                &CreateDatabaseInput {
                    workspace_id: "ws1".into(),
                    parent_id: None,
                    page_id: None,
                    title: "内联跟踪表".into(),
                    icon: None,
                    description: None,
                    is_inline: true,
                    auto_id_prefix: None,
                },
                &clock,
            )
            .unwrap();
        assert!(inline_db.database.is_inline);
        assert!(inline_db.database.page_id.is_none());
        assert_eq!(db.list_databases().unwrap().len(), 2);

        // Delete row, view, field
        db.delete_database_row(&full.database.id, &new_row.id, &clock)
            .unwrap();
        db.delete_database_view(&full.database.id, &list_view.id)
            .unwrap();
        db.delete_database_field(&full.database.id, &url_field.id)
            .unwrap();
        assert!(db
            .get_row_database_context(&new_row.page_id)
            .unwrap()
            .is_none());

        // Zero-plaintext audit: raw SQLCipher file bytes MUST NOT contain the canary!
        drop(db);
        let raw_bytes = std::fs::read(dir.path().join("vault.db")).unwrap();
        assert!(
            !raw_bytes
                .windows(canary.len())
                .any(|w| w == canary.as_bytes()),
            "plaintext canary leaked into encrypted vault.db!"
        );
    }
}
