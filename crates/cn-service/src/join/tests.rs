use cn_core::{CreateWorkspaceInput, HlcClock, InitMasterSecurityInput};
use cn_crypto::KdfParams;
use cn_security::{ManualClock, MemoryKeyringStore, MockBiometricVerifier};
use cn_storage::{blob_file_path, CnCryptoBlobCipher, WorkspaceProfile};
use cn_sync::{load_local_sync_state, load_sync_config, MockTransport};
use std::path::Path;

use super::*;

const ORIGINAL: &str = "First-Installation1";
const LOCAL: &str = "Local-Installation2";

fn initialize(path: &Path, password: &str) -> (AppCoreService, String) {
    let core = AppCoreService::open_with_dependencies(
        path.into(),
        Arc::new(MemoryKeyringStore::new()),
        Arc::new(ManualClock::new(1_797_820_800_000)),
        Arc::new(MockBiometricVerifier {
            available: false,
            verified: false,
        }),
        Some(KdfParams::fast_for_tests()),
    )
    .unwrap();
    let result = core
        .init_master_security(InitMasterSecurityInput {
            master_password: password.into(),
            pin_code: None,
            pin_format: None,
            enable_biometric: false,
            enable_keychain: true,
            initial_workspace_name: None,
        })
        .unwrap();
    (core, result.default_workspace_id)
}

fn config(id: &str) -> SyncConfigInput {
    SyncConfigInput {
        workspace_id: id.into(),
        provider: SyncProviderKind::WebDav,
        endpoint: "https://example.invalid/dav/".into(),
        bucket: None,
        region: None,
        prefix: Some("notes".into()),
        username: Some("local-account".into()),
        access_key_id: None,
        password_or_secret: Some("test-provider-token".into()),
        auto_sync_interval_secs: 60,
        wifi_only_attachments: false,
        lazy_attachments: false,
    }
}

fn engine(core: &AppCoreService, id: &str, remote: &Arc<MockTransport>) -> SyncEngine {
    let (_, keys, dir) = core.get_or_open_db(id).unwrap();
    SyncEngine::new(
        id,
        dir,
        core.hlc_clock.device_id(),
        keys,
        remote.clone(),
        SyncEngineOptions {
            prefix: Some("notes".into()),
            ..Default::default()
        },
    )
    .unwrap()
}

fn attach(core: &AppCoreService, id: &str) -> String {
    let (db, keys, dir) = core.get_or_open_db(id).unwrap();
    db.ingest_attachment(
        &dir,
        &CnCryptoBlobCipher::new(keys),
        &db.get_page_tree().unwrap()[0].id,
        None,
        "data.bin",
        None,
        b"example",
        &core.hlc_clock,
    )
    .unwrap()
    .blob_id
}

#[tokio::test]
async fn snapshot_plus_tail_rewraps_keys_without_publishing_or_switching() {
    let root = tempfile::tempdir().unwrap();
    let (source, id) = initialize(&root.path().join("a"), ORIGINAL);
    let (target, active) = initialize(&root.path().join("b"), LOCAL);
    let input = config(&id);
    let remote = Arc::new(MockTransport::new());
    let sync = engine(&source, &id, &remote);
    let blob = attach(&source, &id);
    let (db, keys, _) = source.get_or_open_db(&id).unwrap();
    sync.push_and_pull(&db, &source.hlc_clock).await.unwrap();
    sync.create_remote_snapshot(&db, &source.hlc_clock)
        .await
        .unwrap();
    let profile = WorkspaceProfile {
        name: "After snapshot".into(),
        ..Default::default()
    };
    db.set_workspace_profile(&profile, &source.hlc_clock)
        .unwrap();
    sync.push_and_pull(&db, &source.hlc_clock).await.unwrap();
    // A compacted remote requires the snapshot and its cursors.
    remote
        .store()
        .write()
        .retain(|path, _| !path.contains("/deltas/00000001_"));
    let original_data = remote.snapshot_all();
    let report = target
        .join_with_transport(&input, ORIGINAL, remote.clone())
        .await
        .unwrap();
    assert_eq!(report.pushed_ops, 0);
    assert!(report.pulled_ops > 1);
    assert_eq!(
        target.get_security_status().active_workspace_id,
        Some(active)
    );
    assert_eq!(
        target.registry.read().get(&id).unwrap().sync_provider,
        input.provider
    );
    assert!(target
        .join_with_transport(&input, ORIGINAL, remote.clone())
        .await
        .is_err());
    assert_eq!(remote.snapshot_all(), original_data);
    target.lock_client(true, "test");
    target.unlock_with_password(LOCAL).unwrap();
    let (copy, local_keys, dir) = target.get_or_open_db(&id).unwrap();
    assert!(local_keys.dek == keys.dek);
    assert_eq!(copy.get_workspace_profile().unwrap(), profile);
    assert_eq!(
        copy.get_page_tree().unwrap().len(),
        db.get_page_tree().unwrap().len()
    );
    assert!(blob_file_path(&dir, &blob).unwrap().is_file());
    assert_eq!(copy.count_unpushed_ops().unwrap(), 0);
    assert_eq!(load_local_sync_state(&copy).unwrap().last_pushed_seq, 0);
    assert_eq!(
        load_sync_config(&copy, &local_keys)
            .unwrap()
            .unwrap()
            .password_or_secret,
        input.password_or_secret
    );
    assert!(!copy
        .get_kv(cn_sync::KV_SYNC_CONFIG_LOCAL)
        .unwrap()
        .unwrap()
        .contains("test-provider-token"));
    assert!(VaultMeta::load(dir.join("vault.meta"))
        .unwrap()
        .unlock_with_password(ORIGINAL)
        .is_err());
}

