use cn_core::{
    AppError, BlockMutation, CheckedBlockMutationsInput, CreatePageInput, HlcClock, NodeType,
    PageDraft,
};
use cn_storage::VaultDb;
use tempfile::tempdir;

fn document(db: &VaultDb, clock: &HlcClock) -> String {
    db.create_page(
        &CreatePageInput {
            workspace_id: "ws".into(),
            parent_id: None,
            after_page_id: None,
            node_type: NodeType::Document,
            title: "Reliability".into(),
            icon: None,
            template_id: None,
            is_template: None,
        },
        clock,
    )
    .unwrap()
    .id
}

fn write(page: &str, changes: &[(&str, &str, Option<&str>)]) -> CheckedBlockMutationsInput {
    CheckedBlockMutationsInput {
        workspace_id: "ws".into(),
        page_id: page.into(),
        mutations: changes
            .iter()
            .map(|(id, text, _)| BlockMutation::UpsertBlock {
                id: id.to_string(),
                parent_id: None,
                order_key: id.to_string(),
                block_type: "paragraph".into(),
                plain_text: text.to_string(),
                content_json: serde_json::json!([{"type":"text","text":text}]).to_string(),
                props_json: "{}".into(),
            })
            .collect(),
        expected_hlcs: changes
            .iter()
            .map(|(id, _, hlc)| (id.to_string(), hlc.map(str::to_string)))
            .collect(),
        resolving_conflict: false,
    }
}

#[test]
fn independent_sessions_compare_every_block_before_writing_any_and_retry_idempotently() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("vault.db");
    let db = VaultDb::open(&path, "ws", &[17; 32]).unwrap();
    let peer = VaultDb::open(&path, "ws", &[17; 32]).unwrap();
    let a = HlcClock::new("server");
    let b = HlcClock::new("server");
    let page = document(&db, &a);
    let start = db
        .apply_checked_block_mutations(&write(&page, &[("a", "1", None), ("b", "2", None)]), &a)
        .unwrap();
    let versions = &start.block_hlcs;
    let edit = write(&page, &[("a", "3", Some(&versions["a"]))]);
    let saved = db.apply_checked_block_mutations(&edit, &a).unwrap();
    let count = db.count_unpushed_ops().unwrap();
    let stale = write(
        &page,
        &[
            ("b", "4", Some(&versions["b"])),
            ("a", "5", Some(&versions["a"])),
        ],
    );
    assert!(matches!(
        peer.apply_checked_block_mutations(&stale, &b),
        Err(AppError::BlockConflict)
    ));
    let retry = peer.apply_checked_block_mutations(&edit, &b).unwrap();
    assert_eq!(retry.applied_count, 0);
    assert_eq!(retry.block_hlcs, saved.block_hlcs);
    assert_eq!(db.count_unpushed_ops().unwrap(), count);
    let current = peer.get_page_blocks(&page).unwrap();
    assert_eq!(current.blocks[0].plain_text, "3");
    assert_eq!(current.blocks[1].plain_text, "2");
    assert_eq!(
        db.list_page_snapshots(&page).unwrap()[0].snapshot_reason,
        "auto"
    );
    peer.apply_checked_block_mutations(&write(&page, &[("b", "4", Some(&versions["b"]))]), &b)
        .unwrap();
    let mut merge = write(&page, &[("a", "5", Some(&saved.block_hlcs["a"]))]);
    merge.resolving_conflict = true;
    peer.apply_checked_block_mutations(&merge, &b).unwrap();
    let snap = db.list_page_snapshots(&page).unwrap().remove(0);
    assert_eq!(snap.snapshot_reason, "conflict_backup");
    assert_eq!(
        db.get_snapshot_blocks(&page, &snap.id).unwrap()[0].plain_text,
        "3"
    );
    let mut delete = edit.clone();
    delete.mutations = vec![BlockMutation::DeleteBlock { id: "a".into() }];
    assert!(matches!(
        db.apply_checked_block_mutations(&delete, &a),
        Err(AppError::BlockConflict)
    ));
    delete.mutations = vec![BlockMutation::MoveBlock {
        id: "a".into(),
        new_parent_id: None,
        new_order_key: "z".into(),
    }];
    assert!(matches!(
        db.apply_checked_block_mutations(&delete, &a),
        Err(AppError::BlockConflict)
    ));
    delete.page_id = document(&db, &a);
    assert!(db.apply_checked_block_mutations(&delete, &a).is_err());
}

