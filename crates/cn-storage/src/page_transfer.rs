//! Copy the complete page graph into one destination transaction. Source
//! changes during attachment staging invalidate the plan before publication.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use cn_core::{
    format_blob_uri, new_id, now_ms, AppError, AppResult, AttachmentMeta, BlockMutation,
    BlockRecord, DatabaseFullData, HlcClock, MovePageCrossWorkspaceInput, NodeType, PageMeta,
    TagItem,
};
use cn_search::{upsert_fts_entry, ENTITY_ATTACHMENT_NAME, ENTITY_PAGE_TITLE};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};

use crate::databases::sync::{cell_versions, record_page, Part};
use crate::db::{insert_sync_op, map_sql_err, VaultDb};
use crate::pages::{load_page_meta_in_conn, query_last_sibling_order_key};
use crate::tags::log_page_tags;

// Avoid taking the two connection mutexes in opposite order for A→B and B→A.
// No disk staging or user interaction is done under this lock.
static PUBLISH: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

struct Page {
    meta: PageMeta,
    parent: Option<String>,
    blocks: Vec<BlockRecord>,
    tags: Vec<TagItem>,
}

#[derive(Default)]
struct Graph {
    pages: Vec<Page>,
    tables: BTreeMap<String, (DatabaseFullData, String)>,
    files: BTreeMap<String, AttachmentMeta>,
    blobs: BTreeSet<String>,
    ids: HashMap<String, String>,
    source: String,
    target: String,
}

fn version(conn: &Connection) -> AppResult<(i64, u64)> {
    // data_version tracks commits by other connections, total_changes our own.
    let other = conn
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .map_err(map_sql_err)?;
    Ok((other, conn.total_changes()))
}

fn invalid(message: &str) -> AppError {
    AppError::InvalidInput(message.into())
}

impl VaultDb {
    pub fn transfer_page_to(
        &self,
        destination: &VaultDb,
        input: &MovePageCrossWorkspaceInput,
        clock: &HlcClock,
        stage: impl FnOnce(&BTreeSet<String>) -> AppResult<()>,
        publish: impl FnOnce() -> AppResult<()>,
    ) -> AppResult<PageMeta> {
        if self.workspace_id() == destination.workspace_id()
            || input.source_workspace_id != self.workspace_id()
            || input.target_workspace_id != destination.workspace_id()
        {
            return Err(invalid("请选择另一个有效的目标工作空间"));
        }
        let revision = self.with_conn(version)?;
        let graph = Graph::read(self, input)?;
        stage(&graph.blobs)?;
        let _publish = PUBLISH.lock();
        self.with_tx(|source| {
            if version(source)? != revision {
                return Err(invalid("复制期间源空间有新修改，已取消操作，请重试"));
            }
            destination.with_tx(|target| {
                let root = graph.write(target, input, clock)?;
                if !input.copy_only {
                    Self::trash_page_in_tx(source, &input.page_id, clock)?;
                }
                // Any error here rolls back both databases. The destination
                // commits first, so the source can never be lost on failure.
                publish()?;
                Ok(root)
            })
        })
    }
}

