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
