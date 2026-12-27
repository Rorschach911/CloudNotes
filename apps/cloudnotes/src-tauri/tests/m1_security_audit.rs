//! Independent M1 Milestone Security & Storage End-to-End Acceptance Gate.
//!
//! Verifies all DESIGN-03 and DESIGN-04 §3–§4 security invariants across
//! `cn-crypto`, `cn-security`, `cn-search`, and `cn-storage` together.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use cn_core::{
    new_id, now_ms, AppError, BlockMutation, CreatePageInput, HlcClock, KeyMode, LockMode,
    LockState, NodeType, PinFormat, SearchQuery, SearchScope, SyncProviderKind,
};
use cn_crypto::{
    decrypt_blob_all, decrypt_blob_file_all, decrypt_blob_range, KdfParams, VaultMeta,
};
use cn_security::{
    ManualClock, MemoryKeyringStore, MockBiometricVerifier, SecurityGuard, SecurityManager,
    ACCOUNT_DEVICE_SECRET,
};
use cn_storage::{
    blob_file_path, CnCryptoBlobCipher, VaultDb, WorkspaceProfile, WorkspaceRegistry,
    WorkspaceRegistryEntry,
};

const CANARY: &str = "SECRET_CANARY_982734";

struct TempAuditDir {
    path: PathBuf,
}

impl TempAuditDir {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("cloudnotes_{prefix}_{}", new_id()));
        fs::create_dir_all(&path).expect("create temp audit dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempAuditDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn contains_subsequence(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn scan_directory_for_canary(root: &Path, canary: &str) -> (usize, Vec<String>, Vec<PathBuf>) {
    let mut files_scanned = 0usize;
    let mut scanned_paths = Vec::new();
    let mut hits = Vec::new();
    let needle_utf8 = canary.as_bytes();
    let needle_utf16le: Vec<u8> = canary
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();

    fn walk(
        dir: &Path,
        needle_utf8: &[u8],
        needle_utf16le: &[u8],
        files_scanned: &mut usize,
        scanned_paths: &mut Vec<PathBuf>,
        hits: &mut Vec<String>,
    ) {
        for entry in fs::read_dir(dir).expect("read_dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if path.is_dir() {
                walk(
                    &path,
                    needle_utf8,
                    needle_utf16le,
                    files_scanned,
                    scanned_paths,
                    hits,
                );
            } else if path.is_file() {
                *files_scanned += 1;
                scanned_paths.push(path.clone());
                let bytes = fs::read(&path).expect("read file bytes");
                if contains_subsequence(&bytes, needle_utf8) {
                    hits.push(format!("UTF-8 hit in {}", path.display()));
                }
                if contains_subsequence(&bytes, needle_utf16le) {
                    hits.push(format!("UTF-16LE hit in {}", path.display()));
                }
            }
        }
    }

    walk(
        root,
        needle_utf8,
        &needle_utf16le,
        &mut files_scanned,
        &mut scanned_paths,
        &mut hits,
    );
    (files_scanned, hits, scanned_paths)
}

