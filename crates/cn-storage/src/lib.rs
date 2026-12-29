//! CloudNotes SQLCipher encrypted storage engine (`cn-storage`).
//!
//! Responsible for:
//! - Physically isolated per-workspace SQLCipher databases (`vault.db` + WAL + `secure_delete`)
//! - Core DDL migrations, page/folder tree CRUD, Base62 fractional indexing with device jitter
//! - Single-transaction `apply_block_mutations` (blocks + FTS5 + `block_links` + `sync_ops`)
//! - `.cnblob` encrypted attachment pool, WebP thumbnails, tags, trash, Zstd page snapshots,
//!   and sync OpLog/cursor storage

pub mod attachments;
pub mod blocks;
pub mod cipher;
pub mod databases;
pub mod db;
mod drafts;
pub mod fractional;
mod library;
mod page_transfer;
pub mod pages;
pub mod registry;
pub mod replica;
mod restore;
pub mod snapshots;
pub mod starter;
pub mod sync_store;
pub mod tags;
mod workbench;

pub use attachments::{generate_webp_thumbnail, GeneratedThumbnail, DEFAULT_THUMB_MAX_DIM};
pub use cipher::{
    blob_file_path, read_encrypted_blob, shred_blob_files, validate_blob_id, write_encrypted_blob,
    BlobCipher, CnCryptoBlobCipher,
};
pub use cn_core::{AppError, AppResult};
pub use db::{VaultDb, WorkspaceProfile, KV_WORKSPACE_PROFILE};
pub use fractional::{
    device_jitter, generate_n_keys, key_between, needs_rebalance, BASE62_ALPHABET,
    REBALANCE_MAX_KEY_LEN,
};
pub use registry::{
    compute_workspace_disk_usage, ensure_workspace_layout, WorkspaceRegistry,
    WorkspaceRegistryEntry,
};
pub use sync_store::{ApplyRemoteOpOutcome, SyncCursorRecord, SyncOpRecord};

#[cfg(test)]
mod tests {
    use super::*;
    use cn_core::{
        new_id, now_ms, BlockMutation, CreatePageInput, HlcClock, KeyMode, LinkType,
        MovePageInput, NodeType, SearchQuery, SearchScope, SyncProviderKind, UpdatePageMetaInput,
    };
    use sha2::{Digest, Sha256};
    use std::collections::HashSet;
    use std::fs;
    use std::io::Cursor;
    use tempfile::TempDir;

    /// Deterministic test-only stream cipher for `BlobCipher` so tests verify
    /// ciphertext != plaintext and round-trip decryption before Wave 2 wires `cn-crypto`.
    struct TestBlobCipher {
        secret: [u8; 32],
    }

    impl TestBlobCipher {
        fn new(seed: u8) -> Self {
            Self { secret: [seed; 32] }
        }

        fn keystream_xor(&self, workspace_id: &str, blob_id: &str, input: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(input.len());
            for (counter, chunk) in (0_u64..).zip(input.chunks(32)) {
                let mut h = Sha256::new();
                h.update(self.secret);
                h.update(workspace_id.as_bytes());
                h.update(blob_id.as_bytes());
                h.update(counter.to_le_bytes());
                let mask = h.finalize();
                for (i, &b) in chunk.iter().enumerate() {
                    out.push(b ^ mask[i]);
                }
            }
            out
        }
    }

    impl BlobCipher for TestBlobCipher {
        fn encrypt_blob(
            &self,
            workspace_id: &str,
            blob_id: &str,
            plaintext: &[u8],
        ) -> AppResult<Vec<u8>> {
            let mut buf = b"TSTBLOB1".to_vec();
            buf.extend_from_slice(&self.keystream_xor(workspace_id, blob_id, plaintext));
            Ok(buf)
        }

        fn decrypt_blob(
            &self,
            workspace_id: &str,
            blob_id: &str,
            ciphertext: &[u8],
        ) -> AppResult<Vec<u8>> {
            if ciphertext.len() < 8 || &ciphertext[..8] != b"TSTBLOB1" {
                return Err(AppError::CryptoIntegrityFailed("bad test blob header".into()));
            }
            Ok(self.keystream_xor(workspace_id, blob_id, &ciphertext[8..]))
        }
    }

    fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        if needle.is_empty() || needle.len() > haystack.len() {
            return false;
        }
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn test_sqlcipher_encryption_zero_canary_wrong_key_and_online_backup() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("vault.db");
        let backup_path = dir.path().join("backups").join("snapshot.db");
        let key: [u8; 32] = [0xA5; 32];
        let wrong_key: [u8; 32] = [0x5A; 32];
        let canary = "SECRET_CANARY_STORAGE_001";
        let clock = HlcClock::new("dev_alpha");

        {
            let db = VaultDb::open(&db_path, "ws_canary", &key).unwrap();
            let page = db
                .create_page(
                    &CreatePageInput {
                        workspace_id: "ws_canary".into(),
                        parent_id: None,
                        after_page_id: None,
                        node_type: NodeType::Document,
                        title: format!("机密标题 {canary}"),
                        icon: Some("🔒".into()),
                        template_id: None,
                        is_template: None,
                    },
                    &clock,
                )
                .unwrap();

            db.apply_block_mutations(
                &page.id,
                &[BlockMutation::UpsertBlock {
                    id: new_id(),
                    parent_id: None,
                    order_key: key_between(None, None, clock.device_id()),
                    block_type: "paragraph".into(),
                    props_json: "{}".into(),
                    content_json: format!(r#"[{{"type":"text","text":"正文包含 {canary}"}}]"#),
                    plain_text: format!("正文包含 {canary} 和更多隐私信息"),
                }],
                &clock,
            )
            .unwrap();

            // Verify FTS5 finds the canary while DB is open
            let hits = db
                .search(
                    &SearchQuery {
                        query: canary.to_string(),
                        workspace_ids: None,
                        scope: SearchScope::All,
                        updated_since: None,
                        tag_ids: None,
                        limit: Some(10),
                    },
                    &HashSet::new(),
                )
                .unwrap();
            assert_eq!(hits.len(), 2, "canary should match both page title and block");

            // Create encrypted online backup
            db.online_backup_to(&backup_path).unwrap();
        } // Drop/close VaultDb

        // Assert ZERO occurrences of canary in raw vault.db and vault.db-wal
        let db_bytes = fs::read(&db_path).unwrap();
        assert!(!db_bytes.is_empty());
        assert!(
            !contains_bytes(&db_bytes, canary.as_bytes()),
            "plaintext canary leaked into vault.db!"
        );

        let wal_path = dir.path().join("vault.db-wal");
        if wal_path.exists() {
            let wal_bytes = fs::read(&wal_path).unwrap();
            assert!(
                !contains_bytes(&wal_bytes, canary.as_bytes()),
                "plaintext canary leaked into vault.db-wal!"
            );
        }

        // Assert ZERO occurrences in encrypted online backup too
        let backup_bytes = fs::read(&backup_path).unwrap();
        assert!(!backup_bytes.is_empty());
        assert!(
            !contains_bytes(&backup_bytes, canary.as_bytes()),
            "plaintext canary leaked into online backup!"
        );

        // Wrong key MUST fail to open both vault.db and backup
        let err = VaultDb::open(&db_path, "ws_canary", &wrong_key)
            .err()
            .expect("wrong key must fail");
        assert!(matches!(err, AppError::CryptoIntegrityFailed(_)));

        let backup_err = VaultDb::open(&backup_path, "ws_canary", &wrong_key)
            .err()
            .expect("wrong key on backup must fail");
        assert!(matches!(backup_err, AppError::CryptoIntegrityFailed(_)));

        // Correct key opens backup and retrieves data intact
        let reopened_backup = VaultDb::open(&backup_path, "ws_canary", &key).unwrap();
        let tree = reopened_backup.get_page_tree().unwrap();
        assert_eq!(tree.len(), 1);
        assert!(tree[0].title.contains(canary));
    }

