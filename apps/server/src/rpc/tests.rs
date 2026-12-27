use super::*;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::json;
use std::io::Cursor;
use zip::ZipArchive;

#[test]
fn rejects_native_commands_and_host_paths() {
    let dir = tempfile::tempdir().unwrap();
    let core = AppCoreService::open_web(dir.path().into(), [1; 32]).unwrap();
    for cmd in [
        "ingest_attachment_path",
        "open_attachment_external",
        "unlock_with_pin",
        "unlock_with_biometric",
        "import_markdown_folder",
        "import_notion_zip",
        "configure_sync",
        "test_sync_connection",
        "trigger_sync",
        "get_mcp_status",
        "update_mcp_config",
        "regenerate_mcp_token",
        "update_background_config",
    ] {
        assert!(
            matches!(
                dispatch(&core, cmd, json!({})),
                Err(AppError::InvalidInput(_))
            ),
            "{cmd}"
        );
    }
    for (cmd, request) in [
        (
            "create_workspace",
            json!({"name":"Unsafe", "custom_path":"/tmp/other"}),
        ),
        (
            "export_page_document",
            json!({
                "workspace_id":"test", "page_id":"page", "format":"docx", "output_file_path":"../file"
            }),
        ),
        (
            "export_page_document",
            json!({"workspace_id":"test","page_id":"page","format":"pdf"}),
        ),
        (
            "export_markdown",
            json!({"workspace_id":"test","output_dir":"../file","use_wikilinks":false}),
        ),
        (
            "export_vault_backup",
            json!({"workspace_id":"test","output_file_path":"../file"}),
        ),
        (
            "init_master_security",
            json!({
                "master_password":"test12345","enable_keychain":false,"enable_biometric":false,"pin_code":"123456"
            }),
        ),
    ] {
        assert!(
            matches!(
                dispatch(&core, cmd, json!({"input":request})),
                Err(AppError::InvalidInput(_))
            ),
            "{cmd}"
        );
    }
    assert!(matches!(
        blob(&core, "ws", "../file"),
        Err(AppError::InvalidInput(_))
    ));
    assert!(matches!(
        blob(&core, "../ws", "file"),
        Err(AppError::InvalidInput(_))
    ));
    assert!(matches!(
        dispatch(
            &core,
            "purge_trash",
            json!({"workspaceId":"ws", "pageId":"typo"})
        ),
        Err(AppError::InvalidInput(_))
    ));
}