#[tokio::test]
async fn failed_delta_join_never_registers_partial_state_then_retries_lazily() {
    let root = tempfile::tempdir().unwrap();
    let (source, id) = initialize(&root.path().join("a"), ORIGINAL);
    let (mut target, _) = initialize(&root.path().join("b"), LOCAL);
    let mut input = config(&id);
    input.lazy_attachments = true;
    let remote = Arc::new(MockTransport::new());
    let sync = engine(&source, &id, &remote);
    let blob = attach(&source, &id);
    let (db, _, _) = source.get_or_open_db(&id).unwrap();
    sync.push_and_pull(&db, &source.hlc_clock).await.unwrap();
    let original_data = remote.snapshot_all();
    let original_clock = std::mem::replace(&mut target.hlc_clock, HlcClock::new(sync.device_id()));
    assert!(target
        .join_with_transport(&input, ORIGINAL, remote.clone())
        .await
        .is_err());
    target.hlc_clock = original_clock;
    assert!(target
        .join_with_transport(&input, LOCAL, remote.clone())
        .await
        .is_err());
    assert!(target
        .join_with_transport(
            &SyncConfigInput {
                workspace_id: "../escape".into(),
                ..input.clone()
            },
            ORIGINAL,
            remote.clone()
        )
        .await
        .is_err());
    target.lock_client(true, "test");
    assert!(target
        .join_with_transport(&input, ORIGINAL, remote.clone())
        .await
        .is_err());
    target.unlock_with_password(LOCAL).unwrap();
    for suffix in [".cnblob", ".cnpack", "vault.meta"] {
        remote
            .store()
            .write()
            .retain(|path, _| !path.ends_with(suffix));
        assert!(target
            .join_with_transport(&input, ORIGINAL, remote.clone())
            .await
            .is_err());
        *remote.store().write() = original_data.clone();
        assert!(!target.registry.read().default_workspace_dir(&id).exists());
        assert_eq!(target.list_workspaces().unwrap().len(), 1);
    }
    target
        .join_with_transport(&input, ORIGINAL, remote.clone())
        .await
        .unwrap();
    let (_, _, dir) = target.get_or_open_db(&id).unwrap();
    assert!(!blob_file_path(&dir, &blob).unwrap().exists());
    assert_eq!(remote.snapshot_all(), original_data);
}

#[tokio::test]
async fn joined_independent_workspace_remains_locked() {
    let root = tempfile::tempdir().unwrap();
    let (source, _) = initialize(&root.path().join("a"), ORIGINAL);
    let (target, _) = initialize(&root.path().join("b"), LOCAL);
    let independent = "Separate-Password3";
    let id = source
        .create_workspace(CreateWorkspaceInput {
            name: "Private".into(),
            icon: None,
            accent_color: None,
            custom_path: None,
            independent_password: Some(independent.into()),
        })
        .unwrap()
        .id;
    let remote = Arc::new(MockTransport::new());
    let sync = engine(&source, &id, &remote);
    let (db, _, _) = source.get_or_open_db(&id).unwrap();
    sync.push_and_pull(&db, &source.hlc_clock).await.unwrap();
    target
        .join_with_transport(&config(&id), independent, remote)
        .await
        .unwrap();
    assert!(target.get_or_open_db(&id).is_err());
    assert!(target.unlock_independent_workspace(&id, LOCAL).is_err());
    target
        .unlock_independent_workspace(&id, independent)
        .unwrap();
    assert!(target.get_or_open_db(&id).is_ok());
}
