use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::{TimeZone, Utc};
use cn_core::{
    new_id, BlockMutation, CreatePageInput, HlcClock, KeyMode, MovePageInput, NodeType,
    SyncConfigInput, SyncProviderKind, UpdatePageMetaInput,
};
use cn_crypto::{generate_recovery_words, KdfParams, VaultKeys, VaultMeta};
use cn_storage::{
    blob_file_path, ensure_workspace_layout, key_between, CnCryptoBlobCipher, VaultDb,
};
use cn_sync::{
    load_sync_config, parse_list_objects_v2_xml, parse_propfind_xml, save_sync_config,
    sign_v4_with_timestamp, MockTransport, SyncEngine, SyncEngineOptions,
};
use tempfile::TempDir;

struct TestDevice {
    _tmp: TempDir,
    ws_dir: PathBuf,
    db: VaultDb,
    clock: HlcClock,
    engine: SyncEngine,
    cipher: CnCryptoBlobCipher,
}

impl TestDevice {
    fn new(
        workspace_id: &str,
        device_id: &str,
        meta: &VaultMeta,
        keys: Arc<VaultKeys>,
        transport: Arc<MockTransport>,
        lazy_attachments: bool,
    ) -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let ws_dir = tmp.path().join(workspace_id);
        ensure_workspace_layout(&ws_dir).expect("workspace layout");
        meta.save_atomic(ws_dir.join("vault.meta"))
            .expect("save vault.meta");
        let db = VaultDb::open(ws_dir.join("vault.db"), workspace_id, &keys.db_key)
            .expect("open sqlcipher db");
        let clock = HlcClock::new(device_id);
        let cipher = CnCryptoBlobCipher::new(Arc::clone(&keys));
        let engine = SyncEngine::new(
            workspace_id,
            &ws_dir,
            device_id,
            keys,
            transport,
            SyncEngineOptions {
                prefix: Some("personal-cloud".into()),
                lazy_attachments,
                wifi_only_attachments: false,
                auto_snapshot_every_packs: None,
            },
        )
        .expect("create sync engine");
        Self {
            _tmp: tmp,
            ws_dir,
            db,
            clock,
            engine,
            cipher,
        }
    }

    async fn sync(&self) -> cn_core::SyncReport {
        self.engine
            .push_and_pull(&self.db, &self.clock)
            .await
            .expect("push_and_pull")
    }
}