#[test]
fn encrypted_web_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let core = AppCoreService::open_web(dir.path().into(), [2; 32]).unwrap();
    let rpc = |cmd: &str, args| dispatch(&core, cmd, args).unwrap();
    let init = rpc(
        "init_master_security",
        json!({"input":{
            "master_password":"Test-Password-1", "enable_keychain":true, "enable_biometric":false
        }}),
    );
    assert_eq!(init["status"]["policy"]["keychain_enabled"], false);
    let ws = init["default_workspace_id"].as_str().unwrap();
    let workspaces = rpc("list_workspaces", json!({}));
    assert_eq!(workspaces[0]["local_path"], "");
    let mut policy = init["status"]["policy"].clone();
    policy["pin_enabled"] = true.into();
    assert!(matches!(
        dispatch(
            &core,
            "update_security_policy",
            json!({"input":{"policy":policy, "new_pin":"1234"}})
        ),
        Err(AppError::InvalidInput(_))
    ));

    let page = rpc(
        "create_page",
        json!({"input":{
            "workspace_id":ws, "title":"Browser", "node_type":"document"
        }}),
    );
    let id = &page["id"];
    let args = json!({"workspaceId":ws, "pageId":id});
    let workspace = json!({"workspaceId":ws});
    let cache = rpc("draft_cache_key", workspace.clone());
    assert_eq!(cache[1].as_array().unwrap().len(), 32);
    rpc("record_page_visit", args.clone());
    rpc("update_workbench_preferences", json!({"workspaceId":ws, "prefs":{"daily":true}}));
    let overview = rpc("workspace_overview", workspace.clone());
    assert_eq!(overview["recent"][0], *id);
    assert_eq!(overview["preferences"]["daily"], true);
    let block = json!({
        "kind":"upsert_block", "id":cn_core::new_id(), "order_key":"a0",
        "block_type":"paragraph", "props_json":"{}", "content_json":"[]", "plain_text":"saffron"
    });
    let updated = rpc(
        "apply_block_mutations",
        json!({"input":{
            "workspace_id":ws, "page_id":id, "mutations":[block]
        }}),
    );
    assert_eq!(updated["applied_count"], 1);
    let mut stale = block.clone();
    stale["plain_text"] = json!("stale edit");
    let mut requested = json!({"input":{
        "workspace_id":ws, "page_id":id, "mutations":[stale],
        "expected_hlcs":updated["block_hlcs"], "resolving_conflict":false
    }});
    requested["input"]["expected_hlcs"][block["id"].as_str().unwrap()] = json!("v0");
    assert!(matches!(
        dispatch(&core, "apply_checked_block_mutations", requested),
        Err(AppError::BlockConflict)
    ));
    let history_args = json!({"workspaceId":ws,"term":"saffron"});
    assert_eq!(rpc("search_history", history_args)[0], "saffron");
    assert!(rpc("library_index", workspace.clone())["attachments"].is_array());
    let history = rpc(
        "create_page_snapshot",
        json!({"workspaceId":ws,"pageId":id,"reason":"manual"}),
    );
    let mut restore = json!({"workspaceId":ws,"pageId":id,"snapshotId":history["id"]});
    assert!(matches!(
        dispatch(&core, "restore_page_snapshot", restore.clone()),
        Err(AppError::InvalidInput(_))
    ));
    restore["expectedHlcs"] = json!({});
    assert!(matches!(
        dispatch(&core, "restore_page_snapshot", restore.clone()),
        Err(AppError::BlockConflict)
    ));
    restore["expectedHlcs"] = updated["block_hlcs"].clone();
    let restored = rpc("restore_page_snapshot", restore);
    assert_eq!(restored["blocks"][0]["plain_text"], "saffron");
    let search = rpc(
        "search_workspace",
        json!({"query":{"query":"saffron", "scope":"all"}}),
    );
    assert_eq!(search[0]["page_id"], *id);
    let tag = rpc(
        "upsert_tag",
        json!({"workspaceId":ws, "name":"Testing", "color":"blue"}),
    );
    let tags = rpc(
        "set_page_tags",
        json!({"workspaceId":ws,"pageId":id,"tagIds":[tag["id"]]}),
    );
    assert_eq!(tags[0]["name"], "Testing");

    let db = rpc(
        "create_database",
        json!({"input":{
            "workspace_id":ws, "title":"Tasks", "is_inline":false
        }}),
    );
    let database_id = &db["database"]["id"];
    rpc(
        "create_database_row",
        json!({"input":{
            "workspace_id":ws, "database_id":database_id, "title":"Test"
        }}),
    );
    let full = rpc(
        "get_database",
        json!({"workspaceId":ws,"databaseId":database_id}),
    );
    assert!(full["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["title"] == "Test"));

    let attachment = rpc(
        "ingest_attachment_bytes",
        json!({"input":{
            "workspace_id":ws, "page_id":id, "original_name":"test.txt",
            "mime_type":"text/plain", "bytes_base64":BASE64.encode("sample")
        }}),
    );
    let blob_id = attachment["blob_id"].as_str().unwrap();
    for key in [blob_id, attachment["id"].as_str().unwrap()] {
        let (mime, bytes) = blob(&core, ws, key).unwrap();
        assert_eq!(mime, "text/plain");
        assert_eq!(bytes, b"sample");
    }
    let md = rpc(
        "export_page_document",
        json!({"input":{
            "workspace_id":ws, "page_id":id, "format":"markdown"
        }}),
    );
    assert_eq!(md["output_path"], "page.md");
    assert!(
        String::from_utf8(BASE64.decode(md["bytes_base64"].as_str().unwrap()).unwrap())
            .unwrap()
            .contains("Browser")
    );
    for (cmd, params, entry) in [
        (
            "export_page_document",
            json!({"workspace_id":ws,"page_id":id,"format":"docx"}),
            "word/document.xml",
        ),
        (
            "export_markdown",
            json!({"workspace_id":ws, "use_wikilinks":false}),
            "Browser.md",
        ),
        (
            "export_vault_backup",
            json!({"workspace_id":ws}),
            "vault.meta",
        ),
    ] {
        let result = rpc(cmd, json!({"input":params}));
        let bytes = BASE64
            .decode(result["bytes_base64"].as_str().unwrap())
            .unwrap();
        let zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
        assert!(zip.file_names().any(|path| path == entry));
    }

    let status = rpc("lock_client", json!({"deep":false}));
    assert_eq!(status["lock_state"], "deep_locked");
    assert!(matches!(
        blob(&core, ws, blob_id),
        Err(AppError::ClientLocked { .. })
    ));
    for (cmd, params) in [
        ("get_page_blocks", args.clone()),
        ("draft_cache_key", workspace.clone()),
        ("workspace_overview", workspace.clone()),
        ("record_page_visit", args.clone()),
        ("create_template_note", json!({"workspaceId":ws,"template":"daily","date":"2026-12-25","automatic":false})),
        ("list_workspaces", json!({})),
        ("export_vault_backup", json!({"input":{"workspace_id":ws}})),
        (
            "export_page_document",
            json!({"input":{"workspace_id":ws,"page_id":id,"format":"markdown"}}),
        ),
        (
            "export_markdown",
            json!({"input":{"workspace_id":ws,"use_wikilinks":false}}),
        ),
        (
            "quick_capture_append",
            json!({"input":{"text":"locked","target":"inbox"}}),
        ),
    ] {
        assert!(
            matches!(
                dispatch(&core, cmd, params),
                Err(AppError::ClientLocked { .. })
            ),
            "{cmd}"
        );
    }
    assert!(dispatch(
        &core,
        "init_master_security",
        json!({"input":{
            "master_password":"Replace-Password", "enable_keychain":false, "enable_biometric":false
        }})
    )
    .is_err());
    assert_eq!(
        rpc("get_security_status", json!({}))["lock_state"],
        "deep_locked"
    );
    drop(core);

    let reopened = AppCoreService::open_web(dir.path().into(), [2; 32]).unwrap();
    dispatch(
        &reopened,
        "unlock_with_password",
        json!({"masterPassword":"Test-Password-1"}),
    )
    .unwrap();
    let contents = dispatch(&reopened, "get_page_blocks", args).unwrap();
    assert!(dispatch(&reopened, "draft_cache_key", workspace).unwrap() == cache);
    assert_eq!(contents["blocks"][0]["plain_text"], "saffron");
    assert_eq!(blob(&reopened, ws, blob_id).unwrap().1, b"sample");

    let rotate = |current| {
        dispatch(
            &reopened,
            "rotate_master_password",
            json!({"input":{
                "current_master_password":current, "new_master_password":"Test-Password-2"
            }}),
        )
    };
    assert!(matches!(
        rotate("wrong-password"),
        Err(AppError::InvalidCredentials { .. })
    ));
    assert_eq!(rotate("Test-Password-1").unwrap()["workspaces_rotated"], 1);
    dispatch(&reopened, "lock_client", json!({"deep":true})).unwrap();
    assert!(matches!(
        dispatch(
            &reopened,
            "unlock_with_password",
            json!({"masterPassword":"Test-Password-1"})
        ),
        Err(AppError::InvalidCredentials { .. })
    ));
    assert!(matches!(
        blob(&reopened, ws, blob_id),
        Err(AppError::ClientLocked { .. })
    ));
    dispatch(
        &reopened,
        "unlock_with_password",
        json!({"masterPassword":"Test-Password-2"}),
    )
    .unwrap();
    assert_eq!(blob(&reopened, ws, blob_id).unwrap().1, b"sample");
}
