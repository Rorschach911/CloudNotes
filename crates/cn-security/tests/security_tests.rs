use std::sync::Arc;

use cn_core::{
    AppError, KeyMode, LockMode, LockState, PinFormat, UpdateSecurityPolicyInput,
};
use cn_crypto::{KdfParams, VaultMeta};
use cn_security::{
    classify_win32_message, get_system_idle_secs, is_biometric_available, security_meta_path,
    set_window_exclude_from_capture, start_session_monitor, validate_pin_format, ManualClock,
    MemoryKeyringStore, MockBiometricVerifier, SecurityGuard, SecurityManager, SystemLockEvent,
    ACCOUNT_DEVICE_SECRET, PBT_APMSUSPEND, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE,
    WTS_SESSION_LOCK, WTS_SESSION_LOGOFF,
};

fn build_test_manager(
    dir: &std::path::Path,
    keyring: Arc<MemoryKeyringStore>,
    clock: Arc<ManualClock>,
    bio_available: bool,
    bio_verified: bool,
) -> SecurityManager {
    SecurityManager::with_dependencies(
        dir,
        keyring,
        clock,
        Arc::new(MockBiometricVerifier {
            available: bio_available,
            verified: bio_verified,
        }),
        Some(KdfParams::fast_for_tests()),
    )
    .unwrap()
}

#[test]
fn login_envelopes_are_scoped_to_the_account_pin_and_cooldown() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let mgr = build_test_manager(dir.path(), keyring, clock.clone(), false, false);
    let (_, status) = mgr
        .init_security(
            "MasterPass!123",
            Some("654321"),
            PinFormat::Digits6,
            false,
            true,
            true,
        )
        .unwrap();
    let previous = mgr.seal_account_login("a").unwrap();
    mgr.update_security_policy(UpdateSecurityPolicyInput {
        policy: status.policy,
        new_pin: Some("123456".into()),
        clear_pin: None,
        current_master_password: None,
    })
    .unwrap();
    let current = mgr.seal_account_login("a").unwrap();
    mgr.lock_client(true, "manual");
    assert!(mgr.seal_account_login("a").is_err());
    assert!(mgr.unlock_after_account_login("a", &previous, &[]).is_err());
    assert!(mgr.unlock_after_account_login("b", &current, &[]).is_err());
    assert!(mgr.require_unlocked().is_err());
    for _ in 0..5 {
        assert!(mgr.unlock_with_pin("987654", &[]).is_err());
    }
    assert!(matches!(
        mgr.unlock_after_account_login("a", &current, &[]),
        Err(AppError::LockoutCooldown { .. })
    ));
    clock.advance_secs(31);
    mgr.unlock_after_account_login("a", &current, &[]).unwrap();
    mgr.require_unlocked().unwrap();
    assert_eq!(mgr.get_security_status().failed_pin_attempts, 5);
}

#[test]
fn pin_format_validation_rules() {
    assert!(validate_pin_format("1234", PinFormat::Digits4).is_err());
    assert!(validate_pin_format("123456", PinFormat::Digits4).is_err());
    assert!(validate_pin_format("12ab", PinFormat::Digits4).is_err());

    assert!(validate_pin_format("019283", PinFormat::Digits6).is_ok());
    assert!(validate_pin_format("1234", PinFormat::Digits6).is_err());

    assert!(validate_pin_format("Abc123", PinFormat::Alphanumeric).is_err());
    assert!(validate_pin_format("Abc1234567890123", PinFormat::Alphanumeric).is_err());
    assert!(validate_pin_format("short", PinFormat::Alphanumeric).is_err());
    assert!(validate_pin_format("bad-pin!", PinFormat::Alphanumeric).is_err());
}

