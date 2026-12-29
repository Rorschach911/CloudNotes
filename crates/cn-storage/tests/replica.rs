use cn_core::{
    new_id, BlockMutation, CreateDatabaseInput, CreatePageInput, HlcClock, NodeType,
    UpdateDatabaseRowInput, UpdatePageMetaInput,
};
use cn_storage::VaultDb;
use serde_json::json;
use tempfile::TempDir;

struct Peer {
    db: VaultDb,
    clock: HlcClock,
}

impl Peer {
    fn new(root: &TempDir, id: &str) -> Self {
        let db = VaultDb::open(root.path().join(id), "ws", &[13; 32]).unwrap();
        Self {
            db,
            clock: HlcClock::new(id),
        }
    }
    fn sync(&self, server: &Peer) -> usize {
        let mut conflicts = 0;
        for _ in 0..30 {
            let request = self.db.replica_request().unwrap();
            let reply = server.db.replica_exchange(&request, &server.clock).unwrap();
            conflicts += reply.conflicts;
            if !self
                .db
                .replica_accept(&request, &reply, &self.clock)
                .unwrap()
            {
                assert_eq!(self.db.count_unpushed_ops().unwrap(), 0);
                return conflicts;
            }
        }
        panic!("never converged")
    }
    fn create(&self, title: &str, parent: Option<String>) -> String {
        self.db
            .create_page(
                &CreatePageInput {
                    workspace_id: "ws".into(),
                    parent_id: parent,
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: title.to_string(),
                    icon: None,
                    template_id: None,
                    is_template: None,
                },
                &self.clock,
            )
            .unwrap()
            .id
    }
    fn lock(&self, id: &str, lock: bool) {
        self.db
            .update_page_meta(
                &UpdatePageMetaInput {
                    workspace_id: "ws".into(),
                    page_id: id.to_string(),
                    title: None,
                    icon: None,
                    cover_json: None,
                    page_props: None,
                    is_favorite: None,
                    is_template: None,
                    is_node_locked: Some(lock),
                    node_lock_meta_json: Some(lock.then(|| "secret-lock".into())),
                },
                &self.clock,
            )
            .unwrap();
    }
    fn update(&self, p: &str, id: &str, body: &str) {
        self.db
            .apply_block_mutations(p, &[mutation(id, body)], &self.clock)
            .unwrap();
    }
    fn text(&self, p: &str) -> String {
        self.db
            .get_page_blocks(p)
            .unwrap()
            .blocks
            .into_iter()
            .map(|b| b.plain_text)
            .collect::<Vec<_>>()
            .join(" ")
    }
}
fn mutation(id: &str, text: &str) -> BlockMutation {
    BlockMutation::UpsertBlock {
        id: id.to_string(),
        parent_id: None,
        order_key: format!("V{id}"),
        block_type: "paragraph".into(),
        props_json: "{}".into(),
        content_json: "[]".into(),
        plain_text: text.into(),
    }
}

#[test]
fn replica_bootstrap_and_purge_are_filtered_and_backups_portable() {
    let root = tempfile::tempdir().unwrap();
    let server = Peer::new(&root, "server");
    let client = Peer::new(&root, "client");
    let parent = server.create("secret-parent", None);
    let child = server.create("secret-child", Some(parent.clone()));
    server.update(&child, "child", "secret-body");
    server.lock(&parent, true);
    let p = server.create("trash", None);
    server.update(&p, "b", "archive");
    server.db.create_page_snapshot(&p, "manual").unwrap();
    let tag = server
        .db
        .upsert_tag(None, "label", "red", &server.clock)
        .unwrap();
    server
        .db
        .set_page_tags(&p, &[tag.id], &server.clock)
        .unwrap();
    server.db.trash_page(&p, &server.clock).unwrap();
    server
        .db
        .set_kv("local.token", "secret-token", &server.clock)
        .unwrap();
    server
        .db
        .set_kv("sync.state.local", "secret-config", &server.clock)
        .unwrap();
    let bootstrap = client.db.replica_request().unwrap();
    let reply = server
        .db
        .replica_exchange(&bootstrap, &server.clock)
        .unwrap();
    assert!(!serde_json::to_string(&reply).unwrap().contains("secret"));
    assert!(!client
        .db
        .replica_accept(&bootstrap, &reply, &client.clock)
        .unwrap());
    assert!(client.db.get_page_meta(&child).is_err());
    assert_eq!(client.db.list_trash().unwrap()[0].id, p);
    assert_eq!(client.db.get_page_tags(&p).unwrap()[0].name, "label");
    client.db.create_page_snapshot(&p, "manual").unwrap();
    server.db.purge_trash(None, &server.clock).unwrap();
    server.lock(&parent, false);
    client.sync(&server);
    assert_eq!(client.text(&child), "secret-body");
    assert!(client.db.get_page_meta(&p).is_err());
    assert!(client.db.list_page_snapshots(&p).unwrap().is_empty());
    server.lock(&parent, true);
    client.sync(&server);
    assert!(client.db.get_page_meta(&child).is_err());
    client.db.init_replica_history().unwrap();
    for (src, name) in [(&server, "server-backup"), (&client, "client-backup")] {
        let dest = root.path().join(name);
        src.db.online_backup_to(&dest).unwrap();
        VaultDb::open(&dest, "ws", &[13; 32])
            .unwrap()
            .verify_backup_db()
            .unwrap();
    }
}

