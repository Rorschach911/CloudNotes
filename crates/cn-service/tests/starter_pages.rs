use std::{path::Path, sync::Arc};

use cn_core::{CreateWorkspaceInput, InitMasterSecurityInput, SearchQuery, SearchScope};
use cn_crypto::KdfParams;
use cn_security::{ManualClock, MemoryKeyringStore, MockBiometricVerifier};
use cn_service::AppCoreService;

const PASSWORD: &str = "Test-Only-Notebook1";

fn open(root: &Path, keys: Arc<MemoryKeyringStore>) -> AppCoreService {
    AppCoreService::open_with_dependencies(
        root.to_owned(),
        keys,
        Arc::new(ManualClock::new(1_797_820_800_000)),
        Arc::new(MockBiometricVerifier {
            available: false,
            verified: false,
        }),
        Some(KdfParams::fast_for_tests()),
    )
    .unwrap()
}

fn initialize(core: &AppCoreService) -> String {
    core.init_master_security(InitMasterSecurityInput {
        master_password: PASSWORD.into(),
        pin_code: None,
        pin_format: None,
        enable_biometric: false,
        enable_keychain: true,
        initial_workspace_name: None,
    })
    .unwrap()
    .default_workspace_id
}

#[test]
fn each_account_gets_searchable_guides_once_in_its_first_workspace() {
    let root = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeyringStore::new());
    let core = open(root.path(), keys.clone());
    let ws = initialize(&core);
    let docs = core.get_page_tree(&ws).unwrap();
    assert_eq!(docs.len(), 3);
    assert_eq!(docs[0].title, "欢迎使用 CloudNotes");
    for doc in &docs {
        let page = core.get_page_blocks(&ws, &doc.id).unwrap();
        assert_eq!(page.blocks.len(), 8);
        assert_eq!(page.blocks[0].block_type, "heading");
        assert_eq!(page.blocks[1].block_type, "paragraph");
    }
    let hits = core
        .search_workspace(SearchQuery {
            query: "阅读清单".into(),
            workspace_ids: Some(vec![ws.clone()]),
            scope: SearchScope::ContentOnly,
            updated_since: None,
            tag_ids: None,
            limit: None,
        })
        .unwrap();
    assert!(hits.iter().any(|hit| hit.page_id == docs[1].id));

    let extra = core
        .create_workspace(CreateWorkspaceInput {
            name: "Another workspace".into(),
            icon: None,
            accent_color: None,
            custom_path: None,
            independent_password: None,
        })
        .unwrap();
    core.switch_workspace(&extra.id).unwrap();
    core.trash_page(&ws, &docs[1].id).unwrap();
    core.purge_trash(&ws, None).unwrap();
    let db_path = core.get_or_open_db(&ws).unwrap().0.db_path().to_owned();
    drop(core);

    let raw = std::fs::read(db_path).unwrap();
    let text = "跨设备使用".as_bytes();
    assert!(!raw.windows(text.len()).any(|part| part == text));

    let reopened = open(root.path(), keys);
    reopened.unlock_with_password(PASSWORD).unwrap();
    assert!(reopened.get_page_tree(&extra.id).unwrap().is_empty());
    let remaining = reopened.get_page_tree(&ws).unwrap();
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining[0].id, docs[0].id);
    assert_eq!(remaining[1].id, docs[2].id);
    let other = open(
        &root.path().join("second-account"),
        Arc::new(MemoryKeyringStore::new()),
    );
    let other_ws = initialize(&other);
    let other_docs = other.get_page_tree(&other_ws).unwrap();
    assert_eq!(other_docs.len(), 3);
    assert_ne!(other_docs[0].id, docs[0].id);
}

#[test]
fn upgrade_preserves_user_content_and_retries_a_failed_install_atomically() {
    let root = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeyringStore::new());
    let core = open(root.path(), keys.clone());
    let ws = initialize(&core);
    let docs = core.get_page_tree(&ws).unwrap();
    for page in &docs[1..] {
        core.trash_page(&ws, &page.id).unwrap();
    }
    core.purge_trash(&ws, None).unwrap();
    let (db, _, _) = core.get_or_open_db(&ws).unwrap();
    // Simulate an older account with a renamed welcome page and no receipt.
    // A failing block insert must roll back both the new page and the receipt.
    db.with_conn(|conn| {
        conn.execute_batch(
            "DELETE FROM workspace_kv WHERE key = 'cloudnotes.starter-pages.v1';
             UPDATE pages SET title = '用户自己的笔记';
             CREATE TRIGGER simulate_failure BEFORE INSERT ON blocks
             BEGIN SELECT RAISE(ABORT, 'test fault'); END;",
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    core.lock_client(true, "test");
    core.unlock_with_password(PASSWORD).unwrap();
    assert_eq!(core.get_page_tree(&ws).unwrap().len(), 1);
    assert!(db.get_kv("cloudnotes.starter-pages.v1").unwrap().is_none());
    db.with_conn(|conn| {
        conn.execute_batch("DROP TRIGGER simulate_failure").unwrap();
        Ok(())
    })
    .unwrap();
    drop(db);
    drop(core);

    let first = open(root.path(), keys.clone());
    let second = open(root.path(), keys);
    first.unlock_with_password(PASSWORD).unwrap();
    second.unlock_with_password(PASSWORD).unwrap();
    let upgraded = second.get_page_tree(&ws).unwrap();
    assert_eq!(upgraded.len(), 3);
    assert_eq!(upgraded[0].id, docs[0].id);
    assert_eq!(upgraded[0].title, "用户自己的笔记");
    assert_eq!(upgraded[1].title, docs[1].title);
    assert_eq!(upgraded[2].title, docs[2].title);
    assert_eq!(first.get_page_tree(&ws).unwrap()[2].id, upgraded[2].id);
}

#[test]
fn trash_maintenance_leaves_locked_vaults_closed_and_catches_up_on_open() {
    let root = tempfile::tempdir().unwrap();
    let core = open(root.path(), Arc::new(MemoryKeyringStore::new()));
    let ws = initialize(&core);
    let pages = core.get_page_tree(&ws).unwrap();
    for page in &pages[..2] {
        core.create_page_snapshot(&ws, &page.id, None).unwrap();
        core.trash_page(&ws, &page.id).unwrap();
    }
    let db = core.get_or_open_db(&ws).unwrap().0;
    db.with_conn(|conn| {
        conn.execute("UPDATE pages SET deleted_at=1 WHERE id=?1", [&pages[0].id]).unwrap();
        Ok(())
    }).unwrap();
    drop(db);
    core.lock_client(true, "test");
    core.sweep_trash_if_due();
    assert_eq!(core.open_db_count(), 0);

    core.unlock_with_password(PASSWORD).unwrap();
    let db = core.get_or_open_db(&ws).unwrap().0;
    assert!(db.list_page_snapshots(&pages[0].id).unwrap().is_empty());
    assert!(core.restore_page(&ws, &pages[0].id).is_err());
    assert_eq!(db.list_page_snapshots(&pages[1].id).unwrap().len(), 1);
    db.with_conn(|conn| {
        conn.execute("UPDATE pages SET deleted_at=1 WHERE id=?1", [&pages[1].id]).unwrap();
        Ok(())
    }).unwrap();
    core.sweep_trash_if_due();
    assert!(db.list_trash().unwrap().is_empty());
    assert!(db.list_page_snapshots(&pages[1].id).unwrap().is_empty());
}