#[test]
fn three_state_lock_machine_security_guard_and_grace_escalation() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let mgr = build_test_manager(dir.path(), keyring.clone(), clock.clone(), true, true);

    // 1. Uninitialized -> SecurityGuard rejects with NotInitialized
    assert!(matches!(mgr.require_unlocked(), Err(AppError::NotInitialized)));
    assert!(matches!(
        mgr.require_workspace_unlocked("ws_1"),
        Err(AppError::NotInitialized)
    ));

    // 2. Initialize security with master password + 6-digit PIN + keychain + biometric
    let (recovery_words, status) = mgr
        .init_master_security("MasterPass!123", Some("654321"), PinFormat::Digits6, true, true)
        .unwrap();
    assert_eq!(recovery_words.len(), 24);
    assert!(status.initialized);
    assert_eq!(status.lock_state, LockState::Unlocked);
    assert!(status.pin_enabled);
    assert!(keyring.contains(ACCOUNT_DEVICE_SECRET));
    assert!(mgr.require_unlocked().is_ok());

    // Create two workspaces: one SharedMaster, one IndependentPassword
    let (ws_shared_meta, ws_shared_keys) = VaultMeta::create_new(
        "ws_shared",
        KeyMode::SharedMaster,
        "MasterPass!123",
        &recovery_words,
        Some(KdfParams::fast_for_tests()),
    )
    .unwrap();
    let (ws_indep_meta, _ws_indep_keys) = VaultMeta::create_new(
        "ws_secret",
        KeyMode::IndependentPassword,
        "VaultOnlyPass#999",
        &recovery_words,
        Some(KdfParams::fast_for_tests()),
    )
    .unwrap();

    let expected_shared_dek = ws_shared_keys.dek;
    mgr.register_workspace_keys("ws_shared", ws_shared_keys).unwrap();

    // Shared workspace is unlocked, independent workspace is locked
    assert_eq!(
        mgr.require_workspace_unlocked("ws_shared").unwrap().dek,
        expected_shared_dek
    );
    assert!(matches!(
        mgr.require_workspace_unlocked("ws_secret"),
        Err(AppError::WorkspaceLocked { workspace_id }) if workspace_id == "ws_secret"
    ));

    // Unlock independent workspace, then evict it
    mgr.unlock_independent_workspace(&ws_indep_meta, "VaultOnlyPass#999")
        .unwrap();
    assert!(mgr.require_workspace_unlocked("ws_secret").is_ok());
    mgr.evict_workspace_keys("ws_secret");
    assert!(matches!(
        mgr.require_workspace_unlocked("ws_secret"),
        Err(AppError::WorkspaceLocked { .. })
    ));

    // 3. QuickLocked keeps keys in memory during grace period, but SecurityGuard rejects!
    let ev = mgr.lock_client(false, "manual_quick");
    assert_eq!(ev.lock_state, LockState::QuickLocked);
    assert_eq!(mgr.unlocked_workspace_count(), 1);
    assert!(matches!(
        mgr.require_unlocked(),
        Err(AppError::ClientLocked {
            mode: LockMode::Quick
        })
    ));
    assert!(matches!(
        mgr.require_workspace_unlocked("ws_shared"),
        Err(AppError::ClientLocked {
            mode: LockMode::Quick
        })
    ));

    // 4. Millisecond PIN unlock from QuickLocked restores Unlocked
    let unlocked_status = mgr.unlock_with_pin("654321", std::slice::from_ref(&ws_shared_meta)).unwrap();
    assert_eq!(unlocked_status.lock_state, LockState::Unlocked);
    assert!(mgr.require_workspace_unlocked("ws_shared").is_ok());

    // 5. Grace period escalation: QuickLocked -> advance 901s -> automatically DeepLocked & keys wiped!
    mgr.lock_client(false, "idle");
    assert_eq!(mgr.lock_state(), LockState::QuickLocked);
    clock.advance_secs(899);
    assert!(mgr.check_grace_escalation().is_none());
    assert_eq!(mgr.unlocked_workspace_count(), 1);

    clock.advance_secs(2);
    let escalated = mgr.check_grace_escalation().expect("should escalate to DeepLocked");
    assert_eq!(escalated.lock_state, LockState::DeepLocked);
    assert_eq!(mgr.unlocked_workspace_count(), 0);
    assert!(matches!(
        mgr.require_unlocked(),
        Err(AppError::ClientLocked {
            mode: LockMode::Deep
        })
    ));

    // 6. Unlock from DeepLocked using PIN + OS Keyring DeviceSecret!
    let status_after_deep_pin = mgr
        .unlock_with_pin("654321", &[ws_shared_meta.clone(), ws_indep_meta.clone()])
        .unwrap();
    assert_eq!(status_after_deep_pin.lock_state, LockState::Unlocked);
    assert_eq!(
        mgr.require_workspace_unlocked("ws_shared").unwrap().dek,
        expected_shared_dek
    );
    // Independent workspace remains locked until its own password is entered
    assert!(matches!(
        mgr.require_workspace_unlocked("ws_secret"),
        Err(AppError::WorkspaceLocked { .. })
    ));

    // 7. DeepLocked + Biometric unlock via MockBiometricVerifier
    mgr.lock_client(true, "sleep");
    assert_eq!(mgr.unlocked_workspace_count(), 0);
    let bio_status = mgr
        .unlock_with_biometric("Unlock CloudNotes", std::slice::from_ref(&ws_shared_meta))
        .unwrap();
    assert_eq!(bio_status.lock_state, LockState::Unlocked);
    assert_eq!(
        mgr.require_workspace_unlocked("ws_shared").unwrap().dek,
        expected_shared_dek
    );
}