    #[test]
    fn test_chinese_pinyin_fts5_search_over_sqlcipher() {
        let dir = TempDir::new().unwrap();
        let db = VaultDb::open(dir.path().join("vault.db"), "ws_search", &[0x11; 32]).unwrap();
        let clock = HlcClock::new("dev_search");

        let p1 = db
            .create_page(
                &CreatePageInput {
                    workspace_id: "ws_search".into(),
                    parent_id: None,
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: "云笔记安全架构".into(),
                    icon: None,
                    template_id: None,
                    is_template: None,
                },
                &clock,
            )
            .unwrap();

        let p2 = db
            .create_page(
                &CreatePageInput {
                    workspace_id: "ws_search".into(),
                    parent_id: None,
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: "日常随笔".into(),
                    icon: None,
                    template_id: None,
                    is_template: None,
                },
                &clock,
            )
            .unwrap();

        db.apply_block_mutations(
            &p2.id,
            &[BlockMutation::UpsertBlock {
                id: new_id(),
                parent_id: None,
                order_key: key_between(None, None, clock.device_id()),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: "[]".into(),
                plain_text: "云笔记支持中文分词和拼音检索".into(),
            }],
            &clock,
        )
        .unwrap();

        for q in ["bj", "yunbiji", "笔记", "ybj"] {
            let hits = db
                .search(
                    &SearchQuery {
                        query: q.into(),
                        workspace_ids: None,
                        scope: SearchScope::All,
                        updated_since: None,
                        tag_ids: None,
                        limit: Some(20),
                    },
                    &HashSet::new(),
                )
                .unwrap();
            assert_eq!(hits.len(), 2, "query={q} hits={hits:?}");
            // Title hit (3.0x) ranks before block hit (1.0x)
            assert_eq!(hits[0].page_id, p1.id, "query={q}");
            assert_eq!(hits[1].page_id, p2.id, "query={q}");
            assert!(!hits[0].highlights.is_empty(), "query={q} missing highlights");
        }
    }

    #[test]
    fn test_fractional_indexing_ordering_jitter_and_rebalance() {
        let mut keys = Vec::new();
        let mut last: Option<String> = None;
        for _ in 0..80 {
            let k = key_between(last.as_deref(), None, "dev_desktop");
            if let Some(ref prev) = last {
                assert!(prev < &k, "expected {prev} < {k}");
            }
            assert!(!k.ends_with('0'));
            keys.push(k.clone());
            last = Some(k);
        }

        // Prepend 40 keys
        let mut first = keys[0].clone();
        for _ in 0..40 {
            let k = key_between(None, Some(&first), "dev_desktop");
            assert!(k < first, "expected {k} < {first}");
            assert!(!k.ends_with('0'));
            first = k;
        }

        // Repeated midpoint bisection between two neighbors (Base62 packs ~5.95 bits/char,
        // so ~220 consecutive left-biased bisections exceed the 32-char rebalance threshold)
        let left = "a0".to_string();
        let mut right = "a1".to_string();
        for _ in 0..220 {
            let mid = key_between(Some(&left), Some(&right), "dev_desktop");
            assert!(left < mid && mid < right, "failed: {left} < {mid} < {right}");
            right = mid;
        }
        assert!(
            needs_rebalance(&[right.as_str()]),
            "expected len > 32, got len={} key={right}",
            right.len()
        );
        assert!(!needs_rebalance(&["a0", "a1", "Vab"]));

        // Multi-device jitter uniqueness at identical midpoint
        let k_dev_a = key_between(Some("a0"), Some("a1"), "device_phone_01");
        let k_dev_b = key_between(Some("a0"), Some("a1"), "device_laptop_02");
        assert_ne!(k_dev_a, k_dev_b);
        assert!("a0" < k_dev_a.as_str() && k_dev_a.as_str() < "a1");
        assert!("a0" < k_dev_b.as_str() && k_dev_b.as_str() < "a1");

        // Bulk key generation
        let bulk = generate_n_keys(1000, "dev_rebalance");
        assert_eq!(bulk.len(), 1000);
        assert!(!needs_rebalance(&bulk));
        for pair in bulk.windows(2) {
            assert!(pair[0] < pair[1], "not strictly sorted: {} >= {}", pair[0], pair[1]);
        }
    }

