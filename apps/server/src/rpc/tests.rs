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
        "init_master_security",
        "unlock_with_password",
        "unlock_with_recovery_kit",
        "rotate_master_password",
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
        assert_eq!(
            dispatch(&core, cmd, json!({})).unwrap_err().to_string(),
            unsupported().to_string(),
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
        ("init_pin_security", json!({"pin":"1234"})),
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
    let init = rpc("init_pin_security", json!({"input":{"pin":"682951"}}));
    assert_eq!(init["status"]["pin_only"], true);
    assert_eq!(init["status"]["pin_enabled"], true);
    let ws = init["default_workspace_id"].as_str().unwrap();
    let workspaces = rpc("list_workspaces", json!({}));
    assert_eq!(workspaces[0]["local_path"], "");
    let mut policy = init["status"]["policy"].clone();
    assert!(matches!(
        dispatch(
            &core,
            "update_security_policy",
            json!({"input":{"policy":policy, "new_pin":"396125"}})
        ),
        Err(AppError::InvalidInput(_))
    ));
    policy["pin_enabled"] = false.into();
    assert!(matches!(
        dispatch(
            &core,
            "update_security_policy",
            json!({"input":{"policy":policy, "clear_pin":true}})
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

    let status = rpc("lock_client", json!({"deep":true}));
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
        "init_pin_security",
        json!({"input":{"pin":"396125"}})
    )
    .is_err());
    assert_eq!(
        rpc("get_security_status", json!({}))["lock_state"],
        "deep_locked"
    );
    drop(core);

    let reopened = AppCoreService::open_web(dir.path().into(), [2; 32]).unwrap();
    dispatch(&reopened, "unlock_with_pin", json!({"pin":"682951"})).unwrap();
    let contents = dispatch(&reopened, "get_page_blocks", args).unwrap();
    assert!(dispatch(&reopened, "draft_cache_key", workspace).unwrap() == cache);
    assert_eq!(contents["blocks"][0]["plain_text"], "saffron");
    assert_eq!(blob(&reopened, ws, blob_id).unwrap().1, b"sample");

    let change = |current| {
        dispatch(
            &reopened,
            "change_pin",
            json!({"currentPin":current, "newPin":"396125"}),
        )
    };
    assert!(matches!(
        change("815609"),
        Err(AppError::InvalidCredentials { .. })
    ));
    assert_eq!(change("682951").unwrap()["pin_only"], true);
    dispatch(&reopened, "lock_client", json!({"deep":true})).unwrap();
    assert!(matches!(
        dispatch(&reopened, "unlock_with_pin", json!({"pin":"682951"})),
        Err(AppError::InvalidCredentials { .. })
    ));
    assert!(matches!(
        blob(&reopened, ws, blob_id),
        Err(AppError::ClientLocked { .. })
    ));
    dispatch(&reopened, "unlock_with_pin", json!({"pin":"396125"})).unwrap();
    assert_eq!(blob(&reopened, ws, blob_id).unwrap().1, b"sample");
}

#[test]
fn offline_blobs_verify_content_visibility_and_cleanup() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let core = AppCoreService::open_web(dir.path().into(), [3; 32]).unwrap();
    let rpc = |cmd: &str, args| dispatch(&core, cmd, args).unwrap();
    let init = rpc("init_pin_security", json!({"input":{"pin":"682951"}}));
    let ws = init["default_workspace_id"].as_str().unwrap();
    let page = rpc(
        "create_page",
        json!({"input":{"workspace_id":ws,"title":"Offline","node_type":"document"}}),
    );
    let (db, _, root) = core.get_or_open_db(ws).unwrap();
    let bytes = vec![91u8; 1024 * 1024 + 13];
    let digest = hex::encode(Sha256::digest(&bytes));
    let id = &digest[..32];
    let upload = |blob_id: &str, remaining| {
        upload_offline_blob(
            &core,
            json!({"input":{"workspace_id":ws,"blob_id":blob_id,"bytes_base64":BASE64.encode(&bytes)}}),
            remaining,
        )
    };
    let request = |offset: usize| json!({"input":{"workspace_id":ws,"blob_id":id,"offset":offset}});
    let mut payload = json!({"blob_id":id,"sha256_plain":digest,"size_bytes":bytes.len(),
                              "mime_type":"audio/mpeg","original_name":"note.mp3"});
    assert!(upload("../unsafe", u64::MAX).is_err());
    assert!(upload("abcd", u64::MAX).is_err());
    assert!(upload(id, bytes.len() as u64).is_err());
    assert!(files::validate_attachment(&core, ws, &payload).is_err());
    upload(id, u64::MAX).unwrap();
    let path = cn_storage::blob_file_path(&root, id).unwrap();
    let ciphertext = std::fs::read(&path).unwrap();
    assert!(!ciphertext.windows(64).any(|window| window == &bytes[..64]));
    upload(id, 0).unwrap();
    assert_eq!(ciphertext, std::fs::read(&path).unwrap());
    files::validate_attachment(&core, ws, &payload).unwrap();
    payload["size_bytes"] = json!(17);
    assert!(files::validate_attachment(&core, ws, &payload).is_err());
    assert!(rpc("offline_blob_read", request(0)).is_null());
    let expire = || {
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE workspace_kv SET updated_at=0 WHERE key GLOB 'local.upload.*'",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        files::expire_uploads(&db, &root).unwrap();
    };
    expire();
    assert!(!path.exists());
    upload(id, u64::MAX).unwrap();
    rpc(
        "ingest_attachment_bytes",
        json!({"input":{"workspace_id":ws,"page_id":page["id"],"original_name":"note.mp3",
                        "mime_type":"audio/mpeg","bytes_base64":BASE64.encode(&bytes)}}),
    );
    expire();
    assert!(path.exists());
    payload["size_bytes"] = json!(bytes.len());
    files::validate_attachment(&core, ws, &payload).unwrap();
    for start in [0, 1024 * 1024] {
        let value = rpc("offline_blob_read", request(start));
        assert_eq!(value["size"], json!(bytes.len()));
        let chunk = BASE64
            .decode(value["bytes_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(chunk, &bytes[start..(start + 1024 * 1024).min(bytes.len())]);
    }
    assert!(dispatch(&core, "offline_blob_read", request(bytes.len() + 1)).is_err());
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE pages SET is_node_locked=1 WHERE id=?1",
            [page["id"].as_str().unwrap()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(rpc("offline_blob_read", request(0)).is_null());
    assert!(blob(&core, ws, id).is_err());
}