#[test]
fn pin_stepped_anti_brute_force_5_8_10_and_keyring_purge() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let mgr = build_test_manager(dir.path(), keyring.clone(), clock.clone(), true, true);

    let (recovery_words, _) = mgr
        .init_master_security("StrongMaster!2026", Some("112233"), PinFormat::Digits6, true, true)
        .unwrap();
    let (ws_meta, ws_keys) = VaultMeta::create_new(
        "ws_main",
        KeyMode::SharedMaster,
        "StrongMaster!2026",
        &recovery_words,
        Some(KdfParams::fast_for_tests()),
    )
    .unwrap();
    let original_dek = ws_keys.dek;
    mgr.register_workspace_keys("ws_main", ws_keys).unwrap();
    mgr.lock_client(false, "manual");
    assert!(keyring.contains(ACCOUNT_DEVICE_SECRET));

    // Attempts 1..=4 -> InvalidCredentials { remaining_attempts: 9, 8, 7, 6 }
    for expected_rem in [9u8, 8, 7, 6] {
        let err = mgr.unlock_with_pin("000000", std::slice::from_ref(&ws_meta)).unwrap_err();
        assert!(
            matches!(err, AppError::InvalidCredentials { remaining_attempts } if remaining_attempts == expected_rem),
            "unexpected error on attempt: {err:?}"
        );
    }

    // Attempt 5 -> 30s LockoutCooldown
    let err5 = mgr.unlock_with_pin("000000", std::slice::from_ref(&ws_meta)).unwrap_err();
    assert!(matches!(err5, AppError::LockoutCooldown { retry_after_sec: 30 }));

    // Trying even the RIGHT PIN during cooldown must be blocked by LockoutCooldown!
    clock.advance_secs(10);
    let during_cd = mgr.unlock_with_pin("112233", std::slice::from_ref(&ws_meta)).unwrap_err();
    assert!(matches!(during_cd, AppError::LockoutCooldown { retry_after_sec } if retry_after_sec == 20));
    assert_eq!(mgr.get_security_status().failed_pin_attempts, 5);

    // Advance past 30s cooldown -> attempts 6 and 7 trigger 30s cooldown again
    clock.advance_secs(21);
    assert!(matches!(
        mgr.unlock_with_pin("000000", std::slice::from_ref(&ws_meta)),
        Err(AppError::LockoutCooldown { retry_after_sec: 30 })
    ));
    clock.advance_secs(31);
    assert!(matches!(
        mgr.unlock_with_pin("000000", std::slice::from_ref(&ws_meta)),
        Err(AppError::LockoutCooldown { retry_after_sec: 30 })
    ));

    // Attempt 8 -> 5 minutes (300s) cooldown
    clock.advance_secs(31);
    assert!(matches!(
        mgr.unlock_with_pin("000000", std::slice::from_ref(&ws_meta)),
        Err(AppError::LockoutCooldown { retry_after_sec: 300 })
    ));

    // Attempt 9 -> 5 minutes (300s) cooldown
    clock.advance_secs(301);
    assert!(matches!(
        mgr.unlock_with_pin("000000", std::slice::from_ref(&ws_meta)),
        Err(AppError::LockoutCooldown { retry_after_sec: 300 })
    ));

    // Attempt 10 -> PinDisabledRequireMaster + IMMEDIATE OS Keyring DeviceSecret purge + DeepLocked!
    clock.advance_secs(301);
    assert!(matches!(
        mgr.unlock_with_pin("000000", std::slice::from_ref(&ws_meta)),
        Err(AppError::PinDisabledRequireMaster)
    ));
    assert!(
        !keyring.contains(ACCOUNT_DEVICE_SECRET),
        "DeviceSecret MUST be purged from OS keyring on 10th failed PIN attempt"
    );
    assert_eq!(mgr.lock_state(), LockState::DeepLocked);
    assert_eq!(mgr.unlocked_workspace_count(), 0);
    assert!(mgr.get_security_status().pin_disabled_require_master);

    // Even with the correct PIN now, PIN unlock stays disabled!
    assert!(matches!(
        mgr.unlock_with_pin("112233", std::slice::from_ref(&ws_meta)),
        Err(AppError::PinDisabledRequireMaster)
    ));

    // Biometric is also blocked until master password or recovery kit unlocks
    assert!(matches!(
        mgr.unlock_with_biometric("Unlock", std::slice::from_ref(&ws_meta)),
        Err(AppError::PinDisabledRequireMaster)
    ));

    // Full master password recovers access and clears pin_disabled_require_master
    let status = mgr
        .unlock_with_password("StrongMaster!2026", std::slice::from_ref(&ws_meta))
        .unwrap();
    assert_eq!(status.lock_state, LockState::Unlocked);
    assert!(!status.pin_disabled_require_master);
    assert_eq!(status.failed_pin_attempts, 0);
    assert_eq!(
        mgr.require_workspace_unlocked("ws_main").unwrap().dek,
        original_dek
    );
}