impl Graph {
    fn read(db: &VaultDb, input: &MovePageCrossWorkspaceInput) -> AppResult<Self> {
        let mut graph = Self {
            source: input.source_workspace_id.clone(),
            target: input.target_workspace_id.clone(),
            ..Default::default()
        };
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        for node in db.get_page_tree()? {
            if let Some(parent) = node.parent_id {
                children.entry(parent).or_default().push(node.id);
            }
        }
        let mut hosted: HashMap<String, Vec<String>> = HashMap::new();
        for table in db.list_databases()? {
            if let Some(page) = table.page_id {
                hosted.entry(page).or_default().push(table.id);
            }
        }
        let mut queue = VecDeque::from([(input.page_id.clone(), None)]);
        let mut pages = HashSet::new();
        let mut referenced = Vec::new();
        while let Some((id, parent)) = queue.pop_front() {
            if !pages.insert(id.clone()) {
                continue;
            }
            let current = db.get_page_blocks(&id)?;
            if current.page.is_deleted {
                return Err(invalid("源页面已移入回收站，请先恢复"));
            }
            if current.page.is_node_locked {
                return Err(invalid("选中内容包含已锁定的页面，请先解锁"));
            }
            if !input.copy_only
                && db.with_conn(|conn| {
                    conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM page_drafts WHERE page_id=?1)",
                        [&id],
                        |row| row.get::<_, bool>(0),
                    )
                    .map_err(map_sql_err)
                })?
            {
                return Err(invalid("页面有尚未处理的草稿，请先恢复或清除草稿再移动"));
            }
            for child in children.remove(&id).unwrap_or_default().into_iter().rev() {
                if child == input.page_id {
                    return Err(invalid("页面树出现循环，无法跨空间复制"));
                }
                // A referenced database may already have its host inside this
                // subtree. Visit structural parents before linked row pages.
                queue.push_front((child, Some(id.clone())));
            }
            for file in db.list_page_attachments(&id)? {
                graph.files.insert(file.id.clone(), file);
            }
            let mut tables = hosted.remove(&id).unwrap_or_default();
            if current.page.node_type == NodeType::Database && tables.is_empty() {
                return Err(invalid("多维表页面缺少表定义，请先完成同步"));
            }
            let mut scan = |raw: &str| -> AppResult<()> {
                let value: Value = serde_json::from_str(raw)?;
                visit_refs(&value, &mut |key, value| {
                    if matches!(key, "databaseId" | "database_id") {
                        tables.push(value.to_owned());
                    }
                    if matches!(key, "attachmentId" | "attachment_id") || blob_ref(value).is_some()
                    {
                        referenced.push((id.clone(), value.to_owned()));
                    }
                });
                Ok(())
            };
            if let Some(raw) = &current.page.cover_json {
                scan(raw)?;
            }
            for block in &current.blocks {
                scan(&block.props_json)?;
                scan(&block.content_json)?;
            }
            for table in tables {
                if graph.tables.contains_key(&table) {
                    continue;
                }
                let data = db.get_database(&table).map_err(|err| match err {
                    AppError::NotFound(_) => invalid("页面引用的多维表不存在，请先同步或修复引用"),
                    other => other,
                })?;
                let count = db.with_conn(|conn| {
                    let sql =
                        "SELECT COUNT(*) FROM database_rows WHERE database_id=?1 AND is_deleted=0";
                    conn.query_row(sql, [&table], |r| r.get::<_, usize>(0))
                        .map_err(map_sql_err)
                })?;
                if count != data.rows.len() || data.fields.is_empty() || data.views.is_empty() {
                    return Err(invalid("多维表缺少字段、视图或记录页面，请先完成同步"));
                }
                for row in &data.rows {
                    if row.cell_conflicts_json.is_some() {
                        return Err(invalid("多维表有尚未解决的单元格冲突，请先完成合并"));
                    }
                    let values = serde_json::from_str(&row.values_json)?;
                    visit_refs(&values, &mut |key, value| {
                        if matches!(key, "attachmentId" | "attachment_id")
                            || blob_ref(value).is_some()
                        {
                            referenced.push((row.page_id.clone(), value.to_owned()));
                        }
                    });
                    queue.push_back((row.page_id.clone(), Some(id.clone())));
                }
                graph.tables.insert(table, (data, id.clone()));
            }
            graph.pages.push(Page {
                meta: current.page,
                blocks: current.blocks,
                parent,
                tags: db.get_page_tags(&id)?,
            });
        }
        for page in &graph.pages {
            let table: Option<String> = db.with_conn(|conn| {
                let sql = "SELECT database_id FROM database_rows WHERE page_id=?1 AND is_deleted=0 LIMIT 1";
                conn.query_row(sql, [&page.meta.id], |r| r.get(0)).optional().map_err(map_sql_err)
            })?;
            if table
                .as_ref()
                .is_some_and(|id| !graph.tables.contains_key(id))
            {
                return Err(invalid(
                    "这是多维表记录页，请从所属多维表或包含它的页面发起复制",
                ));
            }
        }
        // A pasted file can be owned by another page. Copy just its attachment
        // and associate it with a page in this graph, never the unrelated page.
        for file in graph.files.values() {
            graph.blobs.insert(file.blob_id.clone());
            graph.blobs.extend(file.thumb_blob_id.iter().cloned());
        }
        for (owner, reference) in referenced {
            let raw = match blob_ref(&reference) {
                Some((space, path)) if space == graph.source => path,
                Some(_) => return Err(invalid("页面引用了其他空间的附件，请先保存到当前空间")),
                None => &reference,
            };
            let token = raw.split(['?', '#']).next().unwrap_or(raw);
            if graph.files.contains_key(token) || graph.blobs.contains(token) {
                continue;
            }
            let found: Option<String> = db.with_conn(|conn| {
                conn.query_row(
                    "SELECT id FROM attachments WHERE is_deleted=0 AND
                 (id=?1 OR blob_id=?1 OR thumb_blob_id=?1) LIMIT 1",
                    [token],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sql_err)
            })?;
            let mut file = db.get_attachment(
                &found.ok_or_else(|| invalid("页面引用的附件缺失，请先下载或修复附件"))?,
            )?;
            file.page_id = owner;
            file.block_id = None;
            graph.blobs.insert(file.blob_id.clone());
            graph.blobs.extend(file.thumb_blob_id.iter().cloned());
            graph.files.insert(file.id.clone(), file);
        }
        let mut assign = |id: &String| {
            graph.ids.entry(id.clone()).or_insert_with(new_id);
        };
        for page in &graph.pages {
            assign(&page.meta.id);
            for block in &page.blocks {
                assign(&block.id);
            }
        }
        for id in graph.files.keys() {
            assign(id);
        }
        for (table, _) in graph.tables.values() {
            assign(&table.database.id);
            for field in &table.fields {
                assign(&field.id);
            }
            for view in &table.views {
                assign(&view.id);
            }
            for row in &table.rows {
                assign(&row.id);
            }
        }
        Ok(graph)
    }

    fn mapped(&self, id: &str) -> AppResult<&str> {
        self.ids.get(id).map(String::as_str).ok_or_else(|| {
            invalid("内容引用了未一起复制的页面、块或多维表，请选择包含它们的上级页面")
        })
    }

    fn write(
        &self,
        tx: &Transaction<'_>,
        input: &MovePageCrossWorkspaceInput,
        clock: &HlcClock,
    ) -> AppResult<PageMeta> {
        let now = now_ms();
        let device = clock.device_id();
        if let Some(parent) = &input.target_parent_id {
            let parent = load_page_meta_in_conn(tx, parent)?;
            if parent.is_deleted || parent.is_node_locked {
                return Err(invalid("目标文件夹已删除或锁定"));
            }
        }
        for page in &self.pages {
            let meta = &page.meta;
            let id = self.mapped(&meta.id)?;
            let parent = match &page.parent {
                Some(p) => Some(self.mapped(p)?),
                None => input.target_parent_id.as_deref(),
            };
            let last = query_last_sibling_order_key(tx, parent)?;
            let order = crate::key_between(last.as_deref(), None, device);
            let cover = meta
                .cover_json
                .as_deref()
                .map(|s| self.rewrite(s))
                .transpose()?;
            tx.execute(
                "INSERT INTO pages (id,parent_id,order_key,node_type,title,icon,cover_json,page_props_json,
                 is_favorite,is_template,is_node_locked,node_lock_meta_json,created_at,updated_at,hlc)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?13,?14)",
                params![id,parent,order,meta.node_type.as_str(),meta.title,meta.icon,cover,
                    serde_json::to_string(&meta.page_props)?,meta.is_favorite,meta.is_template,
                    meta.is_node_locked,meta.node_lock_meta_json,now,clock.tick()],
            ).map_err(map_sql_err)?;
            upsert_fts_entry(tx, id, id, ENTITY_PAGE_TITLE, &meta.title)?;
            record_page(tx, id, device, None)?;
            self.write_tags(tx, id, &page.tags, clock, now)?;
        }
        for (table, fallback_host) in self.tables.values() {
            self.write_table(tx, table, fallback_host, clock, now)?;
        }
        for file in self.files.values() {
            let id = self.mapped(&file.id)?;
            let page = self.mapped(&file.page_id)?;
            let block = file.block_id.as_deref().and_then(|b| self.ids.get(b));
            let hlc = clock.tick();
            tx.execute(
                "INSERT INTO attachments(id,page_id,block_id,blob_id,thumb_blob_id,original_name,mime_type,
                 size_bytes,sha256_plain,meta_json,created_at,hlc)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![id,page,block,file.blob_id,file.thumb_blob_id,file.original_name,
                    file.mime_type,file.size_bytes,file.sha256_plain,file.meta_json,now,hlc],
            ).map_err(map_sql_err)?;
            upsert_fts_entry(tx, id, page, ENTITY_ATTACHMENT_NAME, &file.original_name)?;
            let op = json!({"id":id,"page_id":page,"block_id":block,"blob_id":file.blob_id,
                "thumb_blob_id":file.thumb_blob_id,"original_name":file.original_name,"mime_type":file.mime_type,
                "size_bytes":file.size_bytes,"sha256_plain":file.sha256_plain,"meta_json":file.meta_json,
                "is_deleted":false,"created_at":now,"hlc":hlc});
            insert_sync_op(
                tx,
                &hlc,
                device,
                "attachment",
                id,
                "upsert",
                None,
                &op.to_string(),
                now,
            )?;
        }
        for page in &self.pages {
            let id = self.mapped(&page.meta.id)?;
            let mut changes = Vec::new();
            for b in &page.blocks {
                changes.push(BlockMutation::UpsertBlock {
                    id: self.mapped(&b.id)?.into(),
                    parent_id: b
                        .parent_id
                        .as_deref()
                        .map(|p| self.mapped(p).map(String::from))
                        .transpose()?,
                    order_key: b.order_key.clone(),
                    block_type: b.block_type.clone(),
                    props_json: self.rewrite(&b.props_json)?,
                    content_json: self.rewrite(&b.content_json)?,
                    plain_text: b.plain_text.clone(),
                });
            }
            if !changes.is_empty() {
                VaultDb::apply_block_mutations_in_tx(tx, id, &changes, clock)?;
            }
        }
        load_page_meta_in_conn(tx, self.mapped(&input.page_id)?)
    }

    fn write_tags(
        &self,
        tx: &Transaction<'_>,
        page: &str,
        tags: &[TagItem],
        clock: &HlcClock,
        now: i64,
    ) -> AppResult<()> {
        for tag in tags {
            let existing: Option<String> = tx
                .query_row("SELECT id FROM tags WHERE name=?1", [&tag.name], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(map_sql_err)?;
            let id = if let Some(id) = existing {
                id
            } else {
                let id = new_id();
                let hlc = clock.tick();
                tx.execute(
                    "INSERT INTO tags(id,name,color,created_at,hlc) VALUES (?1,?2,?3,?4,?5)",
                    params![id, tag.name, tag.color, now, hlc],
                )
                .map_err(map_sql_err)?;
                let payload =
                    json!({"id":id,"name":tag.name,"color":tag.color,"created_at":now,"hlc":hlc});
                insert_sync_op(
                    tx,
                    &hlc,
                    clock.device_id(),
                    "tag",
                    &id,
                    "upsert",
                    None,
                    &payload.to_string(),
                    now,
                )?;
                id
            };
            tx.execute(
                "INSERT INTO page_tags(page_id,tag_id,created_at) VALUES (?1,?2,?3)",
                params![page, id, now],
            )
            .map_err(map_sql_err)?;
        }
        if !tags.is_empty() {
            log_page_tags(tx, page, clock)?;
        }
        Ok(())
    }

    fn write_table(
        &self,
        tx: &Transaction<'_>,
        data: &DatabaseFullData,
        fallback: &str,
        clock: &HlcClock,
        now: i64,
    ) -> AppResult<()> {
        let table = &data.database;
        let id = self.mapped(&table.id)?;
        let hosted = table.page_id.as_ref().and_then(|p| self.ids.get(p));
        let owner = hosted.map(String::as_str).unwrap_or(self.mapped(fallback)?);
        let device = clock.device_id();
        tx.execute(
            "INSERT INTO databases(id,page_id,title,icon,description,is_inline,auto_id_prefix,
               next_auto_id,created_at,updated_at,hlc) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?9,?10)",
            params![
                id,
                owner,
                table.title,
                table.icon,
                table.description,
                table.is_inline || hosted.is_none(),
                table.auto_id_prefix,
                table.next_auto_id,
                now,
                clock.tick()
            ],
        )
        .map_err(map_sql_err)?;
        Part::Database.record(tx, id, device, None)?;
        for f in &data.fields {
            let new = self.mapped(&f.id)?;
            tx.execute("INSERT INTO database_fields(id,database_id,name,field_type,order_key,
                options_json,width,is_visible,is_primary,hlc) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![new,id,f.name,f.field_type.as_str(),f.order_key,self.rewrite(&f.options_json)?,
                        f.width,f.is_visible,f.is_primary,clock.tick()]).map_err(map_sql_err)?;
            Part::Field.record(tx, new, device, None)?;
        }
        for v in &data.views {
            let new = self.mapped(&v.id)?;
            tx.execute(
                "INSERT INTO database_views(id,database_id,name,view_type,order_key,
                config_json,hlc) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    new,
                    id,
                    v.name,
                    v.view_type.as_str(),
                    v.order_key,
                    self.rewrite(&v.config_json)?,
                    clock.tick()
                ],
            )
            .map_err(map_sql_err)?;
            Part::View.record(tx, new, device, None)?;
        }
        for r in &data.rows {
            let new = self.mapped(&r.id)?;
            let hlc = clock.tick();
            let values = self.rewrite(&r.values_json)?;
            tx.execute("INSERT INTO database_rows(id,database_id,page_id,order_key,auto_id,
                values_json,created_at,updated_at,hlc,cell_hlcs) VALUES (?1,?2,?3,?4,?5,?6,?7,?7,?8,?9)",
                params![new,id,self.mapped(&r.page_id)?,r.order_key,r.auto_id,values,now,hlc,
                        cell_versions("{}","{}",&values,&hlc)?]).map_err(map_sql_err)?;
            Part::Item.record(tx, new, device, None)?;
        }
        Ok(())
    }

    fn rewrite(&self, raw: &str) -> AppResult<String> {
        let mut value: Value = serde_json::from_str(raw)?;
        self.rewrite_value(&mut value, "")?;
        Ok(value.to_string())
    }

    fn rewrite_value(&self, value: &mut Value, key: &str) -> AppResult<()> {
        match value {
            Value::Object(fields) => {
                for (name, mut field) in std::mem::take(fields) {
                    self.rewrite_value(&mut field, &name)?;
                    fields.insert(self.ids.get(&name).cloned().unwrap_or(name), field);
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.rewrite_value(item, key)?;
                }
            }
            Value::String(s) if !s.is_empty() => {
                if matches!(
                    key,
                    "text" | "title" | "caption" | "name" | "label" | "filename"
                ) {
                    return Ok(());
                }
                if let Some((space, path)) = blob_ref(s) {
                    if space != self.source {
                        return Err(invalid("存在其他空间的附件引用，无法安全复制"));
                    }
                    let id = path.split(['?', '#']).next().unwrap_or(path);
                    let mapped = if self.blobs.contains(id) {
                        id
                    } else {
                        self.mapped(id)?
                    };
                    *s = format!(
                        "{}{}",
                        format_blob_uri(&self.target, mapped),
                        &path[id.len()..]
                    );
                } else if key == "formula" {
                    for (old, new) in &self.ids {
                        if s.contains(old) {
                            *s = s.replace(&format!("[{old}]"), &format!("[{new}]"));
                        }
                    }
                } else {
                    if let Some(new) = self.ids.get(s) {
                        *s = new.clone();
                    } else if matches!(
                        key,
                        "targetDatabaseId"
                            | "databaseId"
                            | "database_id"
                            | "viewId"
                            | "sourceBlockId"
                            | "targetBlockId"
                            | "targetPageId"
                            | "attachmentId"
                            | "attachment_id"
                            | "relationFieldId"
                            | "sourceFieldId"
                            | "targetFieldId"
                    ) {
                        return Err(invalid(
                            "存在跨页面或跨表引用，请选择包含目标的上级页面一起复制",
                        ));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn blob_ref(s: &str) -> Option<(&str, &str)> {
    s.strip_prefix("cn-blob://localhost/")
        .or_else(|| s.strip_prefix("https://cn-blob.localhost/"))
        .or_else(|| s.strip_prefix("http://cn-blob.localhost/"))?
        .split_once('/')
}

fn visit_refs(value: &Value, visit: &mut impl FnMut(&str, &str)) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                if let Value::String(s) = field {
                    if !s.is_empty() && key != "text" {
                        visit(key, s);
                    }
                } else {
                    visit_refs(field, visit);
                }
            }
        }
        Value::Array(items) => {
            for field in items {
                visit_refs(field, visit);
            }
        }
        _ => {}
    }
}