    #[test]
    fn test_apply_block_mutations_atomic_fts_links_sync_ops_and_backlinks() {
        let dir = TempDir::new().unwrap();
        let db = VaultDb::open(dir.path().join("vault.db"), "ws_blk", &[0x22; 32]).unwrap();
        let clock = HlcClock::new("dev_blk");

        let target_page = db
            .create_page(
                &CreatePageInput {
                    workspace_id: "ws_blk".into(),
                    parent_id: None,
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: "目标知识页".into(),
                    icon: Some("🎯".into()),
                    template_id: None,
                    is_template: None,
                },
                &clock,
            )
            .unwrap();

        let source_block_id = new_id();
        db.apply_block_mutations(
            &target_page.id,
            &[BlockMutation::UpsertBlock {
                id: source_block_id.clone(),
                parent_id: None,
                order_key: key_between(None, None, clock.device_id()),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: r#"[{"type":"text","text":"核心原始同步块内容"}]"#.into(),
                plain_text: "核心原始同步块内容".into(),
            }],
            &clock,
        )
        .unwrap();

        let citing_page = db
            .create_page(
                &CreatePageInput {
                    workspace_id: "ws_blk".into(),
                    parent_id: None,
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: "引用来源页".into(),
                    icon: Some("🔗".into()),
                    template_id: None,
                    is_template: None,
                },
                &clock,
            )
            .unwrap();

        let link_block_id = new_id();
        let synced_mirror_id = new_id();
        let k1 = key_between(None, None, clock.device_id());
        let k2 = key_between(Some(&k1), None, clock.device_id());

        let res = db
            .apply_block_mutations(
                &citing_page.id,
                &[
                    BlockMutation::UpsertBlock {
                        id: link_block_id.clone(),
                        parent_id: None,
                        order_key: k1.clone(),
                        block_type: "paragraph".into(),
                        props_json: "{}".into(),
                        content_json: serde_json::json!([
                            {"type": "text", "text": "参考 "},
                            {"type": "pageLink", "attrs": {"pageId": target_page.id}},
                            {"type": "blockRef", "attrs": {"blockId": source_block_id}}
                        ])
                        .to_string(),
                        plain_text: "参考 目标知识页 与 核心块".into(),
                    },
                    BlockMutation::UpsertBlock {
                        id: synced_mirror_id.clone(),
                        parent_id: None,
                        order_key: k2.clone(),
                        block_type: "synced_block".into(),
                        props_json: serde_json::json!({"sourceBlockId": source_block_id}).to_string(),
                        content_json: "[]".into(),
                        plain_text: "".into(),
                    },
                ],
                &clock,
            )
            .unwrap();
        assert_eq!(res.applied_count, 2);

        // Verify backlinks for target_page (page_link + block_ref + synced_block = 3)
        let page_backlinks = db.get_backlinks(&target_page.id, None).unwrap();
        assert_eq!(page_backlinks.len(), 3);
        assert!(page_backlinks.iter().any(|b| b.link_type == LinkType::PageLink));
        assert!(page_backlinks.iter().any(|b| b.link_type == LinkType::BlockRef));
        assert!(page_backlinks.iter().any(|b| b.link_type == LinkType::SyncedBlock));

        // Verify block-level backlinks
        let block_backlinks = db
            .get_backlinks(&target_page.id, Some(&source_block_id))
            .unwrap();
        assert_eq!(block_backlinks.len(), 2);

        // Verify synced_block redirect & get_block_preview
        let resolved = db.resolve_synced_block(&synced_mirror_id).unwrap();
        assert_eq!(resolved.id, source_block_id);
        let preview = db.get_block_preview(&synced_mirror_id).unwrap();
        assert_eq!(preview.block_id, source_block_id);
        assert_eq!(preview.plain_text, "核心原始同步块内容");

        // Update link_block & verify base_hlc recorded in sync_ops
        let old_hlc = db
            .get_page_blocks(&citing_page.id)
            .unwrap()
            .blocks
            .into_iter()
            .find(|b| b.id == link_block_id)
            .unwrap()
            .hlc;

        db.apply_block_mutations(
            &citing_page.id,
            &[
                BlockMutation::MoveBlock {
                    id: link_block_id.clone(),
                    new_parent_id: None,
                    new_order_key: key_between(Some(&k2), None, clock.device_id()),
                },
                BlockMutation::DeleteBlock {
                    id: synced_mirror_id.clone(),
                },
            ],
            &clock,
        )
        .unwrap();

        let ops = db.get_unpushed_ops(None).unwrap();
        let move_op = ops
            .iter()
            .rev()
            .find(|o| o.entity_id == link_block_id && o.base_hlc.as_deref() == Some(old_hlc.as_str()));
        assert!(move_op.is_some(), "MoveBlock must record previous base_hlc");

        // After deleting synced_mirror_id, block backlinks drop from 2 to 1
        let block_backlinks_after = db
            .get_backlinks(&target_page.id, Some(&source_block_id))
            .unwrap();
        assert_eq!(block_backlinks_after.len(), 1);
    }