#[test]
fn security_meta_hmac_tamper_detection() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));

    {
        let mgr = build_test_manager(dir.path(), keyring.clone(), clock.clone(), false, false);
        mgr.init_master_security("MasterPass#1", Some("123456"), PinFormat::Digits6, false, true)
            .unwrap();
        mgr.lock_client(false, "manual");
        let _ = mgr.unlock_with_pin("999999", &[]);
        assert_eq!(mgr.get_security_status().failed_pin_attempts, 1);
    }

    // Attacker edits security.meta on disk to reset failed_pin_attempts back to 0
    let meta_file = security_meta_path(dir.path());
    let text = std::fs::read_to_string(&meta_file).unwrap();
    assert!(text.contains("\\\"failed_pin_attempts\\\":1"));
    let tampered = text.replace("\\\"failed_pin_attempts\\\":1", "\\\"failed_pin_attempts\\\":0");
    std::fs::write(&meta_file, tampered).unwrap();

    // Reloading SecurityManager MUST fail with CryptoIntegrityFailed!
    let res = SecurityManager::with_dependencies(
        dir.path(),
        keyring,
        clock,
        Arc::new(MockBiometricVerifier {
            available: false,
            verified: false,
        }),
        Some(KdfParams::fast_for_tests()),
    );
    assert!(matches!(res, Err(AppError::CryptoIntegrityFailed(_))));
}

#[test]
fn recovery_kit_and_password_rotation_via_security_manager() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let mgr = build_test_manager(dir.path(), keyring.clone(), clock.clone(), false, false);

    let (recovery_words, _) = mgr
        .init_master_security("OldMasterPass!1", Some("654321"), PinFormat::Digits6, false, true)
        .unwrap();
    let (ws_meta, ws_keys) = VaultMeta::create_new(
        "ws_rot",
        KeyMode::SharedMaster,
        "OldMasterPass!1",
        &recovery_words,
        Some(KdfParams::fast_for_tests()),
    )
    .unwrap();
    let expected_dek = ws_keys.dek;
    mgr.register_workspace_keys("ws_rot", ws_keys).unwrap();

    // Rotate master password via SecurityManager
    let (rotated_metas, report) = mgr
        .rotate_master_password("OldMasterPass!1", "NewMasterPass!2", &[ws_meta])
        .unwrap();
    assert_eq!(report.workspaces_rotated, 1);
    assert!(report.elapsed_ms < 500);

    // Deep lock, then verify PIN unlock from DeepLocked STILL works with the rotated password!
    mgr.lock_client(true, "manual_deep");
    mgr.unlock_with_pin("654321", &rotated_metas).unwrap();
    assert_eq!(
        mgr.require_workspace_unlocked("ws_rot").unwrap().dek,
        expected_dek
    );

    // Deep lock, then recover using 24-word recovery kit and set new master + new PIN
    mgr.lock_client(true, "forgot_password");
    let (recovered_metas, status) = mgr
        .unlock_with_recovery_kit(
            &recovery_words,
            "RecoveredMaster!3",
            Some("998877"),
            Some(PinFormat::Digits6),
            &rotated_metas,
        )
        .unwrap();
    assert_eq!(status.lock_state, LockState::Unlocked);
    assert_eq!(status.pin_format, PinFormat::Digits6);
    assert_eq!(
        mgr.require_workspace_unlocked("ws_rot").unwrap().dek,
        expected_dek
    );

    // Deep lock & unlock with new PIN
    mgr.lock_client(true, "test");
    mgr.unlock_with_pin("998877", &recovered_metas).unwrap();
    assert_eq!(
        mgr.require_workspace_unlocked("ws_rot").unwrap().dek,
        expected_dek
    );
}