#[test]
fn stale_history_confirmation_never_overwrites_a_remote_edit_or_addition() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("history.db");
    let db = VaultDb::open(&path, "ws", &[28; 32]).unwrap();
    let peer = VaultDb::open(&path, "ws", &[28; 32]).unwrap();
    let clock = HlcClock::new("history");
    let remote = HlcClock::new("other");
    let page = document(&db, &clock);
    let snapshot = db.create_page_snapshot(&page, "manual").unwrap();
    let preview = db
        .apply_checked_block_mutations(&write(&page, &[("a", "V2", None)]), &clock)
        .unwrap()
        .block_hlcs;
    let edit = peer
        .apply_checked_block_mutations(&write(&page, &[("a", "V3", Some(&preview["a"]))]), &remote)
        .unwrap();
    assert!(matches!(
        db.restore_checked_page_snapshot(&page, &snapshot.id, &preview, &clock),
        Err(AppError::BlockConflict)
    ));
    let extra = peer
        .apply_checked_block_mutations(&write(&page, &[("b", "inserted", None)]), &remote)
        .unwrap();
    let ops = db.count_unpushed_ops().unwrap();
    assert!(matches!(
        db.restore_checked_page_snapshot(&page, &snapshot.id, &edit.block_hlcs, &clock),
        Err(AppError::BlockConflict)
    ));
    let mut current = edit.block_hlcs;
    current.extend(extra.block_hlcs);
    assert!(db
        .restore_checked_page_snapshot("other", &snapshot.id, &current, &clock)
        .is_err());
    assert_eq!(db.count_unpushed_ops().unwrap(), ops);
    assert_eq!(db.list_page_snapshots(&page).unwrap().len(), 1);
    assert_eq!(
        db.get_page_blocks(&page).unwrap().blocks[0].plain_text,
        "V3"
    );
    assert!(db
        .restore_checked_page_snapshot(&page, &snapshot.id, &current, &clock)
        .unwrap()
        .blocks
        .is_empty());
    let backup = db.list_page_snapshots(&page).unwrap().remove(0);
    assert_eq!(backup.snapshot_reason, "before_restore");
    assert_eq!(db.get_snapshot_blocks(&page, &backup.id).unwrap().len(), 2);
}

#[test]
fn stale_moves_and_orphans_are_rejected_atomically() {
    let dir = tempdir().unwrap();
    let db = VaultDb::open(dir.path().join("vault.db"), "ws", &[17; 32]).unwrap();
    let clock = HlcClock::new("tree");
    let page = document(&db, &clock);
    let apply =
        |request: &CheckedBlockMutationsInput| db.apply_checked_block_mutations(request, &clock);
    let mut child = write(&page, &[("c", "child", None)]);
    if let BlockMutation::UpsertBlock { parent_id, .. } = &mut child.mutations[0] {
        *parent_id = Some("p".into());
    }
    assert!(matches!(apply(&child), Err(AppError::BlockConflict)));
    let first = apply(&write(&page, &[("p", "parent", None)])).unwrap();
    let mut reposition = write(&page, &[("p", "", Some(&first.block_hlcs["p"]))]);
    reposition.mutations[0] = BlockMutation::MoveBlock {
        id: "p".into(),
        new_parent_id: None,
        new_order_key: "z".into(),
    };
    let moved = apply(&reposition).unwrap();
    let mut remote = write(&page, &[("p", "peer edit", Some(&moved.block_hlcs["p"]))]);
    if let BlockMutation::UpsertBlock { order_key, .. } = &mut remote.mutations[0] {
        *order_key = "z".into();
    }
    let latest = apply(&remote).unwrap();
    assert!(matches!(apply(&reposition), Err(AppError::BlockConflict)));
    let inserted = apply(&child).unwrap();
    let mut delete = write(&page, &[("p", "", Some(&latest.block_hlcs["p"]))]);
    delete.mutations[0] = BlockMutation::DeleteBlock { id: "p".into() };
    assert!(matches!(apply(&delete), Err(AppError::BlockConflict)));
    assert_eq!(db.get_page_blocks(&page).unwrap().blocks.len(), 2);
    let mut cycle = delete.clone();
    cycle.mutations[0] = BlockMutation::MoveBlock {
        id: "p".into(),
        new_parent_id: Some("c".into()),
        new_order_key: "z".into(),
    };
    assert!(matches!(apply(&cycle), Err(AppError::BlockConflict)));
    delete
        .expected_hlcs
        .insert("c".into(), Some(inserted.block_hlcs["c"].clone()));
    delete
        .mutations
        .push(BlockMutation::DeleteBlock { id: "c".into() });
    assert_eq!(apply(&delete).unwrap().applied_count, 2);
    assert!(matches!(apply(&child), Err(AppError::BlockConflict)));
    let mut undo = write(&page, &[("never-saved", "", None)]);
    undo.mutations[0] = BlockMutation::DeleteBlock {
        id: "never-saved".into(),
    };
    assert_eq!(apply(&undo).unwrap().applied_count, 0);
}