    #[test]
    fn test_trash_restore_purge_attachments_and_zstd_snapshots() {
        let dir = TempDir::new().unwrap();
        let ws_dir = dir.path().join("ws_life");
        ensure_workspace_layout(&ws_dir).unwrap();
        let db = VaultDb::open(ws_dir.join("vault.db"), "ws_life", &[0x33; 32]).unwrap();
        let clock = HlcClock::new("dev_life");
        let cipher = TestBlobCipher::new(0x77);

        // Create folder -> child page, plus another active page sharing the same attachment bytes
        let folder = db
            .create_page(
                &CreatePageInput {
                    workspace_id: "ws_life".into(),
                    parent_id: None,
                    after_page_id: None,
                    node_type: NodeType::Folder,
                    title: "项目文件夹".into(),
                    icon: Some("📁".into()),
                    template_id: None,
                    is_template: None,
                },
                &clock,
            )
            .unwrap();

        let child = db
            .create_page(
                &CreatePageInput {
                    workspace_id: "ws_life".into(),
                    parent_id: Some(folder.id.clone()),
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: "子文档".into(),
                    icon: None,
                    template_id: None,
                    is_template: None,
                },
                &clock,
            )
            .unwrap();

        let keeper = db
            .create_page(
                &CreatePageInput {
                    workspace_id: "ws_life".into(),
                    parent_id: None,
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: "保留文档".into(),
                    icon: None,
                    template_id: None,
                    is_template: None,
                },
                &clock,
            )
            .unwrap();

        // Create a valid 600x400 PNG image to test WebP thumbnail generation (<= 480px)
        let img = image::RgbaImage::from_pixel(600, 400, image::Rgba([40, 120, 220, 255]));
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();

        let att_unique = db
            .ingest_attachment(
                &ws_dir,
                &cipher,
                &folder.id,
                None,
                "架构图.png",
                None,
                &png_bytes,
                &clock,
            )
            .unwrap();
        assert!(att_unique.thumb_blob_id.is_some());
        assert!(att_unique.thumb_uri.is_some());

        // Verify decrypted blob matches original PNG bytes and encrypted file does not contain PNG header
        let enc_path = blob_file_path(&ws_dir, &att_unique.blob_id).unwrap();
        let raw_enc = fs::read(&enc_path).unwrap();
        assert!(!contains_bytes(&raw_enc, &png_bytes[..8]));
        let dec = db.read_blob(&ws_dir, &cipher, &att_unique.blob_id).unwrap();
        assert_eq!(dec, png_bytes);

        // Shared attachment on folder & keeper (dedup test: purging folder must NOT orphan shared blob)
        let shared_payload = b"shared-pdf-binary-content-12345";
        let att_shared_folder = db
            .ingest_attachment(
                &ws_dir,
                &cipher,
                &folder.id,
                None,
                "共享文档.pdf",
                Some("application/pdf"),
                shared_payload,
                &clock,
            )
            .unwrap();
        let att_shared_keeper = db
            .ingest_attachment(
                &ws_dir,
                &cipher,
                &keeper.id,
                None,
                "共享文档副本.pdf",
                Some("application/pdf"),
                shared_payload,
                &clock,
            )
            .unwrap();
        assert_eq!(att_shared_folder.blob_id, att_shared_keeper.blob_id);

        // Folder items check
        let folder_items = db.get_folder_items(&folder.id).unwrap();
        assert_eq!(folder_items.subpages.len(), 1);
        assert_eq!(folder_items.attachments.len(), 2);

        // Snapshot test on child page
        let b1 = new_id();
        let b2 = new_id();
        db.apply_block_mutations(
            &child.id,
            &[BlockMutation::UpsertBlock {
                id: b1.clone(),
                parent_id: None,
                order_key: "Vab".into(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: "[]".into(),
                plain_text: "版本一原始内容".into(),
            }],
            &clock,
        )
        .unwrap();

        let snap = db.create_page_snapshot(&child.id, "manual").unwrap();
        assert_eq!(snap.block_count, 1);

        // Mutate child page to v2
        db.apply_block_mutations(
            &child.id,
            &[
                BlockMutation::UpsertBlock {
                    id: b1.clone(),
                    parent_id: None,
                    order_key: "Vab".into(),
                    block_type: "paragraph".into(),
                    props_json: "{}".into(),
                    content_json: "[]".into(),
                    plain_text: "版本二修改后".into(),
                },
                BlockMutation::UpsertBlock {
                    id: b2.clone(),
                    parent_id: None,
                    order_key: "Wab".into(),
                    block_type: "paragraph".into(),
                    props_json: "{}".into(),
                    content_json: "[]".into(),
                    plain_text: "版本二新增块".into(),
                },
            ],
            &clock,
        )
        .unwrap();
        assert_eq!(db.get_page_blocks(&child.id).unwrap().blocks.len(), 2);

        // Restore Zstd snapshot -> back to v1 (1 block with original text)
        let restored = db.restore_page_snapshot(&snap.id, &clock).unwrap();
        assert_eq!(restored.blocks.len(), 1);
        assert_eq!(restored.blocks[0].plain_text, "版本一原始内容");

        // Trash folder -> cascades to child
        let trashed = db.trash_page(&folder.id, &clock).unwrap();
        assert_eq!(trashed.len(), 2);
        assert_eq!(db.list_trash().unwrap().len(), 2);

        // Restore child while folder remains trashed -> child reparented to root!
        db.restore_page(&child.id, &clock).unwrap();
        let restored_child = db.get_page_meta(&child.id).unwrap();
        assert!(!restored_child.is_deleted);
        assert!(restored_child.parent_id.is_none());

        // Purge remaining trash (folder) -> unique image + its thumb are orphaned, shared PDF blob is NOT orphaned!
        let orphaned = db.purge_trash(None, &clock).unwrap();
        assert!(orphaned.contains(&att_unique.blob_id));
        assert!(orphaned.contains(att_unique.thumb_blob_id.as_ref().unwrap()));
        assert!(!orphaned.contains(&att_shared_folder.blob_id));

        let shredded = shred_blob_files(&ws_dir, &orphaned).unwrap();
        assert_eq!(shredded, 2);
        assert!(!enc_path.exists());
    }

    #[test]
    fn test_workspace_registry_privacy_and_sync_conflict_retention() {
        let dir = TempDir::new().unwrap();
        let mut reg = WorkspaceRegistry::load(dir.path()).unwrap();
        let ws_id = new_id();
        let ws_dir = reg.default_workspace_dir(&ws_id);

        reg.register(WorkspaceRegistryEntry {
            workspace_id: ws_id.clone(),
            local_path: ws_dir.to_string_lossy().to_string(),
            key_mode: KeyMode::SharedMaster,
            sync_provider: SyncProviderKind::WebDav,
            independent_sync: false,
            created_at: now_ms(),
        })
        .unwrap();

        let db = VaultDb::open(reg.vault_db_path(&ws_id).unwrap(), &ws_id, &[0x44; 32]).unwrap();
        let clock_a = HlcClock::new("dev_desktop");
        let clock_b = HlcClock::new("dev_android");

        // Save sensitive workspace name inside encrypted workspace_kv
        db.set_workspace_profile(
            &WorkspaceProfile {
                name: "SECRET_WORKSPACE_NAME_999".into(),
                icon: "🛡️".into(),
                accent_color: "#10b981".into(),
            },
            &clock_a,
        )
        .unwrap();

        // Registry JSON must NEVER contain the workspace name
        let reg_json = fs::read_to_string(reg.registry_path()).unwrap();
        assert!(!reg_json.contains("SECRET_WORKSPACE_NAME_999"));
        assert_eq!(db.get_workspace_profile().unwrap().name, "SECRET_WORKSPACE_NAME_999");

        // Test concurrent same-block conflict via apply_remote_batch
        let page = db
            .create_page(
                &CreatePageInput {
                    workspace_id: ws_id.clone(),
                    parent_id: None,
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: "协同测试页".into(),
                    icon: None,
                    template_id: None,
                    is_template: None,
                },
                &clock_a,
            )
            .unwrap();

        let bid = new_id();
        db.apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: bid.clone(),
                parent_id: None,
                order_key: "Vab".into(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: "[]".into(),
                plain_text: "桌面端离线修改的内容".into(),
            }],
            &clock_a,
        )
        .unwrap();