#[test]
fn blind_quick_capture_encrypted_buffer_policy_and_zero_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let mgr = build_test_manager(dir.path(), keyring, clock.clone(), false, false);

    mgr.init_master_security("MasterPass!1", Some("123456"), PinFormat::Digits6, false, true)
        .unwrap();

    // Default policy has blind_quick_capture_when_locked = false -> rejected while locked
    mgr.lock_client(true, "manual");
    assert!(matches!(
        mgr.enqueue_blind_capture("should fail", vec![]),
        Err(AppError::ClientLocked {
            mode: LockMode::Deep
        })
    ));

    // Unlock and enable blind_quick_capture_when_locked
    mgr.unlock_with_password("MasterPass!1", &[]).unwrap();
    let mut policy = mgr.get_security_status().policy;
    policy.blind_quick_capture_when_locked = true;
    mgr.update_security_policy(UpdateSecurityPolicyInput {
        new_pin: None,
        clear_pin: None,
        current_master_password: None,
        policy,
    })
    .unwrap();

    // Deep lock and submit blind captures
    mgr.lock_client(true, "away");
    let canary = "SECRET_BLIND_CANARY_884210";
    let id1 = mgr
        .enqueue_blind_capture(canary, vec!["idea".to_string()])
        .unwrap();
    clock.advance_secs(5);
    let id2 = mgr
        .enqueue_blind_capture("second note while locked", vec![])
        .unwrap();
    assert_ne!(id1, id2);
    assert_eq!(mgr.pending_blind_capture_count(), 2);

    // Verify ZERO plaintext canary anywhere on disk!
    for entry in std::fs::read_dir(dir.path().join("blind_capture")).unwrap() {
        let raw = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(
            !raw.windows(canary.len()).any(|w| w == canary.as_bytes()),
            "plaintext canary leaked into blind capture file!"
        );
    }

    // Draining while locked is rejected by SecurityGuard!
    assert!(matches!(
        mgr.drain_blind_captures(),
        Err(AppError::ClientLocked {
            mode: LockMode::Deep
        })
    ));

    // Unlock -> drain decrypts in chronological order and wipes files from disk
    mgr.unlock_with_password("MasterPass!1", &[]).unwrap();
    let drained = mgr.drain_blind_captures().unwrap();
    assert_eq!(drained.len(), 2);
    assert_eq!(drained[0].content, canary);
    assert_eq!(drained[0].tags, vec!["idea".to_string()]);
    assert_eq!(drained[1].content, "second note while locked");
    assert_eq!(mgr.pending_blind_capture_count(), 0);
}

#[test]
fn windows_native_hooks_and_system_event_routing() {
    assert_eq!(
        classify_win32_message(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK),
        Some(SystemLockEvent::SessionLock)
    );
    assert_eq!(
        classify_win32_message(WM_WTSSESSION_CHANGE, WTS_SESSION_LOGOFF),
        Some(SystemLockEvent::SessionLogoff)
    );
    assert_eq!(
        classify_win32_message(WM_POWERBROADCAST, PBT_APMSUSPEND),
        Some(SystemLockEvent::PowerSuspend)
    );
    assert_eq!(classify_win32_message(0x0001, 0), None);

    // Verify system event transitions Unlocked -> DeepLocked on Win+L / PowerSuspend
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let mgr = build_test_manager(dir.path(), keyring, clock, false, false);
    mgr.init_master_security("MasterPass!1", Some("123456"), PinFormat::Digits6, false, true)
        .unwrap();

    let ev = mgr
        .handle_system_event(SystemLockEvent::SessionLock)
        .expect("Win+L should lock");
    assert_eq!(ev.lock_state, LockState::DeepLocked);

    // Native probes must never panic on Windows or headless CI
    let _idle = get_system_idle_secs();
    let _bio = is_biometric_available();
    assert!(matches!(
        set_window_exclude_from_capture(0, true),
        Err(AppError::InvalidInput(_))
    ));

    // Background Win32 session monitor starts and stops cleanly
    let monitor = start_session_monitor(Arc::new(|_ev| {})).unwrap();
    monitor.stop();
}