#[test]
fn restore_keeps_current_version_and_copy_gets_independent_ids() {
    let dir = tempdir().unwrap();
    let db = VaultDb::open(dir.path().join("vault.db"), "ws", &[17; 32]).unwrap();
    let clock = HlcClock::new("history");
    let page = document(&db, &clock);
    let v1 = db
        .apply_checked_block_mutations(&write(&page, &[("a", "V1", None)]), &clock)
        .unwrap();
    let snapshot = db.create_page_snapshot(&page, "manual").unwrap();
    db.apply_checked_block_mutations(
        &write(
            &page,
            &[("a", "V2", Some(&v1.block_hlcs["a"])), ("b", "new", None)],
        ),
        &clock,
    )
    .unwrap();
    let copy = db.copy_snapshot(&page, &snapshot.id, &clock).unwrap();
    assert_ne!(db.get_page_blocks(&copy.id).unwrap().blocks[0].id, "a");
    assert_eq!(db.get_page_blocks(&page).unwrap().blocks.len(), 2);
    assert_eq!(
        db.restore_page_snapshot(&snapshot.id, &clock)
            .unwrap()
            .blocks[0]
            .plain_text,
        "V1"
    );
    let snapshots = db.list_page_snapshots(&page).unwrap();
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0].snapshot_reason, "before_restore");
    let undone = db.restore_page_snapshot(&snapshots[0].id, &clock).unwrap();
    assert_eq!(undone.blocks.len(), 2);
    assert_eq!(undone.blocks[0].plain_text, "V2");
}

#[test]
fn library_search_history_is_bounded_local_and_clearable() {
    let dir = tempdir().unwrap();
    let db = VaultDb::open(dir.path().join("vault.db"), "ws", &[17; 32]).unwrap();
    for i in 0..12 {
        db.search_history(Some(&format!("query-{i}"))).unwrap();
    }
    let history = db.search_history(Some("query-3")).unwrap();
    assert_eq!(history.len(), 10);
    assert_eq!(history[0], "query-3");
    assert_eq!(db.search_history(None).unwrap(), history);
    assert!(db.search_history(Some("")).unwrap().is_empty());
    assert_eq!(db.count_unpushed_ops().unwrap(), 0);
}

#[test]
fn encrypted_drafts_survive_restart_are_client_scoped_and_never_synced() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("vault.db");
    let db = VaultDb::open(&path, "ws", &[17; 32]).unwrap();
    let clock = HlcClock::new("draft");
    let page = document(&db, &clock);
    let n = db.count_unpushed_ops().unwrap();
    let mut draft = PageDraft {
        id: "a".into(),
        base_hlc: "v1".into(),
        doc_json: r#"{"type":"doc","content":[{"type":"text","text":"draft-canary-123456"}]}"#
            .into(),
    };
    db.save_page_draft(&page, "left", &draft).unwrap();
    draft.id = "b".into();
    db.save_page_draft(&page, "left", &draft).unwrap();
    db.delete_page_draft(&page, "left", "a").unwrap();
    assert_eq!(db.count_unpushed_ops().unwrap(), n);
    drop(db);
    assert!(!String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("draft-canary"));
    let db = VaultDb::open(path, "ws", &[17; 32]).unwrap();
    assert!(db.get_page_draft(&page, "right").unwrap().is_none());
    assert_eq!(db.get_page_draft(&page, "left").unwrap().unwrap().id, "b");
    db.delete_page_draft(&page, "left", "b").unwrap();
    assert!(db.get_page_draft(&page, "left").unwrap().is_none());
    let x = db.upsert_tag(None, "x", "blue", &clock).unwrap();
    let y = db.upsert_tag(None, "y", "green", &clock).unwrap();
    db.change_page_tag(&page, &x.id, true, &clock).unwrap();
    db.change_page_tag(&page, &y.id, true, &clock).unwrap();
    assert_eq!(db.list_page_tags().unwrap()[&page].len(), 2);
    db.change_page_tag(&page, &y.id, false, &clock).unwrap();
    assert_eq!(db.get_page_tags(&page).unwrap()[0].id, x.id);
}