        // Remote device B edited the same block concurrently from an older base_hlc
        let remote_hlc = clock_b.tick();
        let remote_block = cn_core::BlockRecord {
            id: bid.clone(),
            page_id: page.id.clone(),
            parent_id: None,
            order_key: "Vab".into(),
            block_type: "paragraph".into(),
            props_json: "{}".into(),
            content_json: "[]".into(),
            plain_text: "手机端地铁离线修改的内容".into(),
            is_deleted: false,
            created_at: now_ms(),
            updated_at: now_ms(),
            hlc: remote_hlc.clone(),
        };
        let remote_op = SyncOpRecord {
            op_id: new_id(),
            hlc: remote_hlc.clone(),
            device_id: clock_b.device_id().to_string(),
            entity_type: "block".into(),
            entity_id: bid.clone(),
            op_type: "upsert".into(),
            base_hlc: Some("000000000001-0000-initial0".into()),
            payload_json: serde_json::to_string(&remote_block).unwrap(),
            is_pushed: true,
            created_at: now_ms(),
        };

        let outcomes = db
            .apply_remote_batch(clock_b.device_id(), 1, &remote_hlc, &[remote_op], &clock_a)
            .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].conflict.is_some(), "must detect concurrent conflict");

        // Verify conflict_backup snapshot created AND callout conflict copy inserted
        let snaps = db.list_page_snapshots(&page.id).unwrap();
        assert!(snaps.iter().any(|s| s.snapshot_reason == "conflict_backup"));

        let blocks = db.get_page_blocks(&page.id).unwrap().blocks;
        assert_eq!(blocks.len(), 2, "original + conflict callout copy");
        assert!(blocks.iter().any(|b| b.block_type == "callout"));

        // Verify sync cursor advanced
        let cursor = db.get_sync_cursor(clock_b.device_id()).unwrap().unwrap();
        assert_eq!(cursor.last_pack_seq, 1);

        // Verify move_page & update_page_meta + tags
        let t1 = db.upsert_tag(None, "加密", "blue", &clock_a).unwrap();
        let assigned = db
            .set_page_tags(&page.id, std::slice::from_ref(&t1.id), &clock_a)
            .unwrap();
        assert_eq!(assigned.len(), 1);
        assert_eq!(db.list_tags().unwrap().len(), 1);

        let moved = db
            .move_page(
                &MovePageInput {
                    workspace_id: ws_id.clone(),
                    page_id: page.id.clone(),
                    new_parent_id: None,
                    prev_order_key: Some("a0".into()),
                    next_order_key: Some("a5".into()),
                },
                &clock_a,
            )
            .unwrap();
        assert!("a0" < moved.order_key.as_str() && moved.order_key.as_str() < "a5");

        let updated = db
            .update_page_meta(
                &UpdatePageMetaInput {
                    workspace_id: ws_id.clone(),
                    page_id: page.id.clone(),
                    title: Some("新协同标题".into()),
                    icon: Some(Some("✨".into())),
                    cover_json: None,
                    page_props: None,
                    is_favorite: Some(true),
                    is_template: Some(true),
                    is_node_locked: None,
                    node_lock_meta_json: None,
                },
                &clock_a,
            )
            .unwrap();
        assert_eq!(updated.title, "新协同标题");
        assert!(updated.is_favorite);
        assert!(updated.is_template);

        // Verify template cloning on create_page copies blocks with fresh IDs
        let cloned_page = db
            .create_page(
                &CreatePageInput {
                    workspace_id: ws_id,
                    parent_id: None,
                    after_page_id: Some(page.id.clone()),
                    node_type: NodeType::Document,
                    title: "从模板新建".into(),
                    icon: None,
                    template_id: Some(page.id.clone()),
                    is_template: None,
                },
                &clock_a,
            )
            .unwrap();
        let cloned_blocks = db.get_page_blocks(&cloned_page.id).unwrap().blocks;
        assert_eq!(cloned_blocks.len(), 2);
        assert_ne!(cloned_blocks[0].id, bid);
    }
}