#[test]
fn new_credentials_obey_policy_and_recovery_resets_local_authenticator() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let mgr = build_test_manager(dir.path(), keyring.clone(), clock.clone(), false, false);
    let password = "MasterPass123";
    for weak in ["Master1", "longlowercase", "nodigitshere!"] {
        assert!(mgr.init_master_security(weak, None, PinFormat::Digits6, false, false).is_err());
    }
    assert!(mgr.init_master_security(password, Some("1234"), PinFormat::Digits4, false, false).is_err());
    let (words, _) = mgr.init_master_security(password, None, PinFormat::Digits6, false, false).unwrap();
    let (vault, _) = VaultMeta::create_new(
        "shared", KeyMode::SharedMaster, password, &words, Some(KdfParams::fast_for_tests()),
    ).unwrap();
    assert!(mgr.rotate_master_password(password, "too-short", &[]).is_err());
    let (secret, uri) = mgr.begin_authenticator().unwrap();
    let app = totp_rs::TOTP::from_url(uri).unwrap();
    let code = app.generate_current().unwrap();
    assert!(mgr.bind_authenticator("incorrect", &code).is_err());
    assert!(mgr.bind_authenticator(password, "1234").is_err());
    mgr.bind_authenticator(password, &code).unwrap();
    assert!(mgr.authenticator_enabled());
    assert!(mgr.begin_authenticator().is_err());
    let raw = std::fs::read_to_string(security_meta_path(dir.path())).unwrap();
    assert!(!raw.contains(&secret));
    drop(mgr);

    let mgr = build_test_manager(dir.path(), keyring, clock, false, false);
    assert!(mgr.authenticator_enabled());
    assert!(mgr.begin_authenticator().is_err());
    assert!(mgr.verify_authenticator(&code).is_err());
    assert!(mgr.verify_authenticator("").is_err());
    assert!(mgr.unlock_with_recovery_kit(&words, password, None, None, &[]).is_err());
    assert!(mgr.unlock_with_recovery_kit(&words, "short", None, None, std::slice::from_ref(&vault)).is_err());
    assert!(mgr.authenticator_enabled());
    mgr.unlock_with_recovery_kit(&words, password, None, None, &[vault]).unwrap();
    assert!(!mgr.authenticator_enabled());
    mgr.verify_authenticator("").unwrap();
}

#[test]
fn legacy_password_and_pin_still_unlock_until_replaced() {
    use cn_security::{pin::hash_secret_argon2, save_security_meta, PinHashRecord, SecurityMetaPayload};

    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MemoryKeyringStore::new());
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let mut meta = SecurityMetaPayload::uninitialized(0);
    meta.initialized = true;
    meta.master_verifier = Some(hash_secret_argon2("legacy", Some(KdfParams::fast_for_tests())).unwrap().0);
    let pin = hash_secret_argon2("0923", Some(KdfParams::fast_for_tests())).unwrap().0;
    meta.pin_record = Some(PinHashRecord {
        format: PinFormat::Digits4,
        kdf: pin.kdf,
        hash_b64: pin.hash_b64,
    });
    meta.policy.pin_format = PinFormat::Digits4;
    meta.policy.pin_enabled = true;
    meta.policy.keychain_enabled = false;
    save_security_meta(dir.path(), &meta, keyring.as_ref()).unwrap();
    let mgr = build_test_manager(dir.path(), keyring, clock, false, false);
    mgr.unlock_with_password("legacy", &[]).unwrap();
    let mut input = UpdateSecurityPolicyInput {
        policy: meta.policy, new_pin: None, clear_pin: None, current_master_password: None,
    };
    input.policy.pin_format = PinFormat::Digits6;
    assert_eq!(mgr.update_security_policy(input.clone()).unwrap().pin_format, PinFormat::Digits4);
    mgr.lock_client(false, "test");
    mgr.unlock_with_pin("0923", &[]).unwrap();
    input.new_pin = Some("6543".into());
    assert!(mgr.update_security_policy(input.clone()).is_err());
    input.new_pin = Some("065432".into());
    assert_eq!(mgr.update_security_policy(input).unwrap().pin_format, PinFormat::Digits6);
    mgr.lock_client(false, "test");
    mgr.unlock_with_pin("065432", &[]).unwrap();
}
