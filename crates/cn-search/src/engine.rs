use std::collections::HashSet;

use rusqlite::{params, types::Value, Connection};

use cn_core::{AppError, AppResult, SearchHit, SearchQuery, SearchScope};

use crate::tokenizer::{build_fts5_match_query, build_snippet, compute_highlights, tokenize_for_fts};

pub const ENTITY_PAGE_TITLE: &str = "page_title";
pub const ENTITY_BLOCK: &str = "block";
pub const ENTITY_ATTACHMENT_NAME: &str = "attachment_name";

const DEFAULT_SEARCH_LIMIT: usize = 50;
const MAX_SNIPPET_CHARS: usize = 160;

/// Upsert a single entity's pre-tokenized text into SQLCipher `fts_index`.
pub fn upsert_fts_entry(
    conn: &Connection,
    entity_id: &str,
    page_id: &str,
    entity_type: &str,
    plain_text: &str,
) -> AppResult<()> {
    delete_fts_entry(conn, entity_id, entity_type)?;

    let tokens = tokenize_for_fts(plain_text);
    if tokens.is_empty() {
        return Ok(());
    }

    conn.execute(
        "INSERT INTO fts_index (entity_id, page_id, entity_type, tokens) VALUES (?1, ?2, ?3, ?4)",
        params![entity_id, page_id, entity_type, tokens],
    )
    .map_err(|e| AppError::StorageError(format!("fts upsert failed: {e}")))?;
    Ok(())
}

/// Delete a single entity from `fts_index`.
pub fn delete_fts_entry(conn: &Connection, entity_id: &str, entity_type: &str) -> AppResult<()> {
    conn.execute(
        "DELETE FROM fts_index WHERE entity_id = ?1 AND entity_type = ?2",
        params![entity_id, entity_type],
    )
    .map_err(|e| AppError::StorageError(format!("fts delete failed: {e}")))?;
    Ok(())
}

/// Delete all FTS entries belonging to a page (title, blocks, attachments).
pub fn delete_fts_for_page(conn: &Connection, page_id: &str) -> AppResult<()> {
    conn.execute("DELETE FROM fts_index WHERE page_id = ?1", params![page_id])
        .map_err(|e| AppError::StorageError(format!("fts delete for page failed: {e}")))?;
    Ok(())
}