fn create_test_vault(workspace_id: &str) -> (VaultMeta, Arc<VaultKeys>) {
    let words = generate_recovery_words().unwrap();
    // Lightweight KDF parameters for fast test execution
    let fast_kdf = KdfParams::fast_for_tests();
    let (meta, keys) = VaultMeta::create_new(
        workspace_id,
        KeyMode::SharedMaster,
        "TestMasterPass#2026",
        &words,
        Some(fast_kdf),
    )
    .unwrap();
    (meta, Arc::new(keys))
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[tokio::test]
async fn multiview_database_delta_snapshot_and_concurrent_cell_edits() {
    use cn_core::{
        CreateDatabaseInput, CreateDatabaseRowInput, DatabaseFullData, UpdateDatabaseFieldInput,
        UpdateDatabaseInput, UpdateDatabaseRowInput, UpdateDatabaseViewInput,
    };
    use serde_json::{json, Value};
    let ws = "ws_tables";
    let (meta, keys) = create_test_vault(ws);
    let remote = Arc::new(MockTransport::new());
    let device = |id| TestDevice::new(ws, id, &meta, keys.clone(), remote.clone(), false);
    let a = device("desktop");
    let b = device("mobile");
    let create = |is_inline| {
        a.db.create_database(
            &CreateDatabaseInput {
                workspace_id: ws.into(), parent_id: None, page_id: None,
                title: "项目看板".into(), icon: None, description: None, is_inline,
                auto_id_prefix: Some("TASK-".into()),
            },
            &a.clock,
        ).unwrap()
    };
    let initial = create(false);
    assert_eq!((initial.fields.len(), initial.views.len(), initial.rows.len()), (7, 4, 2));
    let id = &initial.database.id;
    let page = initial.database.page_id.as_deref().unwrap();
    let check = |dev: &TestDevice, expected: &DatabaseFullData| {
        let actual = dev.db.get_database(&expected.database.id).unwrap();
        assert_eq!(json!(actual), json!(expected));
        for row in &actual.rows {
            let context = dev.db.get_row_database_context(&row.page_id).unwrap().unwrap();
            assert_eq!(context.row.id, row.id);
            assert_eq!(context.database.id, expected.database.id);
        }
    };
    assert!(a.db.count_unpushed_ops().unwrap() > 0);
    let inline = create(true);
    let tag = a.db.upsert_tag(None, "标签", "blue", &a.clock).unwrap();
    a.db.set_page_tags(page, &[tag.id.clone()], &a.clock).unwrap();
    a.sync().await;
    b.sync().await;
    check(&b, &initial);
    check(&b, &inline);
    assert_eq!(b.db.count_unpushed_ops().unwrap(), 0);

    let row = &initial.rows[0];
    let edit = |dev: &TestDevice, index: usize, value: Value| {
        let mut values: Value = serde_json::from_str(&row.values_json).unwrap();
        values[&initial.fields[index].id] = value;
        dev.db.update_database_row(&UpdateDatabaseRowInput {
            expected_title: None,
            changed_field_id: None, expected_value_json: None, resolve_cell_hlcs: None,
            workspace_id: ws.into(), database_id: id.clone(), row_id: row.id.clone(),
            title: None, icon: None, order_key: None, values_json: Some(values.to_string()),
        }, &dev.clock).unwrap();
    };
    edit(&a, 1, json!("done"));
    edit(&b, 6, json!(42));
    b.db.update_database_field(&UpdateDatabaseFieldInput {
        workspace_id: ws.into(), database_id: id.clone(), field_id: initial.fields[1].id.clone(),
        name: Some("阶段".into()), field_type: None, order_key: None,
        options_json: None, width: Some(240), is_visible: None,
    }, &b.clock).unwrap();
    b.db.update_database_view(&UpdateDatabaseViewInput {
        workspace_id: ws.into(), database_id: id.clone(), view_id: initial.views[0].id.clone(),
        name: Some("总览".into()), view_type: None, order_key: None, config_json: None,
    }, &b.clock).unwrap();
    b.db.update_database(&UpdateDatabaseInput {
        expected_title: None, expected_description: None,
        workspace_id: ws.into(), database_id: id.clone(), title: Some("路线图".into()),
        description: None, auto_id_prefix: None, icon: None,
    }, &b.clock).unwrap();
    let add = |dev: &TestDevice| {
        dev.db.create_database_row(&CreateDatabaseRowInput {
            workspace_id: ws.into(), database_id: id.clone(), title: Some("新任务".into()),
            icon: None, values_json: None,
        }, &dev.clock).unwrap()
    };
    assert_eq!(add(&a).auto_id, 3);
    b.db.delete_database_field(id, &initial.fields[2].id, &b.clock).unwrap();
    b.db.delete_database_view(id, &initial.views[1].id, &b.clock).unwrap();
    b.db.delete_database_row(id, &initial.rows[1].id, &b.clock).unwrap();
    b.sync().await;
    a.sync().await;
    b.sync().await;
    let merged = a.db.get_database(id).unwrap();
    check(&b, &merged);
    assert_eq!(merged.database.title, "路线图");
    assert_eq!(merged.fields[1].name, "阶段");
    assert_eq!(merged.views[0].name, "总览");
    assert_eq!((merged.fields.len(), merged.views.len(), merged.rows.len()), (6, 3, 2));
    let values: Value = serde_json::from_str(&merged.rows[0].values_json).unwrap();
    assert_eq!(values[&initial.fields[1].id], "done");
    assert_eq!(values[&initial.fields[6].id], 42);
    assert_eq!(a.db.get_page_meta(page).unwrap().title, "路线图");

    // The relation, formula, aggregation and trigger definitions must survive
    // both the incremental journal and joining via a remote snapshot.
    let field = |field_type, options: Value| {
        a.db.create_database_field(&cn_core::CreateDatabaseFieldInput {
            workspace_id: ws.into(), database_id: id.clone(), name: "新属性".into(),
            field_type, options_json: Some(options.to_string()), width: None,
        }, &a.clock).unwrap()
    };
    let relation = field(cn_core::DatabaseFieldType::Relation, json!({ "targetDatabaseId": inline.database.id }));
    field(cn_core::DatabaseFieldType::Rollup, json!({ "relationFieldId": relation.id, "rollup": "count" }));
    field(cn_core::DatabaseFieldType::Formula, json!({ "formula": "[amount]*2" }));
    a.db.create_database_view(&cn_core::CreateDatabaseViewInput {
        workspace_id: ws.into(), database_id: id.clone(), name: "时间轴".into(),
        view_type: cn_core::DatabaseViewType::Timeline, config_json: Some(json!({
            "dateFieldId": initial.fields[4].id,
        }).to_string()),
    }, &a.clock).unwrap();
    let checkbox = &initial.fields[5].id;
    a.db.update_database_field(&UpdateDatabaseFieldInput {
        workspace_id: ws.into(), database_id: id.clone(), field_id: checkbox.clone(),
        name: None, field_type: None, order_key: None, width: None, is_visible: None,
        options_json: Some(json!({ "automation": {
            "checked": true, "targetFieldId": initial.fields[1].id, "value": "doing"
        }}).to_string()),
    }, &a.clock).unwrap();
    let patch = UpdateDatabaseRowInput {
        expected_title: None,
        workspace_id: ws.into(), database_id: id.clone(), row_id: row.id.clone(),
        title: None, icon: None, order_key: None,
        changed_field_id: Some(checkbox.clone()), expected_value_json: Some("false".into()),
        resolve_cell_hlcs: None,
        values_json: Some(json!({ checkbox: true }).to_string()),
    };
    let updated = a.db.update_database_row(&patch, &a.clock).unwrap();
    let values: Value = serde_json::from_str(&updated.values_json).unwrap();
    assert_eq!(values[&initial.fields[1].id], "doing");
    assert_eq!(values[&initial.fields[6].id], 42);
    assert!(a.db.update_database_row(&patch, &a.clock).is_err(), "stale cell edits must fail");
    a.sync().await;
    b.sync().await;
    let merged = a.db.get_database(id).unwrap();
    check(&b, &merged);

    a.engine.create_remote_snapshot(&a.db, &a.clock).await.unwrap();
    let c = device("laptop");
    c.engine.restore_from_remote_snapshot(&c.db, &c.clock).await.unwrap().unwrap();
    check(&c, &merged);
    check(&c, &inline);
    assert_eq!(c.db.get_page_tags(page).unwrap()[0].id, tag.id);
    assert_eq!(c.sync().await.pulled_ops, 0);
    let first = add(&c);
    let second = add(&a);
    assert_eq!((first.auto_id, second.auto_id), (4, 4));
    c.sync().await;
    a.sync().await;
    b.sync().await;
    c.sync().await;
    let after = a.db.get_database(id).unwrap();
    check(&b, &after);
    check(&c, &after);
    let labels: std::collections::HashSet<_> = after.rows.iter()
        .filter(|row| row.auto_id == 4)
        .map(|row| row.auto_id_suffix.as_ref().unwrap())
        .collect();
    assert_eq!(labels.len(), 2);
    assert!(after.rows.iter().filter(|row| row.auto_id < 4).all(|row| row.auto_id_suffix.is_none()));
    assert_eq!(add(&b).auto_id, 5);
}

#[tokio::test]
async fn three_offline_cell_values_survive_snapshot_and_checked_resolution() {
    use cn_core::{CreateDatabaseInput, UpdateDatabaseRowInput};
    use serde_json::{json, Value};
    let ws = "ws_cells";
    let (meta, keys) = create_test_vault(ws);
    let remote = Arc::new(MockTransport::new());
    let device = |id| TestDevice::new(ws, id, &meta, keys.clone(), remote.clone(), false);
    let a = device("desktop");
    let b = device("mobile");
    let c = device("laptop");
    let table = a.db.create_database(
        &CreateDatabaseInput {
            workspace_id: ws.into(), parent_id: None, page_id: None,
            title: "离线编辑".into(), icon: None, description: None,
            is_inline: false, auto_id_prefix: None,
        },
        &a.clock,
    ).unwrap();
    let id = &table.database.id;
    let field = &table.fields[6].id;
    let read = |dev: &TestDevice| dev.db.get_database(id).unwrap().rows.remove(0);
    let edit = |dev: &TestDevice, next: Value, versions: Option<Vec<String>>| {
        let row = read(dev);
        let values: Value = serde_json::from_str(&row.values_json).unwrap();
        dev.db.update_database_row(&UpdateDatabaseRowInput {
            expected_title: None,
            workspace_id: ws.into(), database_id: id.clone(), row_id: row.id,
            title: None, icon: None, order_key: None,
            changed_field_id: Some(field.clone()),
            expected_value_json: Some(values[field].to_string()),
            resolve_cell_hlcs: versions,
            values_json: Some(json!({field: next}).to_string()),
        }, &dev.clock)
    };
    let alternatives = |dev: &TestDevice| {
        let raw = read(dev).cell_conflicts_json.unwrap();
        let cells: Value = serde_json::from_str(&raw).unwrap();
        cells[field].as_object().unwrap().clone()
    };
    a.sync().await;
    b.sync().await;
    c.sync().await;
    edit(&a, json!(111), None).unwrap();
    edit(&a, json!(112), None).unwrap();
    edit(&b, json!(222), None).unwrap();
    edit(&c, Value::Null, None).unwrap();
    a.sync().await;
    b.sync().await;
    let two = alternatives(&b);
    assert_eq!(two.len(), 2);
    assert!(edit(&b, json!(999), None).is_err());
    c.sync().await;
    a.sync().await;
    b.sync().await;
    let all = alternatives(&a);
    assert_eq!(all, alternatives(&b));
    assert_eq!(all, alternatives(&c));
    assert_eq!(all.len(), 3);
    for expected in [json!(112), json!(222), Value::Null] {
        assert!(all.values().any(|v| *v == expected));
    }
    assert!(edit(&a, json!(222), Some(two.keys().cloned().collect())).is_err());
    a.engine.create_remote_snapshot(&a.db, &a.clock).await.unwrap();
    let d = device("tablet");
    d.engine.restore_from_remote_snapshot(&d.db, &d.clock).await.unwrap().unwrap();
    assert_eq!(alternatives(&d), all);
    edit(&d, json!(222), Some(all.keys().cloned().collect())).unwrap();
    d.sync().await;
    for dev in [&a, &b, &c] {
        dev.sync().await;
        // Even a stale snapshot must not bring back acknowledged candidates.
        dev.engine.restore_from_remote_snapshot(&dev.db, &dev.clock).await.unwrap();
        let row = read(dev);
        assert!(row.cell_conflicts_json.is_none());
        assert_eq!(serde_json::from_str::<Value>(&row.values_json).unwrap()[field], 222);
    }
}

/// Canonical snapshot of visible workspace state for cross-device convergence assertions.
#[derive(Debug, PartialEq, Eq)]
struct WorkspaceStateView {
    pages: BTreeMap<String, (Option<String>, String, String, bool)>,
    blocks: BTreeMap<String, (String, String, String, String, String)>,
}

fn snapshot_workspace_state(db: &VaultDb) -> WorkspaceStateView {
    let mut pages = BTreeMap::new();
    let mut blocks = BTreeMap::new();
    for node in db.get_page_tree().unwrap() {
        pages.insert(
            node.id.clone(),
            (
                node.parent_id.clone(),
                node.order_key.clone(),
                node.title.clone(),
                node.is_deleted,
            ),
        );
        let pb = db.get_page_blocks(&node.id).unwrap();
        for b in pb.blocks {
            blocks.insert(
                b.id.clone(),
                (
                    b.page_id.clone(),
                    b.order_key.clone(),
                    b.block_type.clone(),
                    b.plain_text.clone(),
                    b.content_json.clone(),
                ),
            );
        }
    }
    WorkspaceStateView { pages, blocks }
}

/// Deterministic xorshift64 PRNG so chaos tests are 100% reproducible in CI.
struct Rng64(u64);
impl Rng64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn usize(&mut self, max: usize) -> usize {
        (self.next() as usize) % max
    }
}