#[test]
fn replica_conflicts_retry_and_in_flight_edits() {
    let root = tempfile::tempdir().unwrap();
    let server = Peer::new(&root, "server");
    let a = Peer::new(&root, "a");
    let b = Peer::new(&root, "b");
    let p = server.create("doc", None);
    server.update(&p, "body", "base");
    a.sync(&server);
    b.sync(&server);
    a.update(&p, "body", "offline-a");
    b.update(&p, "body", "offline-b");
    a.sync(&server);
    let req = b.db.replica_request().unwrap();
    let first = server.db.replica_exchange(&req, &server.clock).unwrap();
    assert_eq!(first.conflicts, 1);
    let retry = server.db.replica_exchange(&req, &server.clock).unwrap();
    assert_eq!(retry.conflicts, 0);
    b.update(&p, "new", "inflight");
    assert!(b.db.replica_accept(&req, &retry, &b.clock).unwrap());
    assert_eq!(b.db.count_unpushed_ops().unwrap(), 1);
    b.sync(&server);
    a.sync(&server);
    for peer in [&a, &b, &server] {
        let text = peer.text(&p);
        for expected in ["offline-a", "offline-b", "inflight"] {
            assert!(text.contains(expected), "{text}");
        }
        assert_eq!(peer.db.list_sync_conflicts().unwrap().len(), 1);
    }
    assert!(server
        .db
        .list_page_snapshots(&p)
        .unwrap()
        .iter()
        .any(|v| v.snapshot_reason == "auto"));
    assert!(server
        .db
        .replica_exchange(&a.db.replica_request().unwrap(), &server.clock)
        .unwrap()
        .ops
        .is_empty());
    let mut replay = req.clone();
    replay.ops[0].payload_json = "{}".into();
    assert!(server.db.replica_exchange(&replay, &server.clock).is_err());
}

#[test]
fn replica_soft_delete_edit_races_are_visible_in_either_order() {
    let root = tempfile::tempdir().unwrap();
    let s = Peer::new(&root, "server");
    let a = Peer::new(&root, "a");
    let b = Peer::new(&root, "b");
    for delete_first in [true, false] {
        let p = s.create("race", None);
        let block = new_id();
        s.update(&p, &block, "before");
        a.sync(&s);
        b.sync(&s);
        a.db.trash_page(&p, &a.clock).unwrap();
        b.update(&p, &block, "after");
        if delete_first {
            a.sync(&s);
            b.sync(&s);
        } else {
            b.sync(&s);
            a.sync(&s);
        }
        a.sync(&s);
        b.sync(&s);
        for peer in [&a, &b, &s] {
            assert!(!peer.db.get_page_meta(&p).unwrap().is_deleted);
            assert!(peer.text(&p).contains("after"));
            assert!(peer
                .db
                .list_sync_conflicts()
                .unwrap()
                .iter()
                .any(|c| c.page_id == p));
        }
    }
}

#[test]
fn replica_pages_large_outboxes_and_rolls_back_forged_writes() {
    let root = tempfile::tempdir().unwrap();
    let s = Peer::new(&root, "server");
    let a = Peer::new(&root, "a");
    let b = Peer::new(&root, "b");
    a.sync(&s);
    let page = a.create("many", None);
    let ops = (0..540)
        .map(|i| mutation(&i.to_string(), "ok"))
        .collect::<Vec<_>>();
    a.db.apply_block_mutations(&page, &ops, &a.clock).unwrap();
    let mut req = a.db.replica_request().unwrap();
    assert!(req.ops.len() < ops.len());
    req.ops[1].entity_type = "kv".to_owned();
    req.ops[1].entity_id = "local.key".to_owned();
    assert!(s.db.replica_exchange(&req, &s.clock).is_err());
    assert!(s.db.get_page_meta(&page).is_err());
    let other = VaultDb::open(root.path().join("other"), "other", &[9; 32]).unwrap();
    assert!(s
        .db
        .replica_exchange(&other.replica_request().unwrap(), &s.clock)
        .is_err());
    a.sync(&s);
    b.sync(&s);
    assert_eq!(b.db.get_page_blocks(&page).unwrap().blocks.len(), ops.len());
    assert_eq!(b.db.count_unpushed_ops().unwrap(), 0);
}