/// Execute a BM25-weighted full-text search against the encrypted `fts_index` table (DESIGN-02 §3.2).
///
/// - BM25 entity weights: `page_title` = 3.0x, `attachment_name` = 1.5x, `block` = 1.0x
/// - Filters out `is_deleted = 1` pages, blocks, and attachments
/// - Filters out `is_node_locked = 1` pages whose ID is not in `unlocked_node_ids`
/// - Supports `SearchScope` (`All`, `TitleOnly`, `ContentOnly`, `AttachmentOnly`) and `tag_ids`
pub fn search_connection(
    conn: &Connection,
    workspace_id: &str,
    query: &SearchQuery,
    unlocked_node_ids: &HashSet<String>,
) -> AppResult<Vec<SearchHit>> {
    let fts_query = build_fts5_match_query(&query.query);
    if fts_query.is_empty() {
        return Ok(Vec::new());
    }

    let limit = query.limit.map(|l| l as usize).unwrap_or(DEFAULT_SEARCH_LIMIT);
    if limit == 0 {
        return Ok(Vec::new());
    }

    let mut sql = String::from(
        r#"
        SELECT
            f.entity_id,
            f.page_id,
            f.entity_type,
            p.title,
            p.is_node_locked,
            p.updated_at,
            b.plain_text,
            b.updated_at,
            a.original_name,
            a.block_id,
            a.created_at,
            bm25(fts_index) AS raw_bm25
        FROM fts_index f
        INNER JOIN pages p ON p.id = f.page_id AND p.is_deleted = 0
        LEFT JOIN blocks b ON f.entity_type = 'block' AND b.id = f.entity_id
        LEFT JOIN attachments a ON f.entity_type = 'attachment_name' AND a.id = f.entity_id
        WHERE fts_index MATCH ?1
          AND (f.entity_type != 'block' OR (b.id IS NOT NULL AND b.is_deleted = 0))
          AND (f.entity_type != 'attachment_name' OR (a.id IS NOT NULL AND a.is_deleted = 0))
        "#,
    );

    let mut bind_values: Vec<Value> = vec![Value::Text(fts_query)];

    match query.scope {
        SearchScope::All => {}
        SearchScope::TitleOnly => {
            sql.push_str(" AND f.entity_type = 'page_title'");
        }
        SearchScope::ContentOnly => {
            sql.push_str(" AND f.entity_type = 'block'");
        }
        SearchScope::AttachmentOnly => {
            sql.push_str(" AND f.entity_type = 'attachment_name'");
        }
    }

    if let Some(since) = query.updated_since {
        sql.push_str(" AND coalesce(b.updated_at, a.created_at, p.updated_at) >= ?2");
        bind_values.push(Value::Integer(since));
    }

    if let Some(ref tag_ids) = query.tag_ids {
        let non_empty: Vec<&String> = tag_ids.iter().filter(|t| !t.is_empty()).collect();
        if !non_empty.is_empty() {
            let start_idx = bind_values.len() + 1;
            let placeholders: Vec<String> = (0..non_empty.len())
                .map(|i| format!("?{}", start_idx + i))
                .collect();
            sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM page_tags pt WHERE pt.page_id = p.id AND pt.tag_id IN ({}))",
                placeholders.join(", ")
            ));
            for tid in non_empty {
                bind_values.push(Value::Text(tid.clone()));
            }
        }
    }

    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| AppError::StorageError(format!("search prepare failed: {e}")))?;

    let rows = stmt
        .query_map(rusqlite::params_from_iter(bind_values.iter()), |row| {
            let entity_id: String = row.get(0)?;
            let page_id: String = row.get(1)?;
            let entity_type: String = row.get(2)?;
            let page_title: String = row.get(3)?;
            let is_node_locked: i64 = row.get(4)?;
            let page_updated_at: i64 = row.get(5)?;
            let block_plain_text: Option<String> = row.get(6)?;
            let block_updated_at: Option<i64> = row.get(7)?;
            let attachment_name: Option<String> = row.get(8)?;
            let attachment_block_id: Option<String> = row.get(9)?;
            let attachment_created_at: Option<i64> = row.get(10)?;
            let raw_bm25: f64 = row.get(11)?;

            Ok((
                entity_id,
                page_id,
                entity_type,
                page_title,
                is_node_locked,
                page_updated_at,
                block_plain_text,
                block_updated_at,
                attachment_name,
                attachment_block_id,
                attachment_created_at,
                raw_bm25,
            ))
        })
        .map_err(|e| AppError::StorageError(format!("search query failed: {e}")))?;

    let mut hits: Vec<SearchHit> = Vec::new();

    for row_res in rows {
        let (
            entity_id,
            page_id,
            entity_type,
            page_title,
            is_node_locked,
            page_updated_at,
            block_plain_text,
            block_updated_at,
            attachment_name,
            attachment_block_id,
            attachment_created_at,
            raw_bm25,
        ) = row_res.map_err(|e| AppError::StorageError(format!("search row decode failed: {e}")))?;

        // Node-level secondary lock filter (DESIGN-02 §3.2)
        if is_node_locked != 0 && !unlocked_node_ids.contains(&page_id) {
            continue;
        }

        let weight = match entity_type.as_str() {
            ENTITY_PAGE_TITLE => 3.0,
            ENTITY_ATTACHMENT_NAME => 1.5,
            _ => 1.0,
        };

        // FTS5 bm25() returns negative scores (more negative = better match).
        // Adding a 1.0 base guarantees entity-type weighting remains monotonic even in tiny corpora
        // where IDF can approach 0.
        let positive_bm25 = (-raw_bm25).max(0.0);
        let score = (1.0 + positive_bm25) * weight;

        let (block_id, snippet, updated_at) = match entity_type.as_str() {
            ENTITY_PAGE_TITLE => (None, page_title.clone(), page_updated_at),
            ENTITY_ATTACHMENT_NAME => (
                attachment_block_id,
                attachment_name.unwrap_or_default(),
                attachment_created_at.unwrap_or(page_updated_at),
            ),
            _ => {
                let raw_text = block_plain_text.unwrap_or_default();
                let snip = build_snippet(&raw_text, &query.query, MAX_SNIPPET_CHARS);
                (
                    Some(entity_id),
                    snip,
                    block_updated_at.unwrap_or(page_updated_at),
                )
            }
        };

        let highlights = compute_highlights(&snippet, &query.query);

        hits.push(SearchHit {
            workspace_id: workspace_id.to_string(),
            page_id,
            block_id,
            entity_type,
            title: page_title,
            snippet,
            highlights,
            score,
            updated_at,
        });
    }

    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    hits.truncate(limit);

    Ok(hits)
}