/// Test A: 2-device concurrent edits to DIFFERENT blocks on the same page
/// -> seamless 0-conflict merge, identical converged state.
#[tokio::test]
async fn test_a_two_device_different_blocks_seamless_merge() {
    let ws = "ws_test_a";
    let (meta, keys) = create_test_vault(ws);
    let remote = Arc::new(MockTransport::new());

    let dev_a = TestDevice::new(ws, "desktop01", &meta, Arc::clone(&keys), Arc::clone(&remote), false);
    let dev_b = TestDevice::new(ws, "mobile02", &meta, Arc::clone(&keys), Arc::clone(&remote), false);

    // Device A creates a page and syncs to cloud; Device B pulls initial state
    let page = dev_a
        .db
        .create_page(
            &CreatePageInput {
                workspace_id: ws.into(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: "Shared Design Doc".into(),
                icon: Some("📝".into()),
                template_id: None,
                is_template: None,
            },
            &dev_a.clock,
        )
        .unwrap();

    let b_intro = new_id();
    let k0 = key_between(None, None, dev_a.clock.device_id());
    dev_a
        .db
        .apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: b_intro.clone(),
                parent_id: None,
                order_key: k0.clone(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: r#"[{"type":"text","text":"Intro paragraph"}]"#.into(),
                plain_text: "Intro paragraph".into(),
            }],
            &dev_a.clock,
        )
        .unwrap();

    dev_a.sync().await;
    dev_b.sync().await;

    // Both go offline and edit DIFFERENT blocks concurrently
    let b_desktop = new_id();
    let k_a = key_between(Some(&k0), None, dev_a.clock.device_id());
    dev_a
        .db
        .apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: b_desktop.clone(),
                parent_id: None,
                order_key: k_a,
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: r#"[{"type":"text","text":"Written on Desktop offline"}]"#.into(),
                plain_text: "Written on Desktop offline".into(),
            }],
            &dev_a.clock,
        )
        .unwrap();

    let b_mobile = new_id();
    let k_b = key_between(Some(&k0), None, dev_b.clock.device_id());
    dev_b
        .db
        .apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: b_mobile.clone(),
                parent_id: None,
                order_key: k_b,
                block_type: "todo_item".into(),
                props_json: r#"{"checked":false}"#.into(),
                content_json: r#"[{"type":"text","text":"Written on Mobile offline"}]"#.into(),
                plain_text: "Written on Mobile offline".into(),
            }],
            &dev_b.clock,
        )
        .unwrap();

    // Sync round-trip
    let rep_a1 = dev_a.sync().await;
    let rep_b1 = dev_b.sync().await;
    let rep_a2 = dev_a.sync().await;

    assert!(rep_a1.conflicts.is_empty());
    assert!(rep_b1.conflicts.is_empty());
    assert!(rep_a2.conflicts.is_empty());

    let state_a = snapshot_workspace_state(&dev_a.db);
    let state_b = snapshot_workspace_state(&dev_b.db);
    assert_eq!(state_a, state_b, "both devices must converge identically");
    assert_eq!(state_a.blocks.len(), 3);
    assert!(state_a.blocks.contains_key(&b_intro));
    assert!(state_a.blocks.contains_key(&b_desktop));
    assert!(state_a.blocks.contains_key(&b_mobile));
}