#[test]
fn m1_end_to_end_security_storage_audit() {
    let temp = TempAuditDir::new("m1_e2e");
    let root = temp.path();

    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_797_820_800_000));
    let biometric = Arc::new(MockBiometricVerifier {
        available: true,
        verified: true,
    });

    // Use fast KDF in this functional E2E test; production Argon2id timing is measured separately below.
    let sec = SecurityManager::with_dependencies(
        root,
        keyring.clone(),
        clock.clone(),
        biometric,
        Some(KdfParams::fast_for_tests()),
    )
    .expect("open SecurityManager");

    // 1. Initialize master security + PIN + keychain + 24-word recovery kit
    let initial_pw = "MasterPass#2026!Audit";
    let initial_pin = "482916";
    let (recovery_words, status) = sec
        .init_master_security(initial_pw, Some(initial_pin), PinFormat::Digits6, true, true)
        .expect("init_master_security");
    assert_eq!(recovery_words.len(), 24);
    assert!(status.initialized);
    assert_eq!(status.lock_state, LockState::Unlocked);
    assert!(keyring.contains(ACCOUNT_DEVICE_SECRET));

    // 2. Create 2 physically isolated encrypted workspaces via VaultMeta + WorkspaceRegistry + VaultDb + CnCryptoBlobCipher
    let mut registry = WorkspaceRegistry::load(root).expect("load WorkspaceRegistry");
    let hlc1 = HlcClock::new("audit-dev-1");
    let hlc2 = HlcClock::new("audit-dev-2");

    let ws1_id = new_id();
    let ws2_id = new_id();
    let ws1_dir = registry.default_workspace_dir(&ws1_id);
    let ws2_dir = registry.default_workspace_dir(&ws2_id);

    let (ws1_meta, ws1_keys) = VaultMeta::create_new(
        &ws1_id,
        KeyMode::SharedMaster,
        initial_pw,
        &recovery_words,
        Some(KdfParams::fast_for_tests()),
    )
    .expect("create ws1 VaultMeta");
    let (ws2_meta, ws2_keys) = VaultMeta::create_new(
        &ws2_id,
        KeyMode::SharedMaster,
        initial_pw,
        &recovery_words,
        Some(KdfParams::fast_for_tests()),
    )
    .expect("create ws2 VaultMeta");

    registry
        .register(WorkspaceRegistryEntry {
            workspace_id: ws1_id.clone(),
            local_path: ws1_dir.to_string_lossy().to_string(),
            key_mode: KeyMode::SharedMaster,
            sync_provider: SyncProviderKind::None,
            independent_sync: false,
            created_at: now_ms(),
        })
        .expect("register ws1");
    registry
        .register(WorkspaceRegistryEntry {
            workspace_id: ws2_id.clone(),
            local_path: ws2_dir.to_string_lossy().to_string(),
            key_mode: KeyMode::SharedMaster,
            sync_provider: SyncProviderKind::None,
            independent_sync: false,
            created_at: now_ms(),
        })
        .expect("register ws2");

    ws1_meta
        .save_atomic(ws1_dir.join("vault.meta"))
        .expect("save ws1 vault.meta");
    ws2_meta
        .save_atomic(ws2_dir.join("vault.meta"))
        .expect("save ws2 vault.meta");

    let ws1_keys_arc = sec
        .register_workspace_keys(&ws1_id, ws1_keys)
        .expect("register ws1 keys");
    let ws2_keys_arc = sec
        .register_workspace_keys(&ws2_id, ws2_keys)
        .expect("register ws2 keys");

    let db1 = VaultDb::open(ws1_dir.join("vault.db"), &ws1_id, &ws1_keys_arc.db_key)
        .expect("open ws1 VaultDb");
    let db2 = VaultDb::open(ws2_dir.join("vault.db"), &ws2_id, &ws2_keys_arc.db_key)
        .expect("open ws2 VaultDb");

    let cipher1 = CnCryptoBlobCipher::new(ws1_keys_arc.clone());
    let cipher2 = CnCryptoBlobCipher::new(ws2_keys_arc.clone());

    // 3. Verify SQLCipher PRAGMAs directly on the live connection
    db1.with_conn(|conn| {
        let pragma_str = |name: &str| -> String {
            conn.query_row(&format!("PRAGMA {name}"), [], |r| {
                r.get::<_, String>(0)
                    .or_else(|_| r.get::<_, i64>(0).map(|i| i.to_string()))
            })
            .unwrap()
        };
        let page_size = pragma_str("cipher_page_size");
        let hmac_alg = pragma_str("cipher_hmac_algorithm");
        let mem_sec = pragma_str("cipher_memory_security");
        let journal = pragma_str("journal_mode");
        let sec_del = pragma_str("secure_delete");
        let fk = pragma_str("foreign_keys");
        println!(
            "[AUDIT] SQLCipher PRAGMAs: cipher_page_size={page_size}, cipher_hmac_algorithm={hmac_alg}, cipher_memory_security={mem_sec}, journal_mode={journal}, secure_delete={sec_del}, foreign_keys={fk}"
        );
        assert_eq!(page_size, "4096");
        assert_eq!(hmac_alg.to_uppercase(), "HMAC_SHA512");
        assert!(mem_sec == "1" || mem_sec.eq_ignore_ascii_case("ON"));
        assert_eq!(journal.to_lowercase(), "wal");
        assert_eq!(sec_del, "1");
        assert_eq!(fk, "1");
        Ok(())
    })
    .expect("verify SQLCipher PRAGMAs");

    // 4. Write CANARY into workspace names, page titles, block text, enhanced table cell,
    //    attachment original filename, and multi-chunk PDF/binary attachment bytes!
    db1.set_workspace_profile(
        &WorkspaceProfile {
            name: format!("机密工作空间 {CANARY}"),
            icon: "🔐".into(),
            accent_color: "#2563eb".into(),
        },
        &hlc1,
    )
    .expect("set ws1 profile");
    db2.set_workspace_profile(
        &WorkspaceProfile {
            name: format!("个人财务空间 {CANARY}"),
            icon: "💰".into(),
            accent_color: "#16a34a".into(),
        },
        &hlc2,
    )
    .expect("set ws2 profile");

    let page1 = db1
        .create_page(
            &CreatePageInput {
                workspace_id: ws1_id.clone(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: format!("量子架构设计方案 {CANARY}"),
                icon: Some("📄".into()),
                template_id: None,
                is_template: Some(false),
            },
            &hlc1,
        )
        .expect("create page1");

    let page2 = db2
        .create_page(
            &CreatePageInput {
                workspace_id: ws2_id.clone(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: format!("隐私档案记录 {CANARY}"),
                icon: Some("🗂".into()),
                template_id: None,
                is_template: Some(false),
            },
            &hlc2,
        )
        .expect("create page2");

    let table_content_json = serde_json::json!({
        "hasHeaderRow": true,
        "hasHeaderCol": false,
        "colWidths": [180, 240],
        "rows": [
            [
                {"align": "left", "bgColor": "blue", "content": [{"type": "text", "text": "字段"}]},
                {"align": "left", "bgColor": "blue", "content": [{"type": "text", "text": "机密数值"}]}
            ],
            [
                {"align": "left", "bgColor": null, "content": [{"type": "text", "text": "探针令牌"}]},
                {"align": "right", "bgColor": "yellow", "content": [{"type": "text", "text": format!("表格单元格_{CANARY}")}]}
            ]
        ]
    })
    .to_string();

    let b_para = new_id();
    let b_table = new_id();
    db1.apply_block_mutations(
        &page1.id,
        &[
            BlockMutation::UpsertBlock {
                id: b_para.clone(),
                parent_id: None,
                order_key: "a0".into(),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: serde_json::json!([{"type": "text", "text": format!("云笔记全库加密测试正文 {CANARY}")}]).to_string(),
                plain_text: format!("云笔记全库加密测试正文 {CANARY}"),
            },
            BlockMutation::UpsertBlock {
                id: b_table.clone(),
                parent_id: None,
                order_key: "a1".into(),
                block_type: "table".into(),
                props_json: r#"{"hasHeaderRow":true,"hasHeaderCol":false,"colWidths":[180,240]}"#.into(),
                content_json: table_content_json,
                plain_text: format!("字段 机密数值 探针令牌 表格单元格_{CANARY}"),
            },
        ],
        &hlc1,
    )
    .expect("apply block mutations ws1");

    db2.apply_block_mutations(
        &page2.id,
        &[BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: "a0".into(),
            block_type: "paragraph".into(),
            props_json: "{}".into(),
            content_json: serde_json::json!([{"type": "text", "text": format!("工作空间二秘密记录 {CANARY}")}]).to_string(),
            plain_text: format!("工作空间二秘密记录 {CANARY}"),
        }],
        &hlc2,
    )
    .expect("apply block mutations ws2");

    // Multi-chunk (> 130 KiB, spans 3 x 64 KiB chunks) PDF-like binary attachment containing CANARY across chunks
    let mut pdf_bytes = Vec::with_capacity(140 * 1024);
    pdf_bytes.extend_from_slice(b"%PDF-1.7\n%");
    pdf_bytes.extend_from_slice(CANARY.as_bytes());
    pdf_bytes.extend_from_slice(b"\n");
    for i in 0..(135 * 1024) {
        pdf_bytes.push((i % 251) as u8);
    }
    let mid_offset = 65_530usize; // straddles chunk 0 / chunk 1 boundary (65536)!
    pdf_bytes[mid_offset..mid_offset + CANARY.len()].copy_from_slice(CANARY.as_bytes());
    pdf_bytes.extend_from_slice(b"\n%%EOF ");
    pdf_bytes.extend_from_slice(CANARY.as_bytes());

    let att1 = db1
        .ingest_attachment(
            &ws1_dir,
            &cipher1,
            &page1.id,
            Some(&b_para),
            &format!("机密财务报告_{CANARY}.pdf"),
            Some("application/pdf"),
            &pdf_bytes,
            &hlc1,
        )
        .expect("ingest ws1 attachment");

    let att2 = db2
        .ingest_attachment(
            &ws2_dir,
            &cipher2,
            &page2.id,
            None,
            &format!("ws2_secret_{CANARY}.bin"),
            Some("application/octet-stream"),
            format!("BINARY_PAYLOAD_{CANARY}_END").as_bytes(),
            &hlc2,
        )
        .expect("ingest ws2 attachment");

    // 5. Trigger Chinese + Pinyin FTS5 searches
    let empty_unlocked = HashSet::new();
    let zh_hits = db1
        .search(
            &SearchQuery {
                query: "量子架构".into(),
                workspace_ids: None,
                scope: SearchScope::All,
                updated_since: None,
                tag_ids: None,
                limit: Some(20),
            },
            &empty_unlocked,
        )
        .expect("Chinese FTS5 search");
    assert!(!zh_hits.is_empty(), "Chinese search must hit page title");

    let py_hits = db1
        .search(
            &SearchQuery {
                query: "liangzijiagou".into(),
                workspace_ids: None,
                scope: SearchScope::TitleOnly,
                updated_since: None,
                tag_ids: None,
                limit: Some(20),
            },
            &empty_unlocked,
        )
        .expect("Pinyin FTS5 search");
    assert!(!py_hits.is_empty(), "Pinyin search must hit page title");

    let py_initials_hits = db1
        .search(
            &SearchQuery {
                query: "bgdyg".into(), // 表格单元格 initials
                workspace_ids: None,
                scope: SearchScope::ContentOnly,
                updated_since: None,
                tag_ids: None,
                limit: Some(20),
            },
            &empty_unlocked,
        )
        .expect("Pinyin initials FTS5 search on table cell");
    assert!(
        !py_initials_hits.is_empty(),
        "Pinyin initials search must hit enhanced table cell"
    );

    let att_hits = db1
        .search(
            &SearchQuery {
                query: CANARY.into(),
                workspace_ids: None,
                scope: SearchScope::AttachmentOnly,
                updated_since: None,
                tag_ids: None,
                limit: Some(20),
            },
            &empty_unlocked,
        )
        .expect("Attachment filename FTS5 search");
    assert!(
        !att_hits.is_empty(),
        "Attachment filename FTS5 search must hit canary"
    );

    // 6. Read attachment via O(1) `decrypt_blob_range` straddling chunk 0 & chunk 1 boundary
    let att1_path = blob_file_path(&ws1_dir, &att1.blob_id).expect("att1 blob path");
    let range_slice = decrypt_blob_range(
        &att1_path,
        &ws1_id,
        &att1.blob_id,
        &ws1_keys_arc.blob_master_key,
        mid_offset as u64,
        (mid_offset + CANARY.len()) as u64,
    )
    .expect("decrypt_blob_range across chunk boundary");
    assert_eq!(range_slice.as_slice(), CANARY.as_bytes());

    let range_via_cipher = cipher1
        .decrypt_file_range(
            &ws1_dir,
            &ws1_id,
            &att1.blob_id,
            0,
            (10 + CANARY.len()) as u64,
        )
        .expect("CnCryptoBlobCipher::decrypt_file_range");
    assert_eq!(&range_via_cipher[..], &pdf_bytes[..10 + CANARY.len()]);

    // 7. ZERO PLAINTEXT LEAKAGE AUDIT: scan EVERY file in the entire temp data dir (while WAL/SHM active AND after drop)
    let (scanned_live, hits_live, paths_live) = scan_directory_for_canary(root, CANARY);
    println!(
        "[AUDIT] Live WAL scan: scanned {} files, hits = {}",
        scanned_live,
        hits_live.len()
    );
    assert!(
        scanned_live >= 8,
        "expected >= 8 files (security.meta, workspace_registry.json, 2x vault.meta, 2x vault.db, 2x .cnblob), got {scanned_live}: {paths_live:?}"
    );
    assert!(
        hits_live.is_empty(),
        "ZERO PLAINTEXT VIOLATION (live): {hits_live:?}"
    );

    // 8. `.cnblob` tamper, final-chunk truncation, and blob_id swap MUST return CryptoIntegrityFailed
    let orig_blob_bytes = fs::read(&att1_path).expect("read .cnblob");
    assert_eq!(&orig_blob_bytes[0..8], b"CNBLOB\x01\x00");

    // 8a. 1-byte tamper in ciphertext body
    let mut tampered = orig_blob_bytes.clone();
    tampered[100] ^= 0x01;
    let err = decrypt_blob_all(&tampered, &ws1_id, &att1.blob_id, &ws1_keys_arc.blob_master_key)
        .expect_err("1-byte ciphertext tamper must fail");
    assert!(
        matches!(err, AppError::CryptoIntegrityFailed(_)),
        "expected CryptoIntegrityFailed on 1-byte tamper, got {err:?}"
    );

    // 8b. 1-byte tamper in header
    let mut tampered_hdr = orig_blob_bytes.clone();
    tampered_hdr[15] ^= 0x80;
    let err = decrypt_blob_all(
        &tampered_hdr,
        &ws1_id,
        &att1.blob_id,
        &ws1_keys_arc.blob_master_key,
    )
    .expect_err("header tamper must fail");
    assert!(matches!(err, AppError::CryptoIntegrityFailed(_)));

    // 8c. Final-chunk truncation (drop last 10 bytes AND drop entire last chunk)
    let truncated_tail = &orig_blob_bytes[..orig_blob_bytes.len() - 10];
    let err = decrypt_blob_all(
        truncated_tail,
        &ws1_id,
        &att1.blob_id,
        &ws1_keys_arc.blob_master_key,
    )
    .expect_err("tail truncation must fail");
    assert!(matches!(err, AppError::CryptoIntegrityFailed(_)));

    let truncated_chunk = &orig_blob_bytes[..64 + 65_552];
    let err = decrypt_blob_all(
        truncated_chunk,
        &ws1_id,
        &att1.blob_id,
        &ws1_keys_arc.blob_master_key,
    )
    .expect_err("final chunk truncation must fail");
    assert!(matches!(err, AppError::CryptoIntegrityFailed(_)));

    // 8d. blob_id swap (decrypt att1 ciphertext claiming att2.blob_id or swapped ID)
    let err = decrypt_blob_all(
        &orig_blob_bytes,
        &ws1_id,
        &att2.blob_id,
        &ws1_keys_arc.blob_master_key,
    )
    .expect_err("blob_id swap must fail");
    assert!(matches!(err, AppError::CryptoIntegrityFailed(_)));

    // 8e. workspace_id swap
    let err = decrypt_blob_all(
        &orig_blob_bytes,
        &ws2_id,
        &att1.blob_id,
        &ws1_keys_arc.blob_master_key,
    )
    .expect_err("workspace_id swap must fail");
    assert!(matches!(err, AppError::CryptoIntegrityFailed(_)));

    // 9. SecurityGuard enforcement in QuickLocked & DeepLocked + 5/8/10 stepped anti-brute-force + keyring wipe
    let ev_quick = sec.lock_client(false, "audit_quick_lock");
    assert_eq!(ev_quick.lock_state, LockState::QuickLocked);
    assert!(matches!(
        sec.require_unlocked(),
        Err(AppError::ClientLocked {
            mode: LockMode::Quick
        })
    ));
    assert!(matches!(
        sec.require_workspace_unlocked(&ws1_id),
        Err(AppError::ClientLocked {
            mode: LockMode::Quick
        })
    ));

    let ev_deep = sec.lock_client(true, "audit_deep_lock");
    assert_eq!(ev_deep.lock_state, LockState::DeepLocked);
    assert_eq!(sec.unlocked_workspace_count(), 0);
    assert!(matches!(
        sec.require_unlocked(),
        Err(AppError::ClientLocked {
            mode: LockMode::Deep
        })
    ));

    let metas = vec![ws1_meta.clone(), ws2_meta.clone()];

    // Attempts 1..=4 -> InvalidCredentials
    for attempt in 1..=4u8 {
        let err = sec
            .unlock_with_pin("000000", &metas)
            .expect_err("wrong PIN must fail");
        assert!(
            matches!(err, AppError::InvalidCredentials { remaining_attempts } if remaining_attempts == 10 - attempt),
            "attempt {attempt} expected InvalidCredentials, got {err:?}"
        );
    }
    // Attempts 5..=7 -> 30s LockoutCooldown
    for attempt in 5..=7u8 {
        let err = sec
            .unlock_with_pin("000000", &metas)
            .expect_err("wrong PIN must trigger 30s cooldown");
        assert!(
            matches!(err, AppError::LockoutCooldown { retry_after_sec: 30 }),
            "attempt {attempt} expected 30s cooldown, got {err:?}"
        );
        // Immediate retry during cooldown is blocked
        assert!(matches!(
            sec.unlock_with_pin(initial_pin, &metas),
            Err(AppError::LockoutCooldown { .. })
        ));
        clock.advance_secs(31);
    }
    // Attempts 8..=9 -> 300s LockoutCooldown
    for attempt in 8..=9u8 {
        let err = sec
            .unlock_with_pin("000000", &metas)
            .expect_err("wrong PIN must trigger 300s cooldown");
        assert!(
            matches!(err, AppError::LockoutCooldown { retry_after_sec: 300 }),
            "attempt {attempt} expected 300s cooldown, got {err:?}"
        );
        clock.advance_secs(301);
    }
    // Attempt 10 -> PinDisabledRequireMaster + DeviceSecret wiped from keyring!
    let err10 = sec
        .unlock_with_pin("000000", &metas)
        .expect_err("10th wrong PIN must revoke PIN");
    assert!(matches!(err10, AppError::PinDisabledRequireMaster));
    assert!(
        !keyring.contains(ACCOUNT_DEVICE_SECRET),
        "OS keyring DeviceSecret MUST be wiped on 10th failed PIN"
    );

    // Correct PIN is now rejected until master password or recovery kit unlocks
    assert!(matches!(
        sec.unlock_with_pin(initial_pin, &metas),
        Err(AppError::PinDisabledRequireMaster)
    ));

    // Unlock with master password restores both workspaces
    let st = sec
        .unlock_with_password(initial_pw, &metas)
        .expect("unlock with master password after PIN revocation");
    assert_eq!(st.lock_state, LockState::Unlocked);
    assert_eq!(sec.unlocked_workspace_count(), 2);

    // 10. Rotate master password & verify existing DBs & .cnblob remain readable without re-encryption
    let rotated_pw = "RotatedMaster#2026!New";
    let (rotated_metas, rot_res) = sec
        .rotate_master_password(initial_pw, rotated_pw, &metas)
        .expect("rotate_master_password");
    assert_eq!(rot_res.workspaces_rotated, 2);
    println!(
        "[AUDIT] rotate_master_password (fast test KDF, 2 workspaces): {} ms",
        rot_res.elapsed_ms
    );
    rotated_metas[0]
        .save_atomic(ws1_dir.join("vault.meta"))
        .expect("save rotated ws1 vault.meta");
    rotated_metas[1]
        .save_atomic(ws2_dir.join("vault.meta"))
        .expect("save rotated ws2 vault.meta");

    // Drop old DB handles and verify new password unlocks identical DEK/DB_KEY/BLOB_MASTER_KEY
    drop(db1);
    drop(db2);

    // Re-scan entire data dir after DB handles closed (checks clean SQLCipher files too)
    let (scanned_closed, hits_closed, _) = scan_directory_for_canary(root, CANARY);
    println!(
        "[AUDIT] Closed-DB scan: scanned {} files, hits = {}",
        scanned_closed,
        hits_closed.len()
    );
    assert!(
        hits_closed.is_empty(),
        "ZERO PLAINTEXT VIOLATION (closed): {hits_closed:?}"
    );

    // Old password must fail on rotated vault.meta
    assert!(rotated_metas[0].unlock_with_password(initial_pw).is_err());

    // 11. 24-word recovery kit MUST still unlock AFTER master password rotation and reset password!
    sec.lock_client(true, "before_recovery");
    let recovered_pw = "RecoveredMaster#2026!Final";
    let (recovered_metas, rec_status) = sec
        .unlock_with_recovery_kit(
            &recovery_words,
            recovered_pw,
            Some("654321"),
            Some(PinFormat::Digits6),
            &rotated_metas,
        )
        .expect("unlock_with_recovery_kit after rotation");
    assert_eq!(rec_status.lock_state, LockState::Unlocked);

    let ws1_rec_keys = sec
        .require_workspace_unlocked(&ws1_id)
        .expect("ws1 unlocked after recovery");
    let ws2_rec_keys = sec
        .require_workspace_unlocked(&ws2_id)
        .expect("ws2 unlocked after recovery");

    // Re-open both encrypted VaultDbs and decrypt both attachments with recovered keys!
    let db1_after =
        VaultDb::open(ws1_dir.join("vault.db"), &ws1_id, &ws1_rec_keys.db_key).expect("reopen db1");
    let db2_after =
        VaultDb::open(ws2_dir.join("vault.db"), &ws2_id, &ws2_rec_keys.db_key).expect("reopen db2");

    assert!(db1_after
        .get_workspace_profile()
        .unwrap()
        .name
        .contains(CANARY));
    assert!(db2_after
        .get_workspace_profile()
        .unwrap()
        .name
        .contains(CANARY));

    let decrypted_pdf = decrypt_blob_file_all(
        &att1_path,
        &ws1_id,
        &att1.blob_id,
        &ws1_rec_keys.blob_master_key,
    )
    .expect("decrypt ws1 PDF attachment after recovery");
    assert_eq!(decrypted_pdf.as_slice(), pdf_bytes.as_slice());

    let att2_path = blob_file_path(&ws2_dir, &att2.blob_id).expect("att2 path");
    let decrypted_bin = decrypt_blob_file_all(
        &att2_path,
        &ws2_id,
        &att2.blob_id,
        &ws2_rec_keys.blob_master_key,
    )
    .expect("decrypt ws2 attachment after recovery");
    assert_eq!(
        decrypted_bin.as_slice(),
        format!("BINARY_PAYLOAD_{CANARY}_END").as_bytes()
    );

    // Also verify new recovered password opens recovered_metas cleanly
    let verify_keys = recovered_metas[0]
        .unlock_with_password(recovered_pw)
        .expect("new password opens recovered meta");
    assert_eq!(verify_keys.dek, ws1_rec_keys.dek);
}