#[test]
fn replica_concurrent_cells_keep_alternatives_and_workspace_state_round_trips() {
    let root = tempfile::tempdir().unwrap();
    let server = Peer::new(&root, "server");
    let a = Peer::new(&root, "a");
    let b = Peer::new(&root, "b");
    a.sync(&server);
    let full =
        a.db.create_database(
            &CreateDatabaseInput {
                workspace_id: "ws".into(),
                title: "table".into(),
                parent_id: None,
                page_id: None,
                icon: None,
                description: None,
                is_inline: false,
                auto_id_prefix: None,
            },
            &a.clock,
        )
        .unwrap();
    let key = format!("canvas.{}", full.database.page_id.as_ref().unwrap());
    a.db.set_kv(&key, "[1,2]", &a.clock).unwrap();
    a.db.update_workbench_preferences(&Default::default(), &a.clock)
        .unwrap();
    a.sync(&server);
    b.sync(&server);
    assert_eq!(b.db.get_kv(&key).unwrap().unwrap(), "[1,2]");
    assert!(b.db.get_kv("workbench.preferences.v1").unwrap().is_some());
    let field = &full.fields.iter().find(|f| !f.is_primary).unwrap().id;
    let row = &full.rows[0];
    for (peer, label) in [(&a, "Alice"), (&b, "Bob")] {
        peer.db
            .update_database_row(
                &UpdateDatabaseRowInput {
                    workspace_id: "ws".into(),
                    database_id: full.database.id.clone(),
                    row_id: row.id.clone(),
                    title: None,
                    expected_title: None,
                    icon: None,
                    order_key: None,
                    changed_field_id: None,
                    values_json: Some(json!({field:label}).to_string()),
                    expected_value_json: None,
                    resolve_cell_hlcs: None,
                },
                &peer.clock,
            )
            .unwrap();
    }
    a.sync(&server);
    b.sync(&server);
    a.sync(&server);
    for peer in [&a, &b, &server] {
        let current = peer
            .db
            .get_row_database_context(&row.page_id)
            .unwrap()
            .unwrap()
            .row;
        let copies = current.cell_conflicts_json.unwrap();
        assert!(
            copies.contains("Alice") && copies.contains("Bob"),
            "{copies}"
        );
    }
}

#[test]
fn permanent_delete_never_resurrects_page_or_stalls_unsent_edits() {
    let root = tempfile::tempdir().unwrap();
    let server = Peer::new(&root, "server");
    let a = Peer::new(&root, "a");
    let b = Peer::new(&root, "b");
    let page = server.create("purged", None);
    server.update(&page, "x", "old");
    server.update(&page, "y", "must-not-return");
    a.sync(&server);
    a.update(&page, "x", "saved edit");
    a.update(&page, "z", "new edit");
    let independent = a.create("still syncs", None);
    server.db.trash_page(&page, &server.clock).unwrap();
    server.db.purge_trash(None, &server.clock).unwrap();
    assert!(a.sync(&server) > 0);
    b.sync(&server);
    for peer in [&server, &a, &b] {
        assert!(peer.db.get_page_meta(&page).is_err());
        assert!(peer.db.get_page_meta(&independent).is_ok());
        let conflict = peer.db.list_sync_conflicts().unwrap().remove(0);
        let text = peer.text(&conflict.page_id);
        assert!(text.contains("saved edit") && text.contains("new edit"));
        assert!(!text.contains("must-not-return"));
    }
}

#[test]
fn duplicate_tag_names_do_not_stall_other_changes() {
    let root = tempfile::tempdir().unwrap();
    let server = Peer::new(&root, "server");
    let a = Peer::new(&root, "a");
    let b = Peer::new(&root, "b");
    a.sync(&server);
    b.sync(&server);
    for peer in [&a, &b] {
        peer.db
            .upsert_tag(None, "shared name", "red", &peer.clock)
            .unwrap();
    }
    a.sync(&server);
    b.sync(&server);
    a.sync(&server);
    for peer in [&a, &b] {
        assert_eq!(
            json!(peer.db.list_tags().unwrap()),
            json!(server.db.list_tags().unwrap())
        );
        assert_eq!(peer.db.list_tags().unwrap().len(), 2);
    }
}

