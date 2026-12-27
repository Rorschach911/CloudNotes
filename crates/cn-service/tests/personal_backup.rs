use std::{fs, path::Path, sync::Arc};

use cn_core::{new_id, BlockMutation, ExportVaultBackupInput, InitMasterSecurityInput};
use cn_crypto::KdfParams;
use cn_security::{ManualClock, MemoryKeyringStore, MockBiometricVerifier};
use cn_service::AppCoreService;
use cn_storage::{blob_file_path, CnCryptoBlobCipher};

const PASSWORD: &str = "Test-Only-Notebook1";
const NEW_PASSWORD: &str = "New-Local-Password1";

#[test]
fn cross_workspace_transfer_copies_tables_and_attachments_and_rejects_stale_moves() {
    use cn_core::{
        CreateDatabaseInput, CreatePageInput, CreateWorkspaceInput, MovePageCrossWorkspaceInput,
        NodeType,
    };
    use serde_json::{json, Value};

    let root = tempfile::tempdir().unwrap();
    let (core, ws) = initialize(root.path(), PASSWORD);
    let other = core
        .create_workspace(CreateWorkspaceInput {
            name: "copy destination".into(),
            icon: None,
            accent_color: None,
            custom_path: None,
            independent_password: None,
        })
        .unwrap()
        .id;
    let (src, keys, dir) = core.get_or_open_db(&ws).unwrap();
    let (dst, dest_keys, dest_dir) = core.get_or_open_db(&other).unwrap();
    let clock = core.hlc_clock();
    let doc = src
        .create_page(
            &CreatePageInput {
                workspace_id: ws.clone(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: "source".into(),
                icon: None,
                template_id: None,
                is_template: None,
            },
            clock,
        )
        .unwrap();
    let create = |is_inline| {
        src.create_database(
            &CreateDatabaseInput {
                workspace_id: ws.clone(),
                parent_id: None,
                page_id: None,
                title: "table".into(),
                icon: None,
                description: None,
                is_inline,
                auto_id_prefix: None,
            },
            clock,
        )
        .unwrap()
    };
    let inline = create(true);
    let full = create(false);
    let file = src
        .ingest_attachment(
            &dir,
            &CnCryptoBlobCipher::new(keys.clone()),
            &inline.rows[0].page_id,
            Some("fileABC"),
            "data.bin",
            None,
            b"transfer file",
            clock,
        )
        .unwrap();
    let put = |page: &str, id: &str, kind: &str, props: Value| {
        src.apply_block_mutations(
            page,
            &[BlockMutation::UpsertBlock {
                id: id.into(),
                parent_id: None,
                order_key: id.into(),
                block_type: kind.into(),
                props_json: props.to_string(),
                content_json: "[]".into(),
                plain_text: "transfer body".into(),
            }],
            clock,
        )
        .unwrap()
    };
    put(
        &inline.rows[0].page_id,
        "fileABC",
        "file",
        json!({"src":file.blob_uri,"attachmentId":file.id}),
    );
    put(
        &doc.id,
        "dbABC",
        "database_ref",
        json!({"databaseId":inline.database.id,"viewId":inline.views[0].id}),
    );
    let tag = src.upsert_tag(None, "project", "blue", clock).unwrap();
    src.set_page_tags(&doc.id, &[tag.id], clock).unwrap();
    let mut request = MovePageCrossWorkspaceInput {
        source_workspace_id: ws.clone(),
        target_workspace_id: other.clone(),
        page_id: doc.id.clone(),
        target_parent_id: None,
        copy_only: false,
    };
    let before = dst.get_page_tree().unwrap().len();
    let ops = dst.count_unpushed_ops().unwrap();
    let assert_unchanged = || {
        assert_eq!(dst.get_page_tree().unwrap().len(), before);
        assert_eq!(dst.count_unpushed_ops().unwrap(), ops);
        assert!(!src.get_page_meta(&doc.id).unwrap().is_deleted);
    };
    let peer = cn_storage::VaultDb::open(dir.join("vault.db"), &ws, &keys.db_key).unwrap();
    let stale = src.transfer_page_to(
        &dst,
        &request,
        clock,
        |_| {
            peer.apply_block_mutations(
                &doc.id,
                &[BlockMutation::UpsertBlock {
                    id: "peer".into(),
                    parent_id: None,
                    order_key: "peer".into(),
                    block_type: "paragraph".into(),
                    props_json: "{}".into(),
                    content_json: "[]".into(),
                    plain_text: "concurrent paragraph".into(),
                }],
                clock,
            )?;
            Ok(())
        },
        || panic!("stale source must never publish"),
    );
    assert!(stale.is_err());
    assert_unchanged();
    assert!(src
        .get_page_blocks(&doc.id)
        .unwrap()
        .blocks
        .iter()
        .any(|b| b.plain_text == "concurrent paragraph"));
    assert!(src
        .transfer_page_to(
            &dst,
            &request,
            clock,
            |_| Ok(()),
            || Err(cn_core::AppError::IoError(
                "simulated destination failure".into()
            ))
        )
        .is_err());
    assert_unchanged();
    let path = blob_file_path(&dir, &file.blob_id).unwrap();
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(core.move_page_cross_workspace(request.clone()).is_err());
    assert_unchanged();
    fs::write(&path, &bytes).unwrap();

    put(
        &doc.id,
        "reference",
        "database_ref",
        json!({"databaseId":"missing"}),
    );
    assert!(core.move_page_cross_workspace(request.clone()).is_err());
    assert_unchanged();
    let external = src
        .ingest_attachment(
            &dir,
            &CnCryptoBlobCipher::new(keys.clone()),
            &full.rows[0].page_id,
            None,
            "pasted.bin",
            None,
            b"other file",
            clock,
        )
        .unwrap();
    put(
        &doc.id,
        "reference",
        "file",
        json!({
            "attachmentId": external.id,
            "src": external.blob_uri.replace("cn-blob://localhost/","http://cn-blob.localhost/"),
        }),
    );
    request.copy_only = true;
    let copied = core.move_page_cross_workspace(request.clone()).unwrap();
    assert!(!src.get_page_meta(&doc.id).unwrap().is_deleted);
    assert_eq!(dst.get_page_tags(&copied.id).unwrap()[0].name, "project");
    let blocks = dst.get_page_blocks(&copied.id).unwrap().blocks;
    let copied_external = dst.list_page_attachments(&copied.id).unwrap().remove(0);
    let linked = blocks.iter().find(|b| b.block_type == "file").unwrap();
    let file_props: Value = serde_json::from_str(&linked.props_json).unwrap();
    assert_ne!(copied_external.id, external.id);
    assert_eq!(file_props["attachmentId"], copied_external.id);
    assert_eq!(file_props["src"], copied_external.blob_uri);
    let props: Value = serde_json::from_str(&blocks[0].props_json).unwrap();
    let table = dst
        .get_database(props["databaseId"].as_str().unwrap())
        .unwrap();
    assert_ne!(table.database.id, inline.database.id);
    assert_eq!(props["viewId"], table.views[0].id);
    assert_eq!(
        (table.fields.len(), table.views.len(), table.rows.len()),
        (7, 4, 2)
    );
    for (old, new) in inline.fields.iter().zip(&table.fields) {
        assert_ne!(old.id, new.id);
        assert_eq!(old.name, new.name);
        for (old_row, row) in inline.rows.iter().zip(&table.rows) {
            let prev: Value = serde_json::from_str(&old_row.values_json).unwrap();
            let next: Value = serde_json::from_str(&row.values_json).unwrap();
            assert_eq!(prev[&old.id], next[&new.id]);
        }
    }
    let row = &table.rows[0].page_id;
    let copied_file = dst.list_page_attachments(row).unwrap().remove(0);
    let block = dst.get_page_blocks(row).unwrap().blocks.remove(0);
    assert_eq!(copied_file.block_id, Some(block.id));
    let props: Value = serde_json::from_str(&block.props_json).unwrap();
    assert_eq!(props["src"], copied_file.blob_uri);
    assert_eq!(props["attachmentId"], copied_file.id);
    assert_ne!(
        fs::read(blob_file_path(&dest_dir, &file.blob_id).unwrap()).unwrap(),
        bytes
    );
    assert_eq!(
        dst.read_blob(
            &dest_dir,
            &CnCryptoBlobCipher::new(dest_keys),
            &file.blob_id
        )
        .unwrap(),
        b"transfer file"
    );
    let changes = dst.get_unpushed_ops(None).unwrap();
    for kind in [
        "page",
        "block",
        "attachment",
        "tag",
        "database",
        "database_field",
        "database_view",
        "database_row",
    ] {
        assert!(
            changes.iter().any(|op| op.entity_type == kind),
            "missing {kind}"
        );
    }
    request.page_id = full.database.page_id.unwrap();
    request.copy_only = false;
    let moved = core.move_page_cross_workspace(request.clone()).unwrap();
    assert!(src.get_page_meta(&request.page_id).unwrap().is_deleted);
    assert!(src.get_page_meta(&full.rows[0].page_id).unwrap().is_deleted);
    assert_eq!(
        dst.get_database_by_page_id(&moved.id)
            .unwrap()
            .unwrap()
            .rows
            .len(),
        2
    );
}

#[test]
fn v1_encrypted_archive_restores_database_and_blob_after_relock() {
    use std::io::Write;
    use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

    let root = tempfile::tempdir().unwrap();
    let (source, id) = initialize(&root.path().join("legacy"), PASSWORD);
    let (db, keys, dir) = source.get_or_open_db(&id).unwrap();
    let page = db.get_page_tree().unwrap()[0].id.clone();
    let body = "legacy encrypted notebook paragraph";
    let bytes = b"legacy attachment bytes";
    db.apply_block_mutations(
        &page,
        &[BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: "z".into(),
            block_type: "paragraph".into(),
            props_json: "{}".into(),
            content_json: "[]".into(),
            plain_text: body.into(),
        }],
        source.hlc_clock(),
    )
    .unwrap();
    let attachment = db
        .ingest_attachment(
            &dir,
            &CnCryptoBlobCipher::new(keys.clone()),
            &page,
            None,
            "legacy.bin",
            None,
            bytes,
            source.hlc_clock(),
        )
        .unwrap();

    // Recreate the pre-v2 SQLCipher schema, then package the original v1
    // archive layout directly. The current exporter would migrate this copy.
    let db_path = root.path().canonicalize().unwrap().join("v1.db");
    db.online_backup_to(&db_path).unwrap();
    let old = cn_storage::VaultDb::open_existing(db_path.clone(), &id, &keys.db_key, true).unwrap();
    old.with_conn(|conn| {
        conn.execute_batch(
            "DROP INDEX idx_blocks_revision;
             DROP TABLE page_drafts;
             DROP TABLE search_history;
             ALTER TABLE database_fields DROP COLUMN hlc;
             ALTER TABLE database_views DROP COLUMN hlc;
             ALTER TABLE database_rows DROP COLUMN cell_hlcs;
             PRAGMA user_version = 1;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    drop(old);
    let manifest = serde_json::json!({
        "format_version": 1, "workspace_id": id, "created_at": cn_core::now_ms(),
        "db_size_bytes": fs::metadata(&db_path).unwrap().len(), "blob_count": 1
    });
    let archive = root.path().join("v1.cnote-vault");
    let mut zip = ZipWriter::new(fs::File::create(&archive).unwrap());
    let compressed = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let stored = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .large_file(true);
    zip.start_file("manifest.json", compressed).unwrap();
    zip.write_all(&serde_json::to_vec_pretty(&manifest).unwrap())
        .unwrap();
    zip.start_file("vault.meta", compressed).unwrap();
    zip.write_all(&fs::read(dir.join("vault.meta")).unwrap())
        .unwrap();
    zip.start_file("vault.db", stored).unwrap();
    zip.write_all(&fs::read(db_path).unwrap()).unwrap();
    let path = blob_file_path(&dir, &attachment.blob_id).unwrap();
    let name = path
        .strip_prefix(&dir)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    zip.start_file(name, stored).unwrap();
    zip.write_all(&fs::read(path).unwrap()).unwrap();
    zip.finish().unwrap().sync_all().unwrap();
    let archive_bytes = fs::read(&archive).unwrap();
    for secret in [body.as_bytes(), bytes.as_slice()] {
        assert!(!archive_bytes.windows(secret.len()).any(|w| w == secret));
    }

    let (dest, _) = initialize(&root.path().join("new"), NEW_PASSWORD);
    for join in [false, true] {
        let (added, count) = dest.restore_vault_backup(&archive, PASSWORD, join).unwrap();
        assert_eq!(added == id, join);
        assert_eq!(count, 1);
        dest.lock_client(true, "test");
        dest.unlock_with_password(NEW_PASSWORD).unwrap();
        let (restored, restored_keys, vault) = dest.get_or_open_db(&added).unwrap();
        assert_eq!(restored_keys.dek == keys.dek, join);
        restored.verify_backup_db().unwrap();
        assert!(restored
            .get_page_blocks(&page)
            .unwrap()
            .blocks
            .iter()
            .any(|b| b.plain_text == body));
        assert_eq!(
            restored
                .read_blob(
                    &vault,
                    &CnCryptoBlobCipher::new(restored_keys),
                    &attachment.blob_id
                )
                .unwrap(),
            bytes
        );
    }
}

#[cfg(unix)]
#[test]
fn backup_and_restore_through_a_symlinked_temp_root() {
    use std::os::unix::fs::symlink;

    // Reproduce macOS /var -> /private/var even on Linux.
    let root = tempfile::tempdir().unwrap();
    let real = root.path().canonicalize().unwrap().join("private");
    fs::create_dir(&real).unwrap();
    let alias = root.path().join("var");
    symlink(&real, &alias).unwrap();
    let (core, id) = initialize(&alias.join("data"), PASSWORD);
    let archive = alias.join("backup.cnote-vault");
    core.export_verified_backup(&id, &archive, u64::MAX)
        .unwrap();
    let (copy, _) = core
        .restore_vault_backup(&archive, PASSWORD, false)
        .unwrap();
    assert_ne!(copy, id);
    let (restored, _, _) = core.get_or_open_db(&copy).unwrap();
    restored.verify_backup_db().unwrap();

    // Resolving a trusted directory must not permit links to database files.
    let (db, keys, _) = core.get_or_open_db(&id).unwrap();
    let link = real.join("linked.db");
    symlink(db.db_path(), &link).unwrap();
    assert!(cn_storage::VaultDb::open_existing(link, &id, &keys.db_key, true).is_err());
}

#[test]
fn transfer_only_adds_an_isolated_account_copy_with_fresh_keys() {
    let root = tempfile::tempdir().unwrap();
    let (local, id) = initialize(&root.path().join("first"), PASSWORD);
    let (server, server_id) = initialize(&root.path().join("other"), NEW_PASSWORD);
    let original = local.get_or_open_db(&id).unwrap();
    let archive = root.path().join("copy.cnote-transfer");
    let code = local.export_transfer(&id, &archive).unwrap();
    assert!(code.starts_with("CN-MOVE-"));
    assert!(server
        .import_transfer(&archive, PASSWORD, u64::MAX)
        .is_err());
    assert!(server.import_transfer(&archive, &code, 1024).is_err());
    assert_eq!(server.list_workspaces().unwrap().len(), 1);
    let (added, _) = server.import_transfer(&archive, &code, u64::MAX).unwrap();
    assert_ne!(added, id);
    assert_eq!(
        server.get_security_status().active_workspace_id,
        Some(server_id)
    );
    server.lock_client(true, "test");
    server.unlock_with_password(NEW_PASSWORD).unwrap();
    let (db, keys, _) = server.get_or_open_db(&added).unwrap();
    assert!(keys.dek != original.1.dek);
    assert_eq!(
        serde_json::to_value(db.get_page_tree().unwrap()).unwrap(),
        serde_json::to_value(original.0.get_page_tree().unwrap()).unwrap()
    );
    assert_eq!(local.list_workspaces().unwrap().len(), 1);
}

#[test]
fn schedule_only_rotates_verified_automatic_archives() {
    let root = tempfile::tempdir().unwrap();
    let (core, id) = initialize(root.path(), PASSWORD);
    let (db, keys, dir) = core.get_or_open_db(&id).unwrap();
    assert!(core.set_local_backup_schedule(&id, 1, 0).is_err());
    core.set_local_backup_schedule(&id, 24, 1).unwrap();
    let automatic = dir.join("backups/automatic");
    let unrelated = automatic.join("other.cnote-vault");
    fs::write(&unrelated, b"manual").unwrap();
    core.run_due_backups();
    let status = core.local_backup_status(&id).unwrap();
    let first = Path::new(&status.files[0].path);
    assert!(first.is_file());
    core.run_due_backups();
    assert_eq!(status, core.local_backup_status(&id).unwrap());
    let next = core.run_local_backup(&id, true).unwrap();
    assert!(!first.exists());
    let good = Path::new(&next.files[0].path);
    let page = &db.get_page_tree().unwrap()[0].id;
    let blob = db
        .ingest_attachment(
            &dir,
            &CnCryptoBlobCipher::new(keys),
            page,
            None,
            "x.bin",
            None,
            &[1, 2, 3],
            core.hlc_clock(),
        )
        .unwrap();
    let path = blob_file_path(&dir, &blob.blob_id).unwrap();
    let manual = root.path().join("manual.cnote-vault");
    core.export_verified_backup(&id, &manual, u64::MAX).unwrap();
    let previous = fs::read(&manual).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, bytes).unwrap();
    assert!(core.run_local_backup(&id, true).is_err());
    assert!(core.export_verified_backup(&id, &manual, u64::MAX).is_err());
    assert_eq!(fs::read(&manual).unwrap(), previous);
    // A retained historical blob with no active attachment row must not
    // escape validation or displace the last restorable automatic backup.
    db.with_conn(|conn| {
        conn.execute("UPDATE attachments SET is_deleted=1", [])
            .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(db.referenced_blob_ids().unwrap().is_empty());
    assert!(core.run_local_backup(&id, true).is_err());
    assert!(core
        .local_backup_status(&id)
        .unwrap()
        .last_failure
        .is_some());
    assert!(good.is_file());
    assert_eq!(fs::read(unrelated).unwrap(), b"manual");
}

fn initialize(root: &Path, password: &str) -> (AppCoreService, String) {
    let core = AppCoreService::open_with_dependencies(
        root.into(),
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

#[test]
fn private_space_protects_pages_files_and_history_after_leaving_and_locking() {
    use cn_core::{
        AppError, CreatePageInput, CreateWorkspaceInput, NodeType, SearchQuery, SearchScope,
    };
    let root = tempfile::tempdir().unwrap();
    let (core, shared) = initialize(root.path(), PASSWORD);
    let vault = core
        .create_workspace(CreateWorkspaceInput {
            name: "SensitiveVaultName".into(),
            icon: None,
            accent_color: None,
            custom_path: None,
            independent_password: Some(NEW_PASSWORD.into()),
        })
        .unwrap();
    let id = &vault.id;
    core.switch_workspace(id).unwrap();
    let create = |node_type, parent_id, title: &str| {
        core.create_page(CreatePageInput {
            workspace_id: id.clone(),
            parent_id,
            node_type,
            title: title.to_owned(),
            icon: None,
            template_id: None,
            is_template: None,
            after_page_id: None,
        })
        .unwrap()
    };
    let folder = create(NodeType::Folder, None, "private-folder-title");
    let page = create(
        NodeType::Document,
        Some(folder.id.clone()),
        "sensitive-note",
    );
    let (db, keys, dir) = core.get_or_open_db(id).unwrap();
    let file = db
        .ingest_attachment(
            &dir,
            &CnCryptoBlobCipher::new(keys),
            &page.id,
            None,
            "personal.txt",
            None,
            b"confidential",
            core.hlc_clock(),
        )
        .unwrap();
    let backup = root.path().join("private.cnote-vault");
    core.export_verified_backup(id, &backup, u64::MAX).unwrap();
    let (private_copy, _) = core
        .restore_vault_backup(&backup, NEW_PASSWORD, false)
        .unwrap();
    assert!(core.get_page_blocks(&private_copy, &page.id).is_err());
    core.unlock_independent_workspace(&private_copy, NEW_PASSWORD)
        .unwrap();
    assert!(core.get_page_blocks(&private_copy, &page.id).is_ok());
    core.switch_workspace(id).unwrap();
    let temp = core.prepare_attachment_external(id, &file.id).unwrap();
    let ops = db.count_unpushed_ops().unwrap();
    core.record_page_visit(id, &folder.id).unwrap();
    core.record_page_visit(id, &page.id).unwrap();
    assert_eq!(db.count_unpushed_ops().unwrap(), ops);
    assert_eq!(core.private_access_history(id, false).unwrap().len(), 2);
    assert!(
        !cn_sync::engine::collect_full_workspace_snapshot(&db, core.hlc_clock().device_id())
            .unwrap()
            .0
            .iter()
            .any(|op| op.entity_id.starts_with("local."))
    );
    drop(db);
    core.switch_workspace(&shared).unwrap();
    assert!(!temp.exists());
    assert!(matches!(
        core.get_page_blocks(id, &page.id),
        Err(AppError::WorkspaceLocked { .. })
    ));
    assert!(core.get_folder_items(id, &folder.id).is_err());
    assert!(core.prepare_attachment_external(id, &file.id).is_err());
    assert!(core.private_access_history(id, false).is_err());
    assert!(core.workspace_summary(id).unwrap().is_locked);
    assert!(!core
        .workspace_summary(id)
        .unwrap()
        .name
        .contains("SensitiveVaultName"));
    assert!(core
        .search_workspace(SearchQuery {
            query: "sensitive".into(),
            workspace_ids: Some(vec![id.clone()]),
            scope: SearchScope::TitleOnly,
            tag_ids: None,
            limit: None,
            updated_since: None,
        })
        .unwrap()
        .is_empty());
    assert!(core.unlock_independent_workspace(id, PASSWORD).is_err());
    core.unlock_independent_workspace(id, NEW_PASSWORD).unwrap();
    let history = core.private_access_history(id, false).unwrap();
    assert_eq!(history[0].1, None);
    assert_eq!(history[1].1.as_deref(), Some(page.id.as_str()));
    assert!(core.private_access_history(id, true).unwrap().is_empty());
    assert!(core.private_access_history(id, false).unwrap().is_empty());
    core.on_lock_state_changed(cn_core::LockState::QuickLocked);
    assert!(core.get_page_blocks(id, &page.id).is_err());
    core.lock_client(true, "test");
    core.unlock_with_password(PASSWORD).unwrap();
    assert!(core.get_page_blocks(id, &page.id).is_err());
    assert!(core.get_page_tree(&shared).is_ok());
}

#[test]
fn recover_fork_and_join_with_original_and_new_credentials() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("my.cnote-vault");
    let (original, id) = initialize(&root.path().join("device-1"), PASSWORD);
    let (db, keys, dir) = original.get_or_open_db(&id).unwrap();
    let page = &db.get_page_tree().unwrap()[0].id;
    let bytes = vec![42u8; 131_073];
    let blob = db
        .ingest_attachment(
            &dir,
            &CnCryptoBlobCipher::new(keys.clone()),
            page,
            None,
            "scan.bin",
            None,
            &bytes,
            original.hlc_clock(),
        )
        .unwrap();
    let block_id = new_id();
    db.apply_block_mutations(
        page,
        &[BlockMutation::UpsertBlock {
            id: block_id.clone(),
            parent_id: None,
            order_key: "z".into(),
            block_type: "file".into(),
            props_json: serde_json::json!({
                "src":blob.blob_uri.replace("cn-blob://localhost/","https://cn-blob.localhost/")
            })
            .to_string(),
            content_json: "[]".into(),
            plain_text: String::new(),
        }],
        original.hlc_clock(),
    )
    .unwrap();
    let history = db.create_page_snapshot(page, "manual").unwrap();
    cn_sync::save_local_sync_state(
        &db,
        &cn_sync::LocalSyncState {
            last_pushed_seq: 12,
            ..Default::default()
        },
    )
    .unwrap();
    let export = || {
        cn_port::backup::export_vault_backup_for_device(
            &db,
            &dir,
            &ExportVaultBackupInput {
                workspace_id: id.clone(),
                output_file_path: archive.to_string_lossy().into_owned(),
            },
            Some(original.hlc_clock().device_id()),
        )
    };
    export().unwrap();
    let contents = fs::read(&archive).unwrap();
    assert!(cn_port::restore_vault_backup(&archive, &dir).is_err());
    assert!(original
        .restore_vault_backup(&archive, "wrong-password", false)
        .is_err());
    assert!(original
        .restore_vault_backup(&archive, PASSWORD, true)
        .is_err());
    assert_eq!(original.list_workspaces().unwrap().len(), 1);
    assert_eq!(
        fs::read_dir(root.path().join("device-1/workspaces"))
            .unwrap()
            .count(),
        1
    );

    let (fork, count) = original
        .restore_vault_backup(&archive, PASSWORD, false)
        .unwrap();
    assert_eq!(count, 1);
    assert_ne!(fork, id);
    assert_eq!(
        original.get_security_status().active_workspace_id,
        Some(id.clone())
    );
    let (fork_db, fork_keys, fork_dir) = original.get_or_open_db(&fork).unwrap();
    assert!(fork_keys.dek != keys.dek);
    assert_eq!(
        fork_db.get_workspace_profile().unwrap().name,
        "个人空间（恢复副本）"
    );
    assert!(fork_db.list_sync_cursors().unwrap().is_empty());
    assert!(fork_db.count_unpushed_ops().unwrap() > 0);
    let fork_cipher = CnCryptoBlobCipher::new(fork_keys);
    assert_eq!(
        fork_db
            .read_blob(&fork_dir, &fork_cipher, &blob.blob_id)
            .unwrap(),
        bytes
    );
    let restored = fork_db
        .restore_page_snapshot(&history.id, original.hlc_clock())
        .unwrap();
    assert!(restored
        .blocks
        .iter()
        .any(|b| b.id == block_id && b.props_json.contains(&fork)));
    assert!(db
        .get_page_blocks(page)
        .unwrap()
        .blocks
        .iter()
        .any(|b| b.id == block_id && b.props_json.contains(&id)));

    let (second, _) = initialize(&root.path().join("device-2"), NEW_PASSWORD);
    assert_ne!(
        second.hlc_clock().device_id(),
        original.hlc_clock().device_id()
    );
    let (joined, _) = second
        .restore_vault_backup(&archive, PASSWORD, true)
        .unwrap();
    assert_eq!(joined, id);
    second.lock_client(true, "test");
    second.unlock_with_password(NEW_PASSWORD).unwrap();
    let (new_db, new_keys, new_dir) = second.get_or_open_db(&joined).unwrap();
    assert!(new_keys.sync_key == keys.sync_key);
    assert_eq!(
        new_db
            .get_sync_cursor(original.hlc_clock().device_id())
            .unwrap()
            .unwrap()
            .last_pack_seq,
        12
    );
    assert_eq!(
        cn_sync::load_local_sync_state(&new_db)
            .unwrap()
            .last_pushed_seq,
        0
    );
    assert_eq!(
        new_db
            .read_blob(&new_dir, &CnCryptoBlobCipher::new(new_keys), &blob.blob_id)
            .unwrap(),
        bytes
    );

    fs::remove_file(blob_file_path(&dir, &blob.blob_id).unwrap()).unwrap();
    assert!(export().is_err());
    assert_eq!(fs::read(&archive).unwrap(), contents);
    original.lock_client(true, "test");
    assert!(original
        .restore_vault_backup(&archive, PASSWORD, false)
        .is_err());
}
