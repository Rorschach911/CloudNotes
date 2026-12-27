use cn_core::{AppError, InitMasterSecurityInput, LockState, PinFormat, UpdateSecurityPolicyInput};
use cn_service::AppCoreService;

#[test]
fn web_restart_requires_the_installation_key_and_unlock() {
    let root = tempfile::tempdir().unwrap();
    let open = |key| AppCoreService::open_web(root.path().to_owned(), key);
    let core = open([1; 32]).unwrap();
    let password = "Example-Vault-Password1";
    let result = core
        .init_master_security(InitMasterSecurityInput {
            master_password: password.into(),
            pin_code: None,
            pin_format: None,
            enable_biometric: false,
            enable_keychain: false,
            initial_workspace_name: None,
        })
        .unwrap();
    let id = result.default_workspace_id;
    let welcome = core.get_page_tree(&id).unwrap()[0].id.clone();
    let mut policy = result.status.policy;
    policy.pin_enabled = true;
    policy.pin_format = PinFormat::Digits6;
    policy.immediate_deep_lock = false;
    core.update_security_policy(UpdateSecurityPolicyInput {
        policy,
        new_pin: Some("012345".into()),
        clear_pin: None,
        current_master_password: None,
    }).unwrap();
    assert_eq!(core.lock_client(false, "test").1.lock_state, LockState::QuickLocked);
    core.unlock_with_pin("012345").unwrap();
    assert_eq!(core.get_page_tree(&id).unwrap()[0].id, welcome);
    drop(core);

    assert!(matches!(open([2; 32]), Err(AppError::CryptoIntegrityFailed(_))));
    let reopened = open([1; 32]).unwrap();
    assert_eq!(reopened.get_security_status().lock_state, LockState::DeepLocked);
    assert!(matches!(reopened.get_page_tree(&id), Err(AppError::ClientLocked { .. })));
    assert!(reopened.unlock_with_pin("012345").is_err());
    reopened.unlock_with_password(password).unwrap();
    assert_eq!(reopened.get_page_tree(&id).unwrap()[0].id, welcome);
    drop(reopened);

    std::fs::remove_file(cn_security::security_meta_path(root.path())).unwrap();
    assert!(matches!(open([1; 32]), Err(AppError::CryptoIntegrityFailed(_))));
}

#[test]
fn pin_vault_archive_uses_original_full_kit_when_restored_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let init = |dir: &str, key: u8, pin: &str| {
        let core = AppCoreService::open_web(tmp.path().join(dir), [key; 32]).unwrap();
        let setup = core.init_pin_security(cn_core::InitPinInput {
            pin: pin.into(),
            initial_workspace_name: None,
        }).unwrap();
        (core, setup)
    };
    let (src, setup) = init("source", 1, "157024");
    let backup = tmp.path().join("archive.cnote-vault");
    src.export_verified_backup(&setup.default_workspace_id, &backup, u64::MAX).unwrap();
    let (dst, _) = init("destination", 2, "145328");
    assert!(dst.restore_vault_backup(&backup, "157024", false).is_err());
    assert!(dst.restore_vault_backup(&backup, &setup.recovery_words[..3].join(" "), false).is_err());
    let (id, _) = dst.restore_vault_backup(&backup, &setup.recovery_words.join(" "), false).unwrap();
    drop(dst);
    let dst = AppCoreService::open_web(tmp.path().join("destination"), [2; 32]).unwrap();
    dst.unlock_with_pin("145328").unwrap();
    assert!(!dst.get_page_tree(&id).unwrap().is_empty());
}