#[test]
fn database_row_deletion_and_cell_edit_keep_live_record_in_both_orders() {
    let root = tempfile::tempdir().unwrap();
    let server = Peer::new(&root, "server");
    let a = Peer::new(&root, "a");
    let b = Peer::new(&root, "b");
    for delete_first in [false, true] {
        let full = server
            .db
            .create_database(
                &CreateDatabaseInput {
                    workspace_id: "ws".into(),
                    title: "table".into(),
                    parent_id: None,
                    page_id: None,
                    icon: None,
                    description: None,
                    is_inline: false,
                    auto_id_prefix: None,
                },
                &server.clock,
            )
            .unwrap();
        a.sync(&server);
        b.sync(&server);
        let row = &full.rows[0];
        let field = &full.fields.iter().find(|f| !f.is_primary).unwrap().id;
        a.db.delete_database_row(&full.database.id, &row.id, &a.clock)
            .unwrap();
        b.db.update_database_row(
            &UpdateDatabaseRowInput {
                workspace_id: "ws".into(),
                database_id: full.database.id.clone(),
                row_id: row.id.clone(),
                title: None,
                expected_title: None,
                icon: None,
                order_key: None,
                changed_field_id: None,
                values_json: Some(json!({field:"preserve me"}).to_string()),
                expected_value_json: None,
                resolve_cell_hlcs: None,
            },
            &b.clock,
        )
        .unwrap();
        if delete_first {
            a.sync(&server);
            b.sync(&server);
        } else {
            b.sync(&server);
            a.sync(&server);
        }
        a.sync(&server);
        b.sync(&server);
        for peer in [&a, &b, &server] {
            let current = peer
                .db
                .get_row_database_context(&row.page_id)
                .unwrap()
                .unwrap()
                .row;
            assert!(current.values_json.contains("preserve me"));
            assert!(!peer.db.get_page_meta(&row.page_id).unwrap().is_deleted);
        }
    }
}

#[test]
fn rejects_forged_ownership_clock_lock_and_purge_while_preserving_the_outbox() {
    let root = tempfile::tempdir().unwrap();
    let server = Peer::new(&root, "server");
    let a = Peer::new(&root, "a");
    let exposed = server.create("available", None);
    let private = server.create("sensitive", None);
    server.update(&exposed, "body", "before");
    server.update(&private, "hidden", "secret");
    server.lock(&private, true);
    a.sync(&server);
    a.update(&exposed, "body", "unsent");
    let request = a.db.replica_request().unwrap();
    let malformed = |f: fn(&mut cn_storage::SyncOpRecord, &mut serde_json::Value)| {
        let mut bad = request.clone();
        let op = &mut bad.ops[0];
        let mut payload = serde_json::from_str(&op.payload_json).unwrap();
        f(op, &mut payload);
        op.payload_json = payload.to_string();
        assert!(server.db.replica_exchange(&bad, &server.clock).is_err());
    };
    malformed(|op, v| {
        op.entity_id = "hidden".into();
        v["id"] = json!("hidden");
    });
    malformed(|op, v| {
        op.hlc = "ffffffffffff-ffff-a".into();
        v["hlc"] = json!(op.hlc);
    });
    malformed(|op, v| {
        op.entity_type = "page".into();
        op.entity_id = v["page_id"].as_str().unwrap().to_string();
        op.op_type = "delete".into();
        v["id"] = json!(op.entity_id);
        v["purged"] = json!(true);
    });
    malformed(|_, v| {
        v["parent_id"] = json!("body");
    });
    let mut forged = request.clone();
    let mut v: serde_json::Value = serde_json::from_str(&forged.ops[0].payload_json).unwrap();
    v["page_id"] = json!(&private);
    forged.ops[0].payload_json = v.to_string();
    assert!(server.db.replica_exchange(&forged, &server.clock).is_err());
    server.lock(&exposed, true);
    assert!(server.db.replica_exchange(&request, &server.clock).is_err());
    assert_eq!(a.db.count_unpushed_ops().unwrap(), 1);
    server.lock(&exposed, false);
    a.sync(&server);
    assert_eq!(server.text(&exposed), "unsent");
}
