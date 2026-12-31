//! CloudNotes Tauri v2 host library (`cloudnotes-tauri`).
//!
//! Registers all IPC commands via `tauri-specta`, custom streaming decryption protocol `cn-blob://`,
//! desktop native privacy/idle/session/tray/shortcut integrations, and full lifecycle cleanup.

pub mod biometric;
pub mod commands;
pub mod desktop_native;
pub mod protocol;
pub use cn_service as state;

use std::path::PathBuf;
use std::sync::Arc;

use cn_mcp::{McpBackend, McpServerHandle};
use cn_security::SystemLockEvent;
use tauri::{Manager, RunEvent, WindowEvent};
use tauri_specta::{collect_commands, Builder};

use crate::commands::*;
use crate::state::AppCoreService;

/// Build the `tauri-specta` command registry containing every CloudNotes IPC command.
pub fn build_specta_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new().commands(collect_commands![
        // [Public] Security & Quick Capture
        offline_open,
        offline_sync,
        offline_status,
        offline_rpc,
        offline_set_pin,
        offline_set_biometric,
        offline_list,
        offline_unlock,
        offline_unlock_biometric,
        offline_lock,
        offline_forget,
        remote_connect,
        remote_disconnect,
        remote_request,
        remote_update_login_key,
        biometric_capability,
        biometric_window_active,
        biometric_remote_status,
        biometric_remote_enroll,
        biometric_remote_login,
        biometric_remote_unlock,
        biometric_remote_forget,
        remote_save_file,
        remote_save_backup,
        desktop_updates_enabled,
        check_desktop_update,
        download_desktop_update,
        install_desktop_update,
        get_security_status,
        login_challenge,
        authenticator_status,
        init_pin_security,
        migrate_pin_security,
        lock_client,
        unlock_with_pin,
        unlock_with_biometric,
        set_local_biometric,
        recover_pin,
        quick_capture_append,
        ios_share_message,
        recognize_local_image,
        // [Unlocked] Security Policy & Workspaces
        update_security_policy,
        get_background_config,
        update_background_config,
        change_pin,
        list_workspaces,
        create_workspace,
        update_workspace,
        switch_workspace,
        unlock_independent_workspace,
        private_access_history,
        move_page_cross_workspace,
        // [Unlocked] Pages & Folders
        get_page_tree,
        list_trash,
        create_page,
        move_page,
        update_page_meta,
        trash_page,
        restore_page,
        purge_trash,
        get_folder_items,
        // [Unlocked] Blocks, Backlinks & Snapshots
        get_page_blocks,
        workspace_overview,
        record_page_visit,
        update_workbench_preferences,
        create_template_note,
        apply_block_mutations,
        apply_checked_block_mutations,
        get_page_draft,
        save_page_draft,
        delete_page_draft,
        get_snapshot_blocks,
        create_snapshot_copy,
        get_backlinks,
        get_block_preview,
        list_page_snapshots,
        create_page_snapshot,
        restore_page_snapshot,
        // [Unlocked] Encrypted Attachments
        ingest_attachment_path,
        ingest_attachment_bytes,
        open_attachment_external,
        // [Unlocked] Search & Tags
        search_workspace,
        search_history,
        library_index,
        update_canvas_position,
        delete_tag,
        list_tags,
        list_page_tags,
        change_page_tag,
        upsert_tag,
        set_page_tags,
        // [Unlocked] Cloud Sync & Import/Export
        configure_sync,
        join_cloud_workspace,
        test_sync_connection,
        trigger_sync,
        get_sync_status,
        sync_devices,
        download_workspace_files,
        export_markdown,
        export_page_document,
        export_vault_backup,
        restore_vault_backup,
        local_backup,
        export_transfer,
        import_markdown_folder,
        import_notion_zip,
        // [Unlocked] Multi-View Databases
        list_databases,
        get_database,
        get_database_by_page_id,
        get_row_database_context,
        create_database,
        update_database,
        create_database_field,
        update_database_field,
        delete_database_field,
        create_database_view,
        update_database_view,
        delete_database_view,
        create_database_row,
        update_database_row,
        delete_database_row,
        // [Unlocked] Local MCP Server
        get_mcp_status,
        update_mcp_config,
        regenerate_mcp_token,
    ])
}

