//! CloudNotes Chinese segmentation + Pinyin FTS5 search engine (`cn-search`).
//!
//! Responsible for:
//! - Rust-side pre-tokenization (`jieba-rs` + `pinyin` full & initials) stored inside SQLCipher FTS5
//! - Safe FTS5 prefix query construction
//! - UTF-16 highlight span extraction (direct substring + pinyin initials + full pinyin)
//! - BM25-weighted search queries with deleted/node-lock/scope/tag filtering

pub mod engine;
pub mod tokenizer;

pub use cn_core::{AppError, AppResult, HighlightSpan, SearchHit, SearchQuery, SearchScope};
pub use engine::{
    delete_fts_entry, delete_fts_for_page, search_connection, upsert_fts_entry,
    ENTITY_ATTACHMENT_NAME, ENTITY_BLOCK, ENTITY_PAGE_TITLE,
};
pub use tokenizer::{build_fts5_match_query, compute_highlights, tokenize_for_fts};

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::collections::HashSet;

    fn setup_in_memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE pages (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL DEFAULT '',
                is_node_locked INTEGER NOT NULL DEFAULT 0,
                is_deleted INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE blocks (
                id TEXT PRIMARY KEY,
                page_id TEXT NOT NULL,
                plain_text TEXT NOT NULL DEFAULT '',
                is_deleted INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE attachments (
                id TEXT PRIMARY KEY,
                page_id TEXT NOT NULL,
                block_id TEXT,
                original_name TEXT NOT NULL,
                is_deleted INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE page_tags (
                page_id TEXT NOT NULL,
                tag_id TEXT NOT NULL,
                PRIMARY KEY (page_id, tag_id)
            );
            CREATE VIRTUAL TABLE fts_index USING fts5(
                entity_id UNINDEXED,
                page_id   UNINDEXED,
                entity_type UNINDEXED,
                tokens,
                tokenize = 'unicode61 remove_diacritics 2'
            );
            "#,
        )
        .unwrap();
        conn
    }

    #[test]
    fn test_tokenize_chinese_pinyin_and_mixed() {
        let tokens = tokenize_for_fts("云笔记加密 CloudNotes v2");
        let set: HashSet<&str> = tokens.split_whitespace().collect();
        assert!(set.contains("云笔记"), "missing 云笔记 in: {tokens}");
        assert!(set.contains("笔记"), "missing 笔记 in: {tokens}");
        assert!(set.contains("加密"), "missing 加密 in: {tokens}");
        assert!(set.contains("yunbiji"), "missing yunbiji in: {tokens}");
        assert!(set.contains("ybj"), "missing ybj in: {tokens}");
        assert!(set.contains("bj"), "missing bj in: {tokens}");
        assert!(set.contains("jiami"), "missing jiami in: {tokens}");
        assert!(set.contains("cloudnotes"), "missing cloudnotes in: {tokens}");
        assert!(set.contains("v2"), "missing v2 in: {tokens}");
    }

    #[test]
    fn test_build_fts5_match_query_sanitizes_operators() {
        assert_eq!(build_fts5_match_query("bj jiami"), "\"bj\"* \"jiami\"*");
        assert_eq!(
            build_fts5_match_query("NOT (\"evil\"* OR ^test:1)"),
            "\"not\"* \"evil\"* \"or\"* \"test\"* \"1\"*"
        );
        assert_eq!(build_fts5_match_query("   *** ---  "), "");
    }

    #[test]
    fn test_compute_highlights_direct_and_pinyin() {
        let text = "云笔记全库加密指南 CloudNotes";

        // Direct Chinese substring
        let spans = compute_highlights(text, "笔记");
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end), (1, 3));

        // Pinyin initials
        let spans = compute_highlights(text, "ybj");
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end), (0, 3));

        // Pinyin initials partial
        let spans = compute_highlights(text, "bj");
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end), (1, 3));

        // Full pinyin
        let spans = compute_highlights(text, "jiami");
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end), (5, 7));

        // Case-insensitive ASCII
        let spans = compute_highlights(text, "cloudnotes");
        assert_eq!(spans.len(), 1);
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let matched = String::from_utf16(&utf16[spans[0].start as usize..spans[0].end as usize]).unwrap();
        assert_eq!(matched, "CloudNotes");
    }

    #[test]
    fn test_search_connection_bm25_weights_locks_scopes_tags() {
        let conn = setup_in_memory_db();

        // Page 1: title matches 云笔记
        conn.execute(
            "INSERT INTO pages (id, title, is_node_locked, is_deleted, updated_at) VALUES ('p1', '云笔记架构', 0, 0, 100)",
            [],
        )
        .unwrap();
        upsert_fts_entry(&conn, "p1", "p1", ENTITY_PAGE_TITLE, "云笔记架构").unwrap();
        conn.execute("INSERT INTO page_tags (page_id, tag_id) VALUES ('p1', 't_arch')", [])
            .unwrap();

        // Page 2: block matches 云笔记, attachment matches 云笔记设计.pdf
        conn.execute(
            "INSERT INTO pages (id, title, is_node_locked, is_deleted, updated_at) VALUES ('p2', '日常记录', 0, 0, 200)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO blocks (id, page_id, plain_text, is_deleted, updated_at) VALUES ('b1', 'p2', '今天学习云笔记加密原理', 0, 200)",
            [],
        )
        .unwrap();
        upsert_fts_entry(&conn, "b1", "p2", ENTITY_BLOCK, "今天学习云笔记加密原理").unwrap();
        conn.execute(
            "INSERT INTO attachments (id, page_id, block_id, original_name, is_deleted, created_at) VALUES ('a1', 'p2', 'b1', '云笔记设计.pdf', 0, 200)",
            [],
        )
        .unwrap();
        upsert_fts_entry(&conn, "a1", "p2", ENTITY_ATTACHMENT_NAME, "云笔记设计.pdf").unwrap();

        // Page 3: locked page
        conn.execute(
            "INSERT INTO pages (id, title, is_node_locked, is_deleted, updated_at) VALUES ('p3', '云笔记机密', 1, 0, 300)",
            [],
        )
        .unwrap();
        upsert_fts_entry(&conn, "p3", "p3", ENTITY_PAGE_TITLE, "云笔记机密").unwrap();

        // Page 4: deleted page
        conn.execute(
            "INSERT INTO pages (id, title, is_node_locked, is_deleted, updated_at) VALUES ('p4', '云笔记回收站', 0, 1, 400)",
            [],
        )
        .unwrap();
        upsert_fts_entry(&conn, "p4", "p4", ENTITY_PAGE_TITLE, "云笔记回收站").unwrap();

        let empty_unlocked = HashSet::new();

        // Search via pinyin initials `bj`, full pinyin `yunbiji`, and Chinese `笔记`
        for q_str in ["bj", "yunbiji", "笔记"] {
            let hits = search_connection(
                &conn,
                "ws1",
                &SearchQuery {
                    query: q_str.to_string(),
                    workspace_ids: None,
                    scope: SearchScope::All,
                    updated_since: None,
                    tag_ids: None,
                    limit: Some(10),
                },
                &empty_unlocked,
            )
            .unwrap();

            // Must exclude locked p3 and deleted p4
            assert_eq!(hits.len(), 3, "query={q_str} hits={hits:?}");
            // Weight order: page_title (3.0) > attachment_name (1.5) > block (1.0)
            assert_eq!(hits[0].entity_type, ENTITY_PAGE_TITLE, "query={q_str}");
            assert_eq!(hits[1].entity_type, ENTITY_ATTACHMENT_NAME, "query={q_str}");
            assert_eq!(hits[2].entity_type, ENTITY_BLOCK, "query={q_str}");
        }

        // Unlock p3 -> should now appear
        let mut unlocked = HashSet::new();
        unlocked.insert("p3".to_string());
        let hits = search_connection(
            &conn,
            "ws1",
            &SearchQuery {
                query: "ybj".to_string(),
                workspace_ids: None,
                scope: SearchScope::TitleOnly,
                updated_since: None,
                tag_ids: None,
                limit: Some(10),
            },
            &unlocked,
        )
        .unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().any(|h| h.page_id == "p3"));

        // Tag filter
        let hits = search_connection(
            &conn,
            "ws1",
            &SearchQuery {
                query: "yunbiji".to_string(),
                workspace_ids: None,
                scope: SearchScope::All,
                updated_since: None,
                tag_ids: Some(vec!["t_arch".to_string()]),
                limit: Some(10),
            },
            &unlocked,
        )
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page_id, "p1");
    }
}