/// Test B: 2-device offline concurrent edits to the SAME block
/// -> deterministic HLC convergence + `conflict_backup` snapshot + warning `callout` copy
/// with 0 lost characters!
#[tokio::test]
async fn test_b_two_device_same_block_conflict_zero_loss() {
    let ws = "ws_test_b";
    let (meta, keys) = create_test_vault(ws);
    let remote = Arc::new(MockTransport::new());

    let dev_a = TestDevice::new(ws, "alpha001", &meta, Arc::clone(&keys), Arc::clone(&remote), false);
    let dev_b = TestDevice::new(ws, "beta0002", &meta, Arc::clone(&keys), Arc::clone(&remote), false);

    let page = dev_a
        .db
        .create_page(
            &CreatePageInput {
                workspace_id: ws.into(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: "Conflict Test Page".into(),
                icon: None,
                template_id: None,
                is_template: None,
            },
            &dev_a.clock,
        )
        .unwrap();

    let shared_block_id = new_id();
    let k0 = key_between(None, None, dev_a.clock.device_id());
    dev_a
        .db
        .apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: shared_block_id.clone(),
                parent_id: None,
                order_key: k0.clone(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: r#"[{"type":"text","text":"Base version text"}]"#.into(),
                plain_text: "Base version text".into(),
            }],
            &dev_a.clock,
        )
        .unwrap();

    // Establish common baseline on both devices
    dev_a.sync().await;
    dev_b.sync().await;

    let text_a = "Desktop offline edit: critical financial notes 12345";
    let text_b = "Phone subway offline edit: urgent travel itinerary 67890";

    // Device A makes multiple offline edits (also exercising coalescing earliest base_hlc!)
    dev_a
        .db
        .apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: shared_block_id.clone(),
                parent_id: None,
                order_key: k0.clone(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: r#"[{"type":"text","text":"Desktop intermediate draft"}]"#.into(),
                plain_text: "Desktop intermediate draft".into(),
            }],
            &dev_a.clock,
        )
        .unwrap();
    dev_a
        .db
        .apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: shared_block_id.clone(),
                parent_id: None,
                order_key: k0.clone(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: serde_json::json!([{"type":"text","text": text_a}]).to_string(),
                plain_text: text_a.into(),
            }],
            &dev_a.clock,
        )
        .unwrap();

    // Device B concurrently edits the same block offline
    dev_b
        .db
        .apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: shared_block_id.clone(),
                parent_id: None,
                order_key: k0.clone(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: serde_json::json!([{"type":"text","text": text_b}]).to_string(),
                plain_text: text_b.into(),
            }],
            &dev_b.clock,
        )
        .unwrap();

    // Sync: A pushes, B pushes + pulls A (detects conflict!), A pulls B (detects conflict!)
    let _rep_a1 = dev_a.sync().await;
    let rep_b1 = dev_b.sync().await;
    let rep_a2 = dev_a.sync().await;
    let _rep_b2 = dev_b.sync().await;

    assert!(
        !rep_b1.conflicts.is_empty(),
        "Device B must detect concurrent same-block conflict"
    );
    assert!(
        !rep_a2.conflicts.is_empty(),
        "Device A must detect concurrent same-block conflict"
    );

    // Verify conflict_backup snapshots exist on both devices
    let snaps_a = dev_a.db.list_page_snapshots(&page.id).unwrap();
    let snaps_b = dev_b.db.list_page_snapshots(&page.id).unwrap();
    assert!(
        snaps_a.iter().any(|s| s.snapshot_reason == "conflict_backup"),
        "Device A must store a conflict_backup snapshot"
    );
    assert!(
        snaps_b.iter().any(|s| s.snapshot_reason == "conflict_backup"),
        "Device B must store a conflict_backup snapshot"
    );

    // Verify deterministic convergence on the winning block & warning callout with 0 lost chars
    let blocks_a = dev_a.db.get_page_blocks(&page.id).unwrap().blocks;
    let blocks_b = dev_b.db.get_page_blocks(&page.id).unwrap().blocks;

    let main_a = blocks_a.iter().find(|b| b.id == shared_block_id).unwrap();
    let main_b = blocks_b.iter().find(|b| b.id == shared_block_id).unwrap();
    assert_eq!(
        main_a.plain_text, main_b.plain_text,
        "winning block content must converge identically across devices"
    );

    // Check warning callout preserves the losing text verbatim on both devices
    let all_text_a: String = blocks_a
        .iter()
        .map(|b| b.plain_text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let all_text_b: String = blocks_b
        .iter()
        .map(|b| b.plain_text.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    assert!(all_text_a.contains(text_a), "text_a must never be lost on A");
    assert!(all_text_a.contains(text_b), "text_b must never be lost on A");
    assert!(all_text_b.contains(text_a), "text_a must never be lost on B");
    assert!(all_text_b.contains(text_b), "text_b must never be lost on B");
    assert!(
        blocks_a
            .iter()
            .any(|b| b.block_type == "callout" && b.props_json.contains("warning")),
        "warning callout block must be created"
    );
    let copy_a = dev_a.db.list_sync_conflicts().unwrap().remove(0);
    let copy_b = dev_b.db.list_sync_conflicts().unwrap().remove(0);
    assert_eq!(copy_a.conflict_block_id, copy_b.conflict_block_id);
    let warning = blocks_a.iter().find(|b| b.id == copy_a.conflict_block_id).unwrap();
    let details: serde_json::Value = serde_json::from_str(&warning.props_json).unwrap();
    assert_eq!(details["sourceBlock"]["id"], shared_block_id);
    assert!(details["sourceBlock"]["content_json"].is_string());
    let request = cn_core::CheckedBlockMutationsInput {
        workspace_id: ws.into(), page_id: page.id.clone(), resolving_conflict: true,
        mutations: vec![BlockMutation::DeleteBlock { id: warning.id.clone() }],
        expected_hlcs: BTreeMap::from([
            (warning.id.clone(), Some(warning.hlc.clone())),
            (main_a.id.clone(), Some(main_a.hlc.clone())),
        ]),
    };
    dev_a.db.apply_checked_block_mutations(&request, &dev_a.clock).unwrap();
    dev_a.sync().await;
    dev_b.sync().await;
    dev_a.sync().await;
    for device in [&dev_a, &dev_b] {
        assert!(device.db.list_sync_conflicts().unwrap().is_empty());
        assert_eq!(device.db.get_page_blocks(&page.id).unwrap().blocks.len(), 1);
    }
}

/// Test C: Edit-Wins vs Delete + 3-device randomized chaos simulation
/// (pages, moves, blocks, enhanced tables, deletes) -> identical convergence & zero silent data loss!
#[tokio::test]
async fn test_c_edit_wins_and_three_device_chaos_convergence() {
    let ws = "ws_test_c";
    let (meta, keys) = create_test_vault(ws);
    let remote = Arc::new(MockTransport::new());

    let dev1 = TestDevice::new(ws, "dev1win", &meta, Arc::clone(&keys), Arc::clone(&remote), false);
    let dev2 = TestDevice::new(ws, "dev2mac", &meta, Arc::clone(&keys), Arc::clone(&remote), false);
    let dev3 = TestDevice::new(ws, "dev3ios", &meta, Arc::clone(&keys), Arc::clone(&remote), false);

    // --- Part 1: Explicit Edit-Wins vs Delete ---
    let root_page = dev1
        .db
        .create_page(
            &CreatePageInput {
                workspace_id: ws.into(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: "Chaos Root".into(),
                icon: Some("🌪️".into()),
                template_id: None,
                is_template: None,
            },
            &dev1.clock,
        )
        .unwrap();

    let ew_block_id = new_id();
    let ew_order = key_between(None, None, dev1.clock.device_id());
    dev1.db
        .apply_block_mutations(
            &root_page.id,
            &[BlockMutation::UpsertBlock {
                id: ew_block_id.clone(),
                parent_id: None,
                order_key: ew_order.clone(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: r#"[{"type":"text","text":"Original precious block"}]"#.into(),
                plain_text: "Original precious block".into(),
            }],
            &dev1.clock,
        )
        .unwrap();

    // Sync baseline to all 3 devices
    dev1.sync().await;
    dev2.sync().await;
    dev3.sync().await;

    // Device 1 edits the block offline while Device 2 deletes the block offline (even with later HLC)
    let saved_edit = "Edit-Wins preserved content written offline";
    dev1.db
        .apply_block_mutations(
            &root_page.id,
            &[BlockMutation::UpsertBlock {
                id: ew_block_id.clone(),
                parent_id: None,
                order_key: ew_order.clone(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: serde_json::json!([{"type":"text","text": saved_edit}]).to_string(),
                plain_text: saved_edit.into(),
            }],
            &dev1.clock,
        )
        .unwrap();

    // Tick dev2 clock ahead so delete HLC > edit HLC, verifying Edit-Wins beats delete!
    let _ = dev2.clock.tick();
    let _ = dev2.clock.tick();
    dev2.db
        .apply_block_mutations(
            &root_page.id,
            &[BlockMutation::DeleteBlock {
                id: ew_block_id.clone(),
            }],
            &dev2.clock,
        )
        .unwrap();

    dev2.sync().await;
    dev1.sync().await;
    dev2.sync().await;
    dev3.sync().await;

    for (name, dev) in [("dev1", &dev1), ("dev2", &dev2), ("dev3", &dev3)] {
        let blocks = dev.db.get_page_blocks(&root_page.id).unwrap().blocks;
        let found = blocks.iter().find(|b| b.id == ew_block_id);
        assert!(
            found.is_some(),
            "{name}: Edit-Wins block must survive concurrent delete"
        );
        assert_eq!(found.unwrap().plain_text, saved_edit);
    }

    // --- Part 2: 3-Device Randomized Chaos Simulation ---
    let mut rng = Rng64(0xC10D_007E_2026_1221);
    let devices = [&dev1, &dev2, &dev3];
    let mut known_pages = vec![root_page.id.clone()];
    let mut must_survive_tokens: Vec<String> = Vec::new();
    // Track blocks that were sequentially overwritten in a later round (expected replacement)
    let mut overwritten_block_ids: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut created_para_tokens: Vec<(String, String)> = Vec::new();

    for round in 0..8 {
        // Each device performs 4 offline randomized mutations
        for (d_idx, dev) in devices.iter().enumerate() {
            for step in 0..4 {
                let op_kind = rng.usize(5);
                match op_kind {
                    0 => {
                        // Create a new subpage
                        let parent = known_pages[rng.usize(known_pages.len())].clone();
                        if dev.db.get_page_meta(&parent).is_ok_and(|p| !p.is_deleted) {
                            let title = format!("ChaosPage_r{round}_d{d_idx}_s{step}");
                            let p = dev
                                .db
                                .create_page(
                                    &CreatePageInput {
                                        workspace_id: ws.into(),
                                        parent_id: Some(parent),
                                        after_page_id: None,
                                        node_type: NodeType::Document,
                                        title,
                                        icon: Some("📄".into()),
                                        template_id: None,
                                        is_template: None,
                                    },
                                    &dev.clock,
                                )
                                .unwrap();
                            known_pages.push(p.id);
                        }
                    }
                    1 => {
                        // Insert an enhanced table block on root_page
                        let page_id = root_page.id.clone();
                        let token = format!("TBL_TOKEN_r{round}_d{d_idx}_s{step}");
                        let bid = new_id();
                        let order = key_between(None, None, dev.clock.device_id());
                        let table_json = serde_json::json!({
                            "rows": [
                                {"cells": [{"text": "Metric"}, {"text": "Value"}]},
                                {"cells": [{"text": token}, {"text": format!("{}", round * 10 + step)}]}
                            ]
                        })
                        .to_string();
                        dev.db
                            .apply_block_mutations(
                                &page_id,
                                &[BlockMutation::UpsertBlock {
                                    id: bid,
                                    parent_id: None,
                                    order_key: order,
                                    block_type: "table".into(),
                                    props_json: r#"{"hasHeaderRow":true,"colWidths":[180,120]}"#.into(),
                                    content_json: table_json,
                                    plain_text: format!("Metric Value {token}"),
                                }],
                                &dev.clock,
                            )
                            .unwrap();
                        must_survive_tokens.push(token);
                    }
                    2 => {
                        // Edit an existing paragraph block on root_page (may trigger concurrent conflicts!)
                        let existing = dev.db.get_page_blocks(&root_page.id).unwrap().blocks;
                        let editable: Vec<_> = existing
                            .iter()
                            .filter(|b| b.block_type == "paragraph" && b.id != ew_block_id)
                            .collect();
                        if !editable.is_empty() {
                            let target = editable[rng.usize(editable.len())];
                            let token = format!("EDIT_r{round}_d{d_idx}_s{step}");
                            overwritten_block_ids.insert(target.id.clone());
                            dev.db
                                .apply_block_mutations(
                                    &root_page.id,
                                    &[BlockMutation::UpsertBlock {
                                        id: target.id.clone(),
                                        parent_id: target.parent_id.clone(),
                                        order_key: target.order_key.clone(),
                                        block_type: "paragraph".into(),
                                        props_json: "{}".into(),
                                        content_json: serde_json::json!([{"type":"text","text": token}]).to_string(),
                                        plain_text: token,
                                    }],
                                    &dev.clock,
                                )
                                .unwrap();
                        }
                    }
                    3 => {
                        // Move or rename a non-root active page
                        let active_pages = dev.db.get_page_tree().unwrap();
                        if active_pages.len() > 2 {
                            let idx = 1 + rng.usize(active_pages.len() - 1);
                            let page_to_edit = &active_pages[idx];
                            if page_to_edit.id != root_page.id {
                                let _ = dev.db.update_page_meta(
                                    &UpdatePageMetaInput {
                                        workspace_id: ws.into(),
                                        page_id: page_to_edit.id.clone(),
                                        title: Some(format!("Moved_r{round}_d{d_idx}")),
                                        icon: None,
                                        cover_json: None,
                                        page_props: None,
                                        is_favorite: None,
                                        is_template: None,
                                        is_node_locked: None,
                                        node_lock_meta_json: None,
                                    },
                                    &dev.clock,
                                );
                                let _ = dev.db.move_page(
                                    &MovePageInput {
                                        workspace_id: ws.into(),
                                        page_id: page_to_edit.id.clone(),
                                        new_parent_id: Some(root_page.id.clone()),
                                        prev_order_key: None,
                                        next_order_key: None,
                                    },
                                    &dev.clock,
                                );
                            }
                        }
                    }
                    _ => {
                        // Insert a new paragraph block (and occasionally delete a scratch block)
                        let token = format!("PARA_r{round}_d{d_idx}_s{step}");
                        let bid = new_id();
                        let order = key_between(None, None, dev.clock.device_id());
                        dev.db
                            .apply_block_mutations(
                                &root_page.id,
                                &[BlockMutation::UpsertBlock {
                                    id: bid.clone(),
                                    parent_id: None,
                                    order_key: order,
                                    block_type: "paragraph".into(),
                                    props_json: "{}".into(),
                                    content_json: serde_json::json!([{"type":"text","text": token}]).to_string(),
                                    plain_text: token.clone(),
                                }],
                                &dev.clock,
                            )
                            .unwrap();
                        if step % 2 == 0 {
                            created_para_tokens.push((bid, token));
                        } else {
                            dev.db
                                .apply_block_mutations(
                                    &root_page.id,
                                    &[BlockMutation::DeleteBlock { id: bid }],
                                    &dev.clock,
                                )
                                .unwrap();
                        }
                    }
                }
            }
        }

        // Randomized sync order for this round
        let perm = rng.usize(3);
        for offset in 0..3 {
            devices[(perm + offset) % 3].sync().await;
        }
    }

    // Final convergence barrier (2 full passes ensure conflict callouts generated on pull also propagate)
    for _ in 0..2 {
        for dev in devices {
            dev.sync().await;
        }
    }

    let s1 = snapshot_workspace_state(&dev1.db);
    let s2 = snapshot_workspace_state(&dev2.db);
    let s3 = snapshot_workspace_state(&dev3.db);
    assert_eq!(s1, s2, "dev1 and dev2 must converge to identical state");
    assert_eq!(s2, s3, "dev2 and dev3 must converge to identical state");

    // Verify zero silent data loss for all tables & un-overwritten blocks
    let all_text: String = s1
        .blocks
        .values()
        .map(|(_, _, _, pt, _)| pt.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for token in &must_survive_tokens {
        assert!(
            all_text.contains(token),
            "chaos convergence silently lost table token '{token}'!"
        );
    }
    for (bid, token) in &created_para_tokens {
        if !overwritten_block_ids.contains(bid) {
            assert!(
                all_text.contains(token),
                "chaos convergence silently lost un-overwritten paragraph token '{token}'!"
            );
        }
    }
}

/// Test D: Zero-plaintext remote bucket audit
/// Inspect ALL objects stored in `MockTransport` (keys & raw bytes) and assert ZERO occurrences
/// of canary strings, page titles, table contents, or original attachment filenames!
#[tokio::test]
async fn test_d_zero_plaintext_remote_bucket_audit() {
    let ws = "ws_zero_plain";
    let (meta, keys) = create_test_vault(ws);
    let remote = Arc::new(MockTransport::new());

    let dev = TestDevice::new(ws, "auditdev", &meta, Arc::clone(&keys), Arc::clone(&remote), false);

    let title_canary = "TOP_SECRET_TITLE_CANARY_9911";
    let body_canary = "CONFIDENTIAL_NOTE_BODY_8822";
    let file_canary_name = "BankAccountStatement_2026_7733.pdf";
    let file_canary_body = b"PDF_RAW_SECRET_PAYLOAD_CANARY_6644_CONFIDENTIAL";

    let page = dev
        .db
        .create_page(
            &CreatePageInput {
                workspace_id: ws.into(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: title_canary.into(),
                icon: Some("🔐".into()),
                template_id: None,
                is_template: None,
            },
            &dev.clock,
        )
        .unwrap();

    dev.db
        .apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: new_id(),
                parent_id: None,
                order_key: key_between(None, None, dev.clock.device_id()),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: serde_json::json!([{"type":"text","text": body_canary}]).to_string(),
                plain_text: body_canary.into(),
            }],
            &dev.clock,
        )
        .unwrap();

    let att = dev
        .db
        .ingest_attachment(
            &dev.ws_dir,
            &dev.cipher,
            &page.id,
            None,
            file_canary_name,
            Some("application/pdf"),
            file_canary_body,
            &dev.clock,
        )
        .unwrap();

    // Push deltas + blobs + remote snapshot
    let report = dev.sync().await;
    assert!(report.pushed_ops >= 2);
    assert_eq!(report.uploaded_blobs, 1);

    let snap_path = dev
        .engine
        .create_remote_snapshot(&dev.db, &dev.clock)
        .await
        .unwrap();
    assert!(snap_path.ends_with(".cnsnap"));

    // Save sync config with secret credential inside SQLCipher workspace_kv
    let secret_cred = "SUPER_SECRET_S3_KEY_5544";
    save_sync_config(
        &dev.db,
        &keys,
        &SyncConfigInput {
            workspace_id: ws.into(),
            provider: SyncProviderKind::S3,
            endpoint: "https://oss-cn-hangzhou.aliyuncs.com".into(),
            bucket: Some("my-notes-bucket".into()),
            region: Some("oss-cn-hangzhou".into()),
            prefix: Some("personal-cloud".into()),
            username: None,
            access_key_id: Some("AKID_CANARY_4433".into()),
            password_or_secret: Some(secret_cred.into()),
            auto_sync_interval_secs: 30,
            wifi_only_attachments: true,
            lazy_attachments: true,
        },
    )
    .unwrap();
    let loaded_cfg = load_sync_config(&dev.db, &keys).unwrap().unwrap();
    assert_eq!(loaded_cfg.password_or_secret.as_deref(), Some(secret_cred));

    // Audit EVERY single remote object key and raw byte buffer in MockTransport
    let all_objects = remote.snapshot_all();
    assert!(
        all_objects.len() >= 4,
        "expected vault.meta, .cnpack, .cnblob, and .cnsnap in remote bucket"
    );

    let canaries: &[&[u8]] = &[
        title_canary.as_bytes(),
        body_canary.as_bytes(),
        file_canary_name.as_bytes(),
        file_canary_body,
        secret_cred.as_bytes(),
        b"AKID_CANARY_4433",
    ];

    for (key, bytes) in &all_objects {
        for canary in canaries {
            assert!(
                !contains_bytes(key.as_bytes(), canary),
                "PLAINTEXT LEAK in remote object key '{key}'!"
            );
            assert!(
                !contains_bytes(bytes, canary),
                "PLAINTEXT LEAK in remote object bytes for '{key}'!"
            );
        }
    }

    // Also audit local vault.db & blob files for zero plaintext sync credentials
    let raw_db = fs::read(dev.ws_dir.join("vault.db")).unwrap();
    assert!(!contains_bytes(&raw_db, secret_cred.as_bytes()));
    let raw_blob = fs::read(blob_file_path(&dev.ws_dir, &att.blob_id).unwrap()).unwrap();
    assert!(!contains_bytes(&raw_blob, file_canary_body));
}

/// Test E: AWS S3 SigV4 official signing vector, S3 ListObjectsV2 XML parser,
/// and WebDAV PROPFIND Depth: 1 XML parser unit tests.
#[test]
fn test_e_s3_sigv4_vector_and_xml_parsers() {
    // Official AWS Signature Version 4 Test Suite vector (Example: GET Object)
    // Ref: https://docs.aws.amazon.com/AmazonS3/latest/API/sig-v4-header-based-auth.html
    let ts = Utc.with_ymd_and_hms(2013, 5, 24, 0, 0, 0).unwrap();
    let signed = sign_v4_with_timestamp(
        "GET",
        "/test.txt",
        &[],
        "examplebucket.s3.amazonaws.com",
        &[("range", "bytes=0-9")],
        b"",
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        "us-east-1",
        "s3",
        ts,
    );
    assert_eq!(signed.x_amz_date, "20130524T000000Z");
    assert_eq!(
        signed.x_amz_content_sha256,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        signed.signature,
        "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
    );
    assert!(signed.authorization.contains(
        "Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request"
    ));
    assert!(signed
        .authorization
        .contains("SignedHeaders=host;range;x-amz-content-sha256;x-amz-date"));

    // S3 ListObjectsV2 XML parsing (with pagination token)
    let s3_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
    <ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
      <Name>my-bucket</Name>
      <Prefix>cloudnotes/ws1/devices/</Prefix>
      <IsTruncated>true</IsTruncated>
      <NextContinuationToken>tok-page-2</NextContinuationToken>
      <Contents>
        <Key>cloudnotes/ws1/devices/dev1/deltas/00000001_019400000001-0000-dev1.cnpack</Key>
        <Size>4096</Size>
      </Contents>
      <Contents>
        <Key>cloudnotes/ws1/devices/dev2/deltas/00000001_019400000002-0000-dev2.cnpack</Key>
        <Size>2048</Size>
      </Contents>
    </ListBucketResult>"#;

    let page = parse_list_objects_v2_xml(s3_xml).unwrap();
    assert!(page.is_truncated);
    assert_eq!(page.next_continuation_token.as_deref(), Some("tok-page-2"));
    assert_eq!(page.entries.len(), 2);
    assert_eq!(page.entries[0].size, 4096);
    assert!(!page.entries[0].is_dir);

    // WebDAV PROPFIND Depth: 1 XML parsing (mixed namespaces + self-collection filtering)
    let dav_xml = r#"<?xml version="1.0" encoding="utf-8"?>
    <d:multistatus xmlns:d="DAV:">
      <d:response>
        <d:href>/dav/cloudnotes/ws1/devices/</d:href>
        <d:propstat>
          <d:prop>
            <d:resourcetype><d:collection/></d:resourcetype>
          </d:prop>
          <d:status>HTTP/1.1 200 OK</d:status>
        </d:propstat>
      </d:response>
      <d:response>
        <d:href>/dav/cloudnotes/ws1/devices/dev1/</d:href>
        <d:propstat>
          <d:prop>
            <d:resourcetype><d:collection/></d:resourcetype>
          </d:prop>
          <d:status>HTTP/1.1 200 OK</d:status>
        </d:propstat>
      </d:response>
      <d:response>
        <d:href>/dav/cloudnotes/ws1/devices/dev1/deltas/00000001_01940001-0000-dev1.cnpack</d:href>
        <d:propstat>
          <d:prop>
            <d:resourcetype/>
            <d:getcontentlength>1337</d:getcontentlength>
          </d:prop>
          <d:status>HTTP/1.1 200 OK</d:status>
        </d:propstat>
      </d:response>
    </d:multistatus>"#;

    let dav_entries =
        parse_propfind_xml(dav_xml, "dav", "cloudnotes/ws1/devices").unwrap();
    assert_eq!(dav_entries.len(), 2);
    assert!(dav_entries[0].is_dir);
    assert_eq!(dav_entries[0].path, "cloudnotes/ws1/devices/dev1/");
    assert!(!dav_entries[1].is_dir);
    assert_eq!(dav_entries[1].size, 1337);
}

/// Test F: Mobile lazy attachments (`lazy_attachments = true` + `fetch_blob_on_demand` + Range)
/// AND `.cnsnap` remote snapshot restoration onto a brand-new device.
#[tokio::test]
async fn test_f_lazy_attachments_and_remote_snapshot_restore() {
    let ws = "ws_lazy_snap";
    let (meta, keys) = create_test_vault(ws);
    let remote = Arc::new(MockTransport::new());

    let desktop = TestDevice::new(ws, "desk01", &meta, Arc::clone(&keys), Arc::clone(&remote), false);
    let mobile = TestDevice::new(ws, "mob02", &meta, Arc::clone(&keys), Arc::clone(&remote), true);

    let page = desktop
        .db
        .create_page(
            &CreatePageInput {
                workspace_id: ws.into(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: "Media Heavy Page".into(),
                icon: None,
                template_id: None,
                is_template: None,
            },
            &desktop.clock,
        )
        .unwrap();

    // Create a valid small PNG so thumbnail generation succeeds too
    let img = image::RgbaImage::from_fn(32, 32, |x, y| image::Rgba([x as u8 * 8, y as u8 * 8, 180, 255]));
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .unwrap();

    let att = desktop
        .db
        .ingest_attachment(
            &desktop.ws_dir,
            &desktop.cipher,
            &page.id,
            None,
            "photo.png",
            Some("image/png"),
            &png_bytes,
            &desktop.clock,
        )
        .unwrap();
    assert!(att.thumb_blob_id.is_some());

    // Push from desktop (uploads main blob + thumb blob)
    let rep_d = desktop.sync().await;
    assert_eq!(rep_d.uploaded_blobs, 2);

    // Second sync with same attachment dedupes (0 new blob uploads)
    let _att2 = desktop
        .db
        .ingest_attachment(
            &desktop.ws_dir,
            &desktop.cipher,
            &page.id,
            None,
            "photo_copy.png",
            Some("image/png"),
            &png_bytes,
            &desktop.clock,
        )
        .unwrap();
    let rep_d2 = desktop.sync().await;
    assert_eq!(rep_d2.uploaded_blobs, 0, "HEAD dedup must skip already-uploaded blob");

    // A missing sequence must not move a new peer's cursor past the gap.
    let eager = TestDevice::new(ws, "eager03", &meta, Arc::clone(&keys), Arc::clone(&remote), false);
    let store = remote.store();
    let first = remote.snapshot_all().keys().find(|k| k.ends_with(".cnpack")).unwrap().clone();
    let saved = store.write().remove(&first).unwrap();
    assert!(eager.engine.push_and_pull(&eager.db, &eager.clock).await.is_err());
    assert!(eager.db.get_sync_cursor("desk01").unwrap().is_none());
    store.write().insert(first, saved);

    // A failed blob fetch after both packs commit is retried without a new delta.
    let path = desktop.engine.layout().blob_path(&att.blob_id).unwrap();
    let cipher = store.write().remove(&path).unwrap();
    assert!(eager.engine.push_and_pull(&eager.db, &eager.clock).await.is_err());
    assert_eq!(eager.db.get_sync_cursor("desk01").unwrap().unwrap().last_pack_seq, 2);
    store.write().insert(path.clone(), bytes::Bytes::from_static(b"truncated"));
    assert!(eager.engine.push_and_pull(&eager.db, &eager.clock).await.is_err());
    assert!(!blob_file_path(&eager.ws_dir, &att.blob_id).unwrap().exists());
    store.write().insert(path, cipher);
    let retried = eager.sync().await;
    let before = eager.db.count_unpushed_ops().unwrap();
    let devices = cn_sync::config::sync_devices(
        &eager.db, "eager03", Some(("desk01".into(), "Desktop".into()))
    ).unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[1].sequence, 2);
    assert_eq!(devices[1].name, "Desktop");
    assert_eq!(before, eager.db.count_unpushed_ops().unwrap());
    assert!(!cn_sync::engine::collect_full_workspace_snapshot(&eager.db, "eager03").unwrap().0.iter()
        .any(|op| op.entity_id == "local.sync.device_names"));
    assert_eq!(retried.pulled_ops, 0);
    assert!(retried.downloaded_blobs >= 1);
    assert_eq!(eager.db.read_blob(&eager.ws_dir, &eager.cipher, &att.blob_id).unwrap(), png_bytes);

    // Mobile pulls with `lazy_attachments = true`: thumbnail IS fetched, full blob is NOT fetched yet
    let rep_m = mobile.sync().await;
    assert_eq!(rep_m.downloaded_blobs, 1, "only lightweight thumbnail should auto-download");
    let thumb_path = blob_file_path(&mobile.ws_dir, att.thumb_blob_id.as_ref().unwrap()).unwrap();
    let full_path = blob_file_path(&mobile.ws_dir, &att.blob_id).unwrap();
    assert!(thumb_path.exists());
    assert!(!full_path.exists(), "full blob must remain lazy until requested");

    // Remote Range fetch works before full download
    let header_slice = mobile
        .engine
        .fetch_blob_range_remote(&att.blob_id, 0, 7)
        .await
        .unwrap();
    assert_eq!(&header_slice[..], cn_crypto::CNBLOB_MAGIC);

    // On-demand fetch downloads & caches the encrypted blob, then decrypts cleanly
    let fetched = mobile
        .engine
        .fetch_blob_on_demand(&att.blob_id)
        .await
        .unwrap();
    assert_eq!(fetched, full_path);
    let decrypted = mobile
        .db
        .read_blob(&mobile.ws_dir, &mobile.cipher, &att.blob_id)
        .unwrap();
    assert_eq!(decrypted, png_bytes);

    // Create remote `.cnsnap` snapshot and restore onto a brand-new 3rd device
    desktop
        .engine
        .create_remote_snapshot(&desktop.db, &desktop.clock)
        .await
        .unwrap();

    let fresh_device =
        TestDevice::new(ws, "tablet03", &meta, Arc::clone(&keys), Arc::clone(&remote), false);
    let restored_count = fresh_device
        .engine
        .restore_from_remote_snapshot(&fresh_device.db, &fresh_device.clock)
        .await
        .unwrap()
        .expect("snapshot should exist");
    assert!(restored_count >= 2);

    // Subsequent push_and_pull on fresh_device should pull 0 redundant ops (cursors restored!)
    let rep_fresh = fresh_device.sync().await;
    assert_eq!(rep_fresh.pulled_ops, 0);
    assert_eq!(
        fresh_device.db.get_page_meta(&page.id).unwrap().title,
        "Media Heavy Page"
    );
}

#[tokio::test]
async fn remote_purge_removes_local_history_without_restarting_the_trash_timer() {
    let ws = "trash";
    let (meta, keys) = create_test_vault(ws);
    let remote = Arc::new(MockTransport::new());
    let device = |id| TestDevice::new(ws, id, &meta, keys.clone(), remote.clone(), false);
    let a = device("desktop");
    let b = device("mobile");
    let page = a.db.create_page(&CreatePageInput {
        workspace_id: ws.into(), parent_id: None, after_page_id: None,
        node_type: NodeType::Document, title: "Test".into(),
        icon: None, template_id: None, is_template: None,
    }, &a.clock).unwrap();
    a.sync().await;
    b.sync().await;
    b.db.create_page_snapshot(&page.id, "manual").unwrap();
    a.db.trash_page(&page.id, &a.clock).unwrap();
    a.sync().await;
    b.sync().await;
    assert_eq!(b.db.list_trash().unwrap().len(), 1);
    assert_eq!(b.db.list_page_snapshots(&page.id).unwrap().len(), 1);
    a.db.purge_trash(None, &a.clock).unwrap();
    a.sync().await;
    b.sync().await;
    assert!(b.db.list_trash().unwrap().is_empty());
    assert!(b.db.list_page_snapshots(&page.id).unwrap().is_empty());
    assert!(!b.db.get_unpushed_ops(None).unwrap().iter().any(|op| op.entity_type == "page"));
}
