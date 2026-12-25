use cn_core::{AppError, InitMasterSecurityInput, LockState};
use cn_service::AppCoreService;

#[test]
fn web_restart_requires_the_installation_key_and_unlock() {
    let root = tempfile::tempdir().unwrap();
    let open = |key| AppCoreService::open_web(root.path().to_owned(), key);
    let core = open([1; 32]).unwrap();
    let password = "example vault password";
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
    drop(core);

    assert!(matches!(open([2; 32]), Err(AppError::CryptoIntegrityFailed(_))));
    let reopened = open([1; 32]).unwrap();
    assert_eq!(reopened.get_security_status().lock_state, LockState::DeepLocked);
    assert!(matches!(reopened.get_page_tree(&id), Err(AppError::ClientLocked { .. })));
    reopened.unlock_with_password(password).unwrap();
    assert_eq!(reopened.get_page_tree(&id).unwrap()[0].id, welcome);
    drop(reopened);

    std::fs::remove_file(cn_security::security_meta_path(root.path())).unwrap();
    assert!(matches!(open([1; 32]), Err(AppError::CryptoIntegrityFailed(_))));
}