#[test]
#[ignore = "production Argon2id benchmark: run with `cargo test -p cloudnotes-tauri --release --test m1_security_audit -- --ignored --nocapture`"]
fn m1_benchmark_production_argon2id_password_rotation() {
    let temp = TempAuditDir::new("m1_rot_bench");
    let root = temp.path();

    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_797_820_800_000));
    let biometric = Arc::new(MockBiometricVerifier {
        available: false,
        verified: false,
    });

    // PRODUCTION Argon2id parameters: m=65536 KiB (64 MiB), t=3, p=2 (kdf_override = None)
    let sec = SecurityManager::with_dependencies(root, keyring, clock, biometric, None)
        .expect("open SecurityManager with production Argon2id");

    let old_pw = "ProdMasterPass#2026!";
    let new_pw = "ProdMasterPass#2026!Rotated";

    let (words, _) = sec
        .init_master_security(old_pw, Some("123456"), PinFormat::Digits6, false, true)
        .expect("init production security");

    let (ws1_meta, _) = VaultMeta::create_new(
        new_id(),
        KeyMode::SharedMaster,
        old_pw,
        &words,
        None, // Production 64MiB/3/2
    )
    .expect("create prod ws1");
    let (ws2_meta, _) = VaultMeta::create_new(
        new_id(),
        KeyMode::SharedMaster,
        old_pw,
        &words,
        None, // Production 64MiB/3/2
    )
    .expect("create prod ws2");

    // Measure single VaultMeta::rotate_master_password (production 64MiB/3/2)
    let t_vault = Instant::now();
    let ws1_rot = ws1_meta
        .rotate_master_password(old_pw, new_pw, None)
        .expect("VaultMeta::rotate_master_password");
    let vault_rot_ms = t_vault.elapsed().as_millis();

    // Measure SecurityManager::rotate_master_password with 1 workspace
    let t_mgr1 = Instant::now();
    let (_, res1) = sec
        .rotate_master_password(old_pw, new_pw, std::slice::from_ref(&ws1_meta))
        .expect("SecurityManager::rotate_master_password (1 ws)");
    let mgr1_ms = t_mgr1.elapsed().as_millis();

    // Measure SecurityManager::rotate_master_password with 2 workspaces
    let t_mgr2 = Instant::now();
    let (_, res2) = sec
        .rotate_master_password(new_pw, old_pw, &[ws1_rot.clone(), ws2_meta.rotate_master_password(old_pw, new_pw, None).unwrap()])
        .expect("SecurityManager::rotate_master_password (2 ws)");
    let mgr2_ms = t_mgr2.elapsed().as_millis();

    println!(
        "[BENCH] Production Argon2id (64 MiB, t=3, p=2): single VaultMeta rotate = {}ms | SecurityManager rotate (1 ws) = {}ms (reported {}ms) | SecurityManager rotate (2 ws) = {}ms (reported {}ms)",
        vault_rot_ms, mgr1_ms, res1.elapsed_ms, mgr2_ms, res2.elapsed_ms
    );
}