fn resolve_data_dir(app: &tauri::App) -> PathBuf {
    if let Ok(custom) = std::env::var("CLOUDNOTES_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let folder = if cfg!(debug_assertions) {
        "CloudNotes-Dev"
    } else {
        "CloudNotes"
    };
    app.path()
        .app_data_dir()
        .map(|base| base.join(folder))
        .unwrap_or_else(|_| PathBuf::from(folder))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let specta_builder = build_specta_builder();

    let mut builder = tauri::Builder::default()
        .manage(RemoteState::default())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init());

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        builder = builder.plugin(tauri_plugin_global_shortcut::Builder::new().build());
    }

    let app = builder
        .register_asynchronous_uri_scheme_protocol("cn-remote", |ctx, req, responder| {
            let handle = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<RemoteState>();
                responder.respond(remote::serve_blob(&state, req).await);
            });
        })
        .register_asynchronous_uri_scheme_protocol("cn-blob", |ctx, request, responder| {
            let core = ctx.app_handle().state::<Arc<AppCoreService>>().inner().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(protocol::serve_cached_or_remote(&core, request).await);
            });
        })
        .invoke_handler(specta_builder.invoke_handler())
        .setup(move |app| {
            specta_builder.mount_events(app)?;
            #[cfg(desktop)]
            register_updater(app)?;

            let data_dir = resolve_data_dir(app);
            // 注册平台原生生物认证实现（macOS Touch ID / iOS Face ID & Touch ID / Android BiometricPrompt）
            cn_security::register_native_biometric_verifier(Arc::new(
                biometric::HostBiometricVerifier::new(data_dir.clone()),
            ));
            let core = Arc::new(
                AppCoreService::open_production(data_dir)
                    .map_err(|e| std::io::Error::other(e.to_string()))?,
            );
            let mcp_cfg = core
                .load_mcp_config()
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            let mcp_backend: Arc<dyn McpBackend> = core.clone();
            let mcp_handle = Arc::new(McpServerHandle::new(mcp_cfg.clone(), mcp_backend));
            app.manage(Arc::clone(&core));
            app.manage(NativeLogin::default());
            app.manage(Arc::clone(&mcp_handle));

            if mcp_cfg.enabled {
                let handle_clone = Arc::clone(&mcp_handle);
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = handle_clone.apply_config(mcp_cfg).await {
                        tracing::warn!("Failed to auto-start local MCP server: {err}");
                    }
                });
            }

            desktop_native::sync_window_privacy(app.handle(), &core);
            desktop_native::start_security_monitors(app.handle().clone(), Arc::clone(&core));
            desktop_native::start_background_auto_sync(app.handle().clone(), Arc::clone(&core));
            let backups = Arc::downgrade(&core);
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    let Some(core) = backups.upgrade() else { break };
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        core.sweep_trash_if_due();
                        core.run_due_backups();
                    }).await;
                }
            });

            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                let _ = desktop_native::setup_system_tray(app.handle(), Arc::clone(&core));
                desktop_native::setup_global_shortcuts(app.handle(), Arc::clone(&core));
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                if window.label() == "main" && !desktop_native::is_exit_allowed() {
                    let core = window.app_handle().state::<Arc<AppCoreService>>();
                    if core.get_background_config().close_to_tray {
                        api.prevent_close();
                        desktop_native::hide_main_window(window.app_handle());
                        if let Some(ev) = core.handle_system_lock_event(SystemLockEvent::Minimize) {
                            desktop_native::apply_lock_side_effects(window.app_handle(), &core, &ev);
                        }
                    }
                }
            }
            #[cfg(not(target_os = "macos"))]
            WindowEvent::Resized(_) => {
                if window.label() == "main" && window.is_minimized().unwrap_or(false) {
                    let core = window.app_handle().state::<Arc<AppCoreService>>();
                    if let Some(ev) = core.handle_system_lock_event(SystemLockEvent::Minimize) {
                        desktop_native::apply_lock_side_effects(window.app_handle(), &core, &ev);
                    }
                }
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("error while building CloudNotes Tauri application");

    #[cfg(target_os = "macos")]
    let mut stop_observing = None;
    app.run(move |app_handle, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Ready => stop_observing = desktop_native::observe_main_window(app_handle),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => desktop_native::show_and_focus_main(app_handle),
        RunEvent::Exit => {
            #[cfg(target_os = "macos")]
            if let Some(stop) = stop_observing.take() {
                stop();
            }
            if let Some(mcp) = app_handle.try_state::<Arc<McpServerHandle>>() {
                mcp.stop();
            }
            if let Some(core) = app_handle.try_state::<Arc<AppCoreService>>() {
                core.close_all_dbs_and_wipe_temps();
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use cn_core::{
        format_blob_uri, new_id, AppError, ApplyBlockMutationsInput, BlockMutation,
        CreatePageInput, CreateWorkspaceInput, IngestAttachmentBytesInput,
        InitMasterSecurityInput, LockMode, LockState, MovePageCrossWorkspaceInput, MovePageInput,
        NodeType, PinFormat, QuickCaptureInput, QuickCaptureTarget, RotateMasterPasswordInput,
        SearchQuery, SearchScope, UpdatePageMetaInput, UpdateSecurityPolicyInput,
        UpdateWorkspaceInput,
    };
    use cn_crypto::KdfParams;
    use cn_security::{ManualClock, MemoryKeyringStore, MockBiometricVerifier};
    use tempfile::TempDir;

    fn fast_test_kdf() -> KdfParams {
        KdfParams::fast_for_tests()
    }

    fn build_test_core() -> (TempDir, AppCoreService, Arc<ManualClock>) {
        let dir = TempDir::new().unwrap();
        let clock = Arc::new(ManualClock::new(1_797_820_800_000));
        let keyring = Arc::new(MemoryKeyringStore::new());
        let biometric = Arc::new(MockBiometricVerifier {
            available: true,
            verified: true,
        });
        let core = AppCoreService::open_with_dependencies(
            dir.path().to_path_buf(),
            keyring,
            clock.clone(),
            biometric,
            Some(fast_test_kdf()),
        )
        .unwrap();
        (dir, core, clock)
    }

    fn assert_client_locked<T: std::fmt::Debug>(res: cn_core::AppResult<T>) {
        match res {
            Err(AppError::ClientLocked { .. }) => {}
            other => panic!("expected AppError::ClientLocked, got {other:?}"),
        }
    }

    #[test]
    fn native_pin_unlock_survives_restarts_and_requires_all_words_for_reset() {
        let dir = TempDir::new().unwrap();
        let keyring = Arc::new(MemoryKeyringStore::new());
        let open = || {
            AppCoreService::open_with_dependencies(
                dir.path().to_owned(),
                keyring.clone(),
                Arc::new(ManualClock::new(1_797_820_800_000)),
                Arc::new(MockBiometricVerifier {
                    available: false,
                    verified: false,
                }),
                Some(fast_test_kdf()),
            )
            .unwrap()
        };
        let core = open();
        let init = core
            .init_pin_security(cn_core::InitPinInput {
                pin: "682951".into(),
                initial_workspace_name: None,
            })
            .unwrap();
        assert!(init.status.pin_only);
        assert_eq!(init.recovery_words.len(), 24);
        core.lock_client(false, "test");
        core.unlock_with_pin("682951").unwrap();
        core.change_pin("682951", "396125").unwrap();
        drop(core);

        let core = open();
        assert_eq!(core.get_security_status().lock_state, LockState::DeepLocked);
        assert!(core.unlock_with_pin("682951").is_err());
        core.unlock_with_pin("396125").unwrap();
        core.lock_client(true, "test");
        let recover = |words| {
            core.recover_pin(cn_core::RecoverPinInput {
                mnemonic_words: words,
                pin: "815609".into(),
            })
        };
        assert!(recover(init.recovery_words[..3].to_vec()).is_err());
        assert_eq!(core.get_security_status().lock_state, LockState::DeepLocked);
        recover(init.recovery_words).unwrap();
        drop(core);

        let core = open();
        assert!(core.unlock_with_pin("396125").is_err());
        core.unlock_with_pin("815609").unwrap();
        assert_eq!(
            core.list_workspaces().unwrap()[0].id,
            init.default_workspace_id
        );
    }

    #[test]
    fn test_full_security_lifecycle_locked_ipc_rejection_and_blob_range_protocol() {
        let (_dir, core, clock) = build_test_core();

        // 0. Uninitialized status
        let initial = core.get_security_status();
        assert!(!initial.initialized);
        assert_eq!(initial.lock_state, LockState::DeepLocked);

        // 1. Initialize master security + 6-digit PIN + keychain + default encrypted workspace
        let init_res = core
            .init_master_security(InitMasterSecurityInput {
                master_password: "MasterPassword#2026!".to_string(),
                pin_code: Some("135790".to_string()),
                pin_format: Some(PinFormat::Digits6),
                enable_biometric: true,
                enable_keychain: true,
                initial_workspace_name: Some("工作研发".to_string()),
            })
            .unwrap();
        assert_eq!(init_res.recovery_words.len(), 24);
        assert_eq!(init_res.status.lock_state, LockState::Unlocked);
        let ws1_id = init_res.default_workspace_id;

        // 2. Create a 2nd encrypted workspace (SharedMaster) and a 3rd independent-password workspace
        let ws2 = core
            .create_workspace(CreateWorkspaceInput {
                name: "个人知识库".to_string(),
                icon: Some("📚".to_string()),
                accent_color: Some("#16a34a".to_string()),
                custom_path: None,
                independent_password: None,
            })
            .unwrap();
        assert!(ws2.is_encrypted);

        let ws3 = core
            .create_workspace(CreateWorkspaceInput {
                name: "机密保险库".to_string(),
                icon: Some("🛡️".to_string()),
                accent_color: Some("#dc2626".to_string()),
                custom_path: None,
                independent_password: Some("UltraSecretVault#99".to_string()),
            })
            .unwrap();
        assert!(ws3.is_encrypted);

        // Switch to ws1 -> evicts independent ws3 keys
        core.switch_workspace(&ws1_id).unwrap();
        assert_eq!(core.list_workspaces().unwrap().len(), 3);

        // 3. Create page, blocks, snapshot, tag, and a multi-chunk (180 KiB) encrypted attachment in ws1
        let page = core
            .create_page(CreatePageInput {
                workspace_id: ws1_id.clone(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: "端到端加密测试页".to_string(),
                icon: Some("📄".to_string()),
                template_id: None,
                is_template: Some(false),
            })
            .unwrap();

        let block_id = new_id();
        let mut_res = core
            .apply_block_mutations(ApplyBlockMutationsInput {
                workspace_id: ws1_id.clone(),
                page_id: page.id.clone(),
                mutations: vec![BlockMutation::UpsertBlock {
                    id: block_id.clone(),
                    parent_id: None,
                    order_key: "a0".to_string(),
                    block_type: "paragraph".to_string(),
                    props_json: "{}".to_string(),
                    content_json: r#"[{"type":"text","text":"机密正文内容 SECRET_PROBES"}]"#
                        .to_string(),
                    plain_text: "机密正文内容 SECRET_PROBES".to_string(),
                }],
            })
            .unwrap();
        assert_eq!(mut_res.applied_count, 1);

        let snap = core
            .create_page_snapshot(&ws1_id, &page.id, Some("manual"))
            .unwrap();
        assert_eq!(snap.block_count, 1);

        let payload: Vec<u8> = (0..(180 * 1024))
            .map(|i| ((i * 31 + 17) % 251) as u8)
            .collect();
        let att = core
            .ingest_attachment_bytes(IngestAttachmentBytesInput {
                workspace_id: ws1_id.clone(),
                page_id: page.id.clone(),
                block_id: Some(block_id.clone()),
                original_name: "demo_video.mp4".to_string(),
                mime_type: Some("video/mp4".to_string()),
                bytes: payload.clone(),
            })
            .unwrap();

        // Prepare an external temp file and verify it gets wiped on lock!
        let temp_file = core.prepare_attachment_external(&ws1_id, &att.id).unwrap();
        assert!(temp_file.exists());

        // 4. Verify `cn-blob://` range decryption works while unlocked (both standard & Windows WebView2 URLs)
        let uri_std = format_blob_uri(&ws1_id, &att.blob_id);
        let uri_win = format!("http://cn-blob.localhost/{}/{}", ws1_id, att.id);

        // Cross-chunk range spanning chunk 0 -> chunk 1 -> chunk 2 (bytes 65000..132000)
        let r1 = protocol::serve_blob_request(&core, &uri_std, Some("bytes=65000-131999"));
        assert_eq!(r1.status, 206);
        assert_eq!(r1.content_type, "video/mp4");
        assert_eq!(
            r1.content_range.as_deref(),
            Some("bytes 65000-131999/184320")
        );
        assert_eq!(r1.body.as_slice(), &payload[65000..132000]);

        // Windows WebView2 rewritten URL full fetch (200 OK)
        let r2 = protocol::serve_blob_request(&core, &uri_win, None);
        assert_eq!(r2.status, 200);
        assert_eq!(r2.body, payload);

        // 5. Lock client (QuickLocked) -> temp_external wiped + EVERY protected handler MUST return ClientLocked!
        let (ev_quick, st_quick) = core.lock_client(false, "test_quick_lock");
        assert_eq!(ev_quick.lock_state, LockState::QuickLocked);
        assert_eq!(st_quick.lock_state, LockState::QuickLocked);
        assert!(!temp_file.exists(), "temp_external file MUST be wiped on lock");

        assert_client_locked(core.list_workspaces());
        assert_client_locked(core.create_workspace(CreateWorkspaceInput {
            name: "blocked".into(),
            icon: None,
            accent_color: None,
            custom_path: None,
            independent_password: None,
        }));
        assert_client_locked(core.update_workspace(UpdateWorkspaceInput {
            workspace_id: ws1_id.clone(),
            name: Some("blocked".into()),
            icon: None,
            accent_color: None,
        }));
        assert_client_locked(core.switch_workspace(&ws2.id));
        assert_client_locked(core.unlock_independent_workspace(&ws3.id, "UltraSecretVault#99"));
        assert_client_locked(core.move_page_cross_workspace(MovePageCrossWorkspaceInput {
            source_workspace_id: ws1_id.clone(),
            target_workspace_id: ws2.id.clone(),
            page_id: page.id.clone(),
            target_parent_id: None,
            copy_only: true,
        }));
        assert_client_locked(core.get_page_tree(&ws1_id));
        assert_client_locked(core.list_trash(&ws1_id));
        assert_client_locked(core.create_page(CreatePageInput {
            workspace_id: ws1_id.clone(),
            parent_id: None,
            after_page_id: None,
            node_type: NodeType::Document,
            title: "nope".into(),
            icon: None,
            template_id: None,
            is_template: None,
        }));
        assert_client_locked(core.move_page(MovePageInput {
            workspace_id: ws1_id.clone(),
            page_id: page.id.clone(),
            new_parent_id: None,
            prev_order_key: None,
            next_order_key: None,
        }));
        assert_client_locked(core.update_page_meta(UpdatePageMetaInput {
            workspace_id: ws1_id.clone(),
            page_id: page.id.clone(),
            title: Some("nope".into()),
            icon: None,
            cover_json: None,
            page_props: None,
            is_favorite: None,
            is_template: None,
            is_node_locked: None,
            node_lock_meta_json: None,
        }));
        assert_client_locked(core.trash_page(&ws1_id, &page.id));
        assert_client_locked(core.restore_page(&ws1_id, &page.id));
        assert_client_locked(core.purge_trash(&ws1_id, None));
        assert_client_locked(core.get_folder_items(&ws1_id, &page.id));
        assert_client_locked(core.get_page_blocks(&ws1_id, &page.id));
        assert_client_locked(core.apply_block_mutations(ApplyBlockMutationsInput {
            workspace_id: ws1_id.clone(),
            page_id: page.id.clone(),
            mutations: vec![],
        }));
        assert_client_locked(core.get_backlinks(&ws1_id, &page.id, None));
        assert_client_locked(core.get_block_preview(&ws1_id, &block_id));
        assert_client_locked(core.list_page_snapshots(&ws1_id, &page.id));
        assert_client_locked(core.create_page_snapshot(&ws1_id, &page.id, None));
        assert_client_locked(core.restore_page_snapshot(&ws1_id, &page.id, &snap.id, &Default::default()));
        assert_client_locked(core.ingest_attachment_bytes(IngestAttachmentBytesInput {
            workspace_id: ws1_id.clone(),
            page_id: page.id.clone(),
            block_id: None,
            original_name: "a.txt".into(),
            mime_type: None,
            bytes: b"x".to_vec(),
        }));
        assert_client_locked(core.prepare_attachment_external(&ws1_id, &att.id));
        assert_client_locked(core.search_workspace(SearchQuery {
            query: "SECRET_PROBES".into(),
            workspace_ids: None,
            scope: SearchScope::All,
            updated_since: None,
            tag_ids: None,
            limit: Some(10),
        }));
        assert_client_locked(core.list_tags(&ws1_id));
        assert_client_locked(core.upsert_tag(&ws1_id, None, "t", "blue"));
        assert_client_locked(core.set_page_tags(&ws1_id, &page.id, &[]));
        assert_client_locked(core.update_security_policy(UpdateSecurityPolicyInput {
            new_pin: None,
            clear_pin: None,
            current_master_password: None,
            policy: st_quick.policy.clone(),
        }));
        assert_client_locked(core.rotate_master_password(RotateMasterPasswordInput {
            current_master_password: "MasterPassword#2026!".into(),
            new_master_password: "NewPassword#2026!".into(),
        }));
        // Blind capture disabled by default -> rejected when locked
        assert_client_locked(core.quick_capture_append(QuickCaptureInput {
            workspace_id: None,
            target: QuickCaptureTarget::Inbox,
            text: "blind note".into(),
        }));

        // `cn-blob://` MUST return HTTP 403 while locked!
        let r_locked = protocol::serve_blob_request(&core, &uri_std, Some("bytes=0-100"));
        assert_eq!(r_locked.status, 403);
        assert!(r_locked.body.is_empty());

        // 6. Advance clock beyond grace period (900s) -> escalates to DeepLocked & closes ALL VaultDbs!
        clock.advance_secs(905);
        let escalated = core.poll_grace_escalation().expect("should escalate");
        assert_eq!(escalated.lock_state, LockState::DeepLocked);
        assert_eq!(core.open_db_count(), 0, "all VaultDbs MUST be closed on DeepLocked");
        assert_eq!(core.security().unlocked_workspace_count(), 0);
        match core.get_page_tree(&ws1_id) {
            Err(AppError::ClientLocked { mode: LockMode::Deep }) => {}
            other => panic!("expected Deep lock error, got {other:?}"),
        }

        // 7. Unlock from DeepLocked via PIN + OS Keyring -> workspaces & `cn-blob://` work again!
        let st_unlocked = core.unlock_with_pin("135790").unwrap();
        assert_eq!(st_unlocked.lock_state, LockState::Unlocked);

        let r_after = protocol::serve_blob_request(&core, &uri_std, Some("bytes=1000-2023"));
        assert_eq!(r_after.status, 206);
        assert_eq!(r_after.body.as_slice(), &payload[1000..2024]);

        // Cross-workspace copy re-encrypts attachment with ws2's independent BLOB_MASTER_KEY
        let moved = core
            .move_page_cross_workspace(MovePageCrossWorkspaceInput {
                source_workspace_id: ws1_id.clone(),
                target_workspace_id: ws2.id.clone(),
                page_id: page.id.clone(),
                target_parent_id: None,
                copy_only: true,
            })
            .unwrap();
        let ws2_folder = core.get_folder_items(&ws2.id, &moved.id).unwrap();
        assert_eq!(ws2_folder.attachments.len(), 1);
        let ws2_blob_resp =
            protocol::serve_blob_request(&core, &ws2_folder.attachments[0].blob_uri, None);
        assert_eq!(ws2_blob_resp.status, 200);
        assert_eq!(ws2_blob_resp.body, payload);

        // Rotate master password across SharedMaster workspaces
        let rot = core
            .rotate_master_password(RotateMasterPasswordInput {
                current_master_password: "MasterPassword#2026!".into(),
                new_master_password: "RotatedMaster#2027!".into(),
            })
            .unwrap();
        assert_eq!(rot.workspaces_rotated, 2);

        // Deep lock and verify new master password unlocks cleanly
        core.lock_client(true, "manual_deep");
        assert_eq!(core.open_db_count(), 0);
        core.unlock_with_password("RotatedMaster#2027!").unwrap();
        let hits = core
            .search_workspace(SearchQuery {
                query: "SECRET_PROBES".into(),
                workspace_ids: Some(vec![ws1_id]),
                scope: SearchScope::All,
                updated_since: None,
                tag_ids: None,
                limit: Some(10),
            })
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn test_blind_quick_capture_recovery_kit_and_zero_plaintext_canary() {
        let (dir, core, _clock) = build_test_core();

        let init = core
            .init_master_security(InitMasterSecurityInput {
                master_password: "InitialPassword#2026!".to_string(),
                pin_code: Some("246810".to_string()),
                pin_format: Some(PinFormat::Digits6),
                enable_biometric: false,
                enable_keychain: true,
                initial_workspace_name: Some("安全测试空间".to_string()),
            })
            .unwrap();
        let ws1 = init.default_workspace_id;
        let ws2 = core
            .create_workspace(CreateWorkspaceInput {
                name: "第二加密空间".to_string(),
                icon: None,
                accent_color: None,
                custom_path: None,
                independent_password: None,
            })
            .unwrap();

        let canary = "CANARY_TAURI_ZERO_LEAK_998877";
        let p = core
            .create_page(CreatePageInput {
                workspace_id: ws1.clone(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: format!("探针页 {canary}"),
                icon: None,
                template_id: None,
                is_template: Some(false),
            })
            .unwrap();
        core.apply_block_mutations(ApplyBlockMutationsInput {
            workspace_id: ws1.clone(),
            page_id: p.id.clone(),
            mutations: vec![BlockMutation::UpsertBlock {
                id: new_id(),
                parent_id: None,
                order_key: "a0".to_string(),
                block_type: "paragraph".to_string(),
                props_json: "{}".to_string(),
                content_json: format!(r#"[{{"type":"text","text":"{canary}"}}]"#),
                plain_text: canary.to_string(),
            }],
        })
        .unwrap();

        // Enable blind quick capture when locked
        let mut policy = core.get_security_status().policy;
        policy.blind_quick_capture_when_locked = true;
        core.update_security_policy(UpdateSecurityPolicyInput {
            new_pin: None,
            clear_pin: None,
            current_master_password: None,
            policy,
        })
        .unwrap();

        // Deep lock -> enqueue blind capture with canary
        core.lock_client(true, "deep_before_blind");
        let blind_res = core
            .quick_capture_append(QuickCaptureInput {
                workspace_id: None,
                target: QuickCaptureTarget::Inbox,
                text: format!("锁屏灵感 {canary}"),
            })
            .unwrap();
        assert!(blind_res.queued_blind);

        // Scan EVERY file under data_dir while locked -> assert ZERO occurrences of canary!
        fn scan_dir_for_bytes(root: &std::path::Path, needle: &[u8]) -> usize {
            let mut hits = 0;
            if let Ok(entries) = std::fs::read_dir(root) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        hits += scan_dir_for_bytes(&path, needle);
                    } else if let Ok(bytes) = std::fs::read(&path) {
                        if bytes.windows(needle.len()).any(|w| w == needle) {
                            hits += 1;
                        }
                    }
                }
            }
            hits
        }
        assert_eq!(
            scan_dir_for_bytes(dir.path(), canary.as_bytes()),
            0,
            "plaintext canary leaked onto disk!"
        );

        // Recover BOTH SharedMaster workspaces using the 24-word recovery kit!
        core.unlock_with_recovery_kit(cn_core::UnlockRecoveryInput {
            mnemonic_words: init.recovery_words,
            new_master_password: "RecoveredPassword#2028!".to_string(),
            new_pin: Some("998877".to_string()),
            new_pin_format: Some(PinFormat::Digits6),
        })
        .unwrap();

        // Both workspaces are unlocked and blind capture was auto-drained into Inbox!
        assert!(core.security().is_workspace_unlocked(&ws1));
        assert!(core.security().is_workspace_unlocked(&ws2.id));
        let hits = core
            .search_workspace(SearchQuery {
                query: canary.to_string(),
                workspace_ids: Some(vec![ws1.clone()]),
                scope: SearchScope::All,
                updated_since: None,
                tag_ids: None,
                limit: Some(20),
            })
            .unwrap();
        assert!(
            hits.len() >= 3,
            "expected page title, block, and drained blind capture in Inbox, got {}",
            hits.len()
        );

        // Protocol edge cases: 404 for unknown blob, 416 for out-of-range
        let not_found =
            protocol::serve_blob_request(&core, &format_blob_uri(&ws1, "nonexistent_blob"), None);
        assert_eq!(not_found.status, 404);

        let att = core
            .ingest_attachment_bytes(IngestAttachmentBytesInput {
                workspace_id: ws1.clone(),
                page_id: p.id,
                block_id: None,
                original_name: "tiny.txt".to_string(),
                mime_type: Some("text/plain".to_string()),
                bytes: b"0123456789".to_vec(),
            })
            .unwrap();
        let suffix = protocol::serve_blob_request(
            &core,
            &format_blob_uri(&ws1, &att.blob_id),
            Some("bytes=-4"),
        );
        assert_eq!(suffix.status, 206);
        assert_eq!(suffix.body, b"6789");

        let oob = protocol::serve_blob_request(
            &core,
            &format_blob_uri(&ws1, &att.blob_id),
            Some("bytes=999-1000"),
        );
        assert_eq!(oob.status, 416);
    }

    #[test]
    fn test_specta_builder_registers_all_commands() {
        // Ensures tauri-specta command collection compiles cleanly with all 65 commands.
        let _builder = build_specta_builder();
    }

    #[tokio::test]
    async fn test_real_app_core_mcp_server_and_database_e2e() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (_dir, core, _clock) = build_test_core();
        let core = Arc::new(core);
        let init = core
            .init_master_security(InitMasterSecurityInput {
                master_password: "StrongPassword#2026!".to_string(),
                pin_code: Some("246810".to_string()),
                pin_format: Some(PinFormat::Digits6),
                initial_workspace_name: Some("MCP Space".to_string()),
                enable_biometric: false,
                enable_keychain: false,
            })
            .unwrap();
        let ws_id = init.default_workspace_id;

        // Create a multi-view database inside AppCoreService
        let db = core
            .create_database(cn_core::CreateDatabaseInput {
                workspace_id: ws_id.clone(),
                parent_id: None,
                page_id: None,
                title: "🚀 产品待办多维表".to_string(),
                icon: Some("🚀".to_string()),
                description: Some("供 MCP 读写测试".to_string()),
                is_inline: false,
                auto_id_prefix: Some("PRD".to_string()),
            })
            .unwrap();

        let mut cfg = core.load_mcp_config().unwrap();
        cfg.enabled = true;
        cfg.port = 0; // Let OS pick a free ephemeral loopback port
        let token = cfg.auth_token.clone();

        let backend: Arc<dyn McpBackend> = core.clone();
        let handle = Arc::new(McpServerHandle::new(cfg.clone(), backend));
        let status = handle.apply_config(cfg).await.unwrap();
        assert!(status.running);
        let port: u16 = status
            .endpoint_url
            .trim_start_matches("http://127.0.0.1:")
            .trim_end_matches("/mcp")
            .parse()
            .unwrap();

        async fn post_mcp(port: u16, token: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            let payload = serde_json::to_string(&body).unwrap();
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
            stream.write_all(req.as_bytes()).await.unwrap();
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).await.unwrap();
            let resp_str = String::from_utf8_lossy(&buf);
            let (head, body_str) = resp_str.split_once("\r\n\r\n").unwrap();
            let status_code: u16 = head
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap();
            let json = serde_json::from_str(body_str).unwrap_or(serde_json::Value::Null);
            (status_code, json)
        }

        // 1. tools/call query_database works while unlocked
        let (code, resp) = post_mcp(
            port,
            &token,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "query_database",
                    "arguments": {
                        "workspace_id": ws_id,
                        "database_id": db.database.id
                    }
                }
            }),
        )
        .await;
        assert_eq!(code, 200);
        assert!(resp["error"].is_null(), "unexpected error: {resp}");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("产品待办多维表"));

        // 2. tools/call create_database_row works while unlocked
        let (code, resp) = post_mcp(
            port,
            &token,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "create_database_row",
                    "arguments": {
                        "workspace_id": ws_id,
                        "database_id": db.database.id,
                        "title": "✨ MCP 写入的任务",
                        "icon": "✨"
                    }
                }
            }),
        )
        .await;
        assert_eq!(code, 200);
        assert!(resp["error"].is_null(), "unexpected error: {resp}");
        let updated = core.get_database(&ws_id, &db.database.id).unwrap();
        assert_eq!(updated.rows.len(), 3);

        // 3. Lock CloudNotes -> MCP MUST enforce SecurityGuard (-32001)
        let _ = core.lock_client(false, "test");
        let (code, resp) = post_mcp(
            port,
            &token,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "list_workspaces",
                    "arguments": {}
                }
            }),
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(resp["error"]["code"].as_i64(), Some(-32001));

        // 4. Background run config defaults to close_to_tray & persists cleanly
        let bg_default = core.get_background_config();
        assert!(bg_default.close_to_tray);
        assert!(bg_default.background_auto_sync);
        let updated_bg = core
            .update_background_config(
                cn_core::BackgroundRunConfig {
                    close_to_tray: false,
                    background_auto_sync: true,
                    launch_at_startup: false,
                },
                false,
            )
            .unwrap();
        assert!(!updated_bg.close_to_tray);
        assert!(!core.get_background_config().close_to_tray);

        handle.stop();
    }
}
