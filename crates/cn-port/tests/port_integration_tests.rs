use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use cn_core::{
    new_id, BlockMutation, CreatePageInput, ExportMarkdownInput, ExportVaultBackupInput, HlcClock,
    ImportInput, KeyMode, NodeType, SearchQuery, SearchScope,
};
use cn_crypto::{generate_recovery_words, KdfParams, VaultMeta};
use cn_port::{
    export_markdown, export_vault_backup, import_markdown_folder, import_notion_zip,
    restore_vault_backup,
};
use cn_storage::{
    blob_file_path, ensure_workspace_layout, key_between, CnCryptoBlobCipher, VaultDb,
};
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

struct TestVault {
    _tmp: TempDir,
    ws_id: String,
    ws_dir: PathBuf,
    db: VaultDb,
    cipher: CnCryptoBlobCipher,
    clock: HlcClock,
}

impl TestVault {
    fn new(ws_id: &str, password: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let ws_dir = tmp.path().join(ws_id);
        ensure_workspace_layout(&ws_dir).unwrap();
        let words = generate_recovery_words().unwrap();
        let (meta, keys) = VaultMeta::create_new(
            ws_id,
            KeyMode::SharedMaster,
            password,
            &words,
            Some(KdfParams::fast_for_tests()),
        )
        .unwrap();
        meta.save_atomic(ws_dir.join("vault.meta")).unwrap();
        let keys = Arc::new(keys);
        let db = VaultDb::open(ws_dir.join("vault.db"), ws_id, &keys.db_key).unwrap();
        let cipher = CnCryptoBlobCipher::new(Arc::clone(&keys));
        let clock = HlcClock::new("portdev1");
        Self {
            _tmp: tmp,
            ws_id: ws_id.to_string(),
            ws_dir,
            db,
            cipher,
            clock,
        }
    }
}

fn make_sample_png() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(24, 24, |x, y| {
        image::Rgba([(x * 10) as u8, (y * 10) as u8, 220, 255])
    });
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .unwrap();
    buf
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn obsidian_import_resolves_aliases_embeds_and_reports_missing_targets() {
    let vault = TestVault::new("ws_obsidian", "PortPass#2026");
    let source = TempDir::new().unwrap();
    fs::create_dir(source.path().join("notes")).unwrap();
    fs::create_dir(source.path().join("attachments")).unwrap();
    fs::write(source.path().join("notes/Plan.md"), "# 计划\n\n正文").unwrap();
    fs::write(source.path().join("Home.md"),
        "参见 [[notes/Plan#详情|项目计划]] 与 [[Plan]]\n\n![[photo.png]]\n\n[[missing]]\n\n![[absent.png]]\n\n`![[photo.png]]`").unwrap();
    fs::write(source.path().join("attachments/photo.png"), make_sample_png()).unwrap();
    let result = import_markdown_folder(
        &vault.db, &vault.ws_dir, &vault.cipher,
        &ImportInput { workspace_id: vault.ws_id.clone(), target_parent_id: None,
            source_path: source.path().to_string_lossy().into_owned() }, &vault.clock,
    ).unwrap();
    assert_eq!(result.attachments_imported, 1);
    let pages = vault.db.get_page_tree().unwrap();
    let target = pages.iter().find(|p| p.title == "计划").unwrap();
    let backlinks = vault.db.get_backlinks(&target.id, None).unwrap();
    assert_eq!(backlinks.len(), 1);
    assert!(backlinks[0].snippet.contains("项目计划"));
    assert!(result.warnings.iter().any(|w| w.contains("missing")));
    assert!(result.warnings.iter().any(|w| w.contains("absent.png")));
    let index = vault.db.library_index().unwrap();
    assert_eq!(index.attachments.len(), 1);
    assert_eq!(index.links.len(), 1);
}

#[test]
fn test_markdown_export_all_blocks_gfm_tables_links_and_roundtrip_import() {
    let vault = TestVault::new("ws_md_port", "PortPass#2026");

    let parent = vault
        .db
        .create_page(
            &CreatePageInput {
                workspace_id: vault.ws_id.clone(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: "Knowledge Base".into(),
                icon: Some("📚".into()),
                template_id: None,
                is_template: None,
            },
            &vault.clock,
        )
        .unwrap();

    let child = vault
        .db
        .create_page(
            &CreatePageInput {
                workspace_id: vault.ws_id.clone(),
                parent_id: Some(parent.id.clone()),
                after_page_id: None,
                node_type: NodeType::Document,
                title: "Crypto Notes".into(),
                icon: Some("🔐".into()),
                template_id: None,
                is_template: None,
            },
            &vault.clock,
        )
        .unwrap();

    let png_bytes = make_sample_png();
    let pdf_bytes = b"%PDF-1.4\n%Encrypted attachment test payload\n".to_vec();

    let img_block_id = new_id();
    let img_att = vault
        .db
        .ingest_attachment(
            &vault.ws_dir,
            &vault.cipher,
            &parent.id,
            Some(&img_block_id),
            "arch_diagram.png",
            Some("image/png"),
            &png_bytes,
            &vault.clock,
        )
        .unwrap();

    let pdf_block_id = new_id();
    let pdf_att = vault
        .db
        .ingest_attachment(
            &vault.ws_dir,
            &vault.cipher,
            &parent.id,
            Some(&pdf_block_id),
            "whitepaper.pdf",
            Some("application/pdf"),
            &pdf_bytes,
            &vault.clock,
        )
        .unwrap();

    let mut last_k: Option<String> = None;
    let mut next_k = || {
        let k = key_between(last_k.as_deref(), None, vault.clock.device_id());
        last_k = Some(k.clone());
        k
    };

    let mutations = vec![
        BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: next_k(),
            block_type: "heading".into(),
            props_json: r#"{"level":2}"#.into(),
            content_json: r#"[{"type":"text","text":"Overview"}]"#.into(),
            plain_text: "Overview".into(),
        },
        BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: next_k(),
            block_type: "paragraph".into(),
            props_json: "{}".into(),
            content_json: serde_json::json!([
                {"type":"text","text":"See details in "},
                {"type":"pageLink","attrs":{"pageId": child.id, "title": "Crypto Notes"}},
                {"type":"text","text":" for "},
                {"type":"text","text":"AES-GCM","marks":[{"type":"bold"}]}
            ])
            .to_string(),
            plain_text: "See details in Crypto Notes for AES-GCM".into(),
        },
        BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: next_k(),
            block_type: "todo_item".into(),
            props_json: r#"{"checked":true}"#.into(),
            content_json: r#"[{"type":"text","text":"Verify zero plaintext"}]"#.into(),
            plain_text: "Verify zero plaintext".into(),
        },
        BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: next_k(),
            block_type: "callout".into(),
            props_json: r#"{"variant":"warning","icon":"⚠️"}"#.into(),
            content_json: r#"[{"type":"text","text":"Backup your 24-word recovery kit"}]"#.into(),
            plain_text: "Backup your 24-word recovery kit".into(),
        },
        BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: next_k(),
            block_type: "code_block".into(),
            props_json: r#"{"language":"rust"}"#.into(),
            content_json: r#"[{"type":"text","text":"fn main() { println!(\"ok\"); }"}]"#.into(),
            plain_text: "fn main() { println!(\"ok\"); }".into(),
        },
        BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: next_k(),
            block_type: "math_block".into(),
            props_json: r#"{"latex":"E = mc^2"}"#.into(),
            content_json: r#"[{"type":"text","text":"E = mc^2"}]"#.into(),
            plain_text: "E = mc^2".into(),
        },
        BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: next_k(),
            block_type: "mermaid_block".into(),
            props_json: r#"{"code":"graph TD;\n  A-->B;"}"#.into(),
            content_json: r#"[{"type":"text","text":"graph TD;\n  A-->B;"}]"#.into(),
            plain_text: "graph TD;\n  A-->B;".into(),
        },
        BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key: next_k(),
            block_type: "table".into(),
            props_json: r#"{"hasHeaderRow":true,"alignments":["left","center","right"]}"#.into(),
            content_json: serde_json::json!({
                "rows": [
                    {"cells": [{"text":"Algorithm"}, {"text":"Key Size"}, {"text":"Status"}]},
                    {"cells": [{"text":"Argon2id"}, {"text":"256-bit"}, {"text":"Active"}]},
                    {"cells": [{"text":"AES-GCM"}, {"text":"256-bit"}, {"text":"Active"}]}
                ]
            })
            .to_string(),
            plain_text: "Algorithm Key Size Status\nArgon2id 256-bit Active\nAES-GCM 256-bit Active"
                .into(),
        },
        BlockMutation::UpsertBlock {
            id: img_block_id,
            parent_id: None,
            order_key: next_k(),
            block_type: "image".into(),
            props_json: serde_json::json!({
                "attachmentId": img_att.id,
                "blobId": img_att.blob_id,
                "caption": "Architecture Diagram"
            })
            .to_string(),
            content_json: "[]".into(),
            plain_text: "Architecture Diagram".into(),
        },
        BlockMutation::UpsertBlock {
            id: pdf_block_id,
            parent_id: None,
            order_key: next_k(),
            block_type: "pdf".into(),
            props_json: serde_json::json!({
                "attachmentId": pdf_att.id,
                "blobId": pdf_att.blob_id,
                "originalName": "whitepaper.pdf"
            })
            .to_string(),
            content_json: "[]".into(),
            plain_text: "whitepaper.pdf".into(),
        },
    ];

    vault
        .db
        .apply_block_mutations(&parent.id, &mutations, &vault.clock)
        .unwrap();

    vault
        .db
        .apply_block_mutations(
            &child.id,
            &[BlockMutation::UpsertBlock {
                id: new_id(),
                parent_id: None,
                order_key: key_between(None, None, vault.clock.device_id()),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: r#"[{"type":"text","text":"Child page body text"}]"#.into(),
                plain_text: "Child page body text".into(),
            }],
            &vault.clock,
        )
        .unwrap();

    // 1. Export Markdown with standard relative links
    let out_rel = TempDir::new().unwrap();
    let res_rel = export_markdown(
        &vault.db,
        &vault.ws_dir,
        &vault.cipher,
        &ExportMarkdownInput {
            workspace_id: vault.ws_id.clone(),
            root_page_id: None,
            output_dir: out_rel.path().to_string_lossy().into_owned(),
            use_wikilinks: false,
        },
    )
    .unwrap();

    assert_eq!(res_rel.pages_exported, 2);
    assert_eq!(res_rel.attachments_exported, 2);

    let root_md = fs::read_to_string(out_rel.path().join("Knowledge Base.md")).unwrap();
    let child_md_path = out_rel
        .path()
        .join("Knowledge Base")
        .join("Crypto Notes.md");
    assert!(child_md_path.exists());

    assert!(root_md.contains("# Knowledge Base"));
    assert!(root_md.contains("## Overview"));
    assert!(root_md.contains("[Crypto Notes](./Knowledge%20Base/Crypto%20Notes.md)"));
    assert!(root_md.contains("**AES-GCM**"));
    assert!(root_md.contains("- [x] Verify zero plaintext"));
    assert!(root_md.contains("> [!WARNING]"));
    assert!(root_md.contains("```rust"));
    assert!(root_md.contains("$$\nE = mc^2\n$$"));
    assert!(root_md.contains("```mermaid\ngraph TD;\n  A-->B;\n```"));
    assert!(root_md.contains("| Algorithm | Key Size | Status |"));
    assert!(root_md.contains("| :--- | :---: | ---: |"));
    assert!(root_md.contains("| Argon2id | 256-bit | Active |"));
    assert!(root_md.contains("![Architecture Diagram](./assets/arch_diagram.png)"));
    assert!(root_md.contains("[whitepaper.pdf](./assets/whitepaper.pdf)"));

    // Verify exported assets match original bytes exactly
    assert_eq!(
        fs::read(out_rel.path().join("assets/arch_diagram.png")).unwrap(),
        png_bytes
    );
    assert_eq!(
        fs::read(out_rel.path().join("assets/whitepaper.pdf")).unwrap(),
        pdf_bytes
    );

    // 2. Export Markdown with wikilinks = true
    let out_wiki = TempDir::new().unwrap();
    export_markdown(
        &vault.db,
        &vault.ws_dir,
        &vault.cipher,
        &ExportMarkdownInput {
            workspace_id: vault.ws_id.clone(),
            root_page_id: None,
            output_dir: out_wiki.path().to_string_lossy().into_owned(),
            use_wikilinks: true,
        },
    )
    .unwrap();
    let wiki_md = fs::read_to_string(out_wiki.path().join("Knowledge Base.md")).unwrap();
    assert!(wiki_md.contains("[[Crypto Notes]]"));

    // 3. Round-trip import exported Markdown folder into a brand-new encrypted workspace!
    let dest_vault = TestVault::new("ws_md_import", "ImportPass#2026");
    let imp_res = import_markdown_folder(
        &dest_vault.db,
        &dest_vault.ws_dir,
        &dest_vault.cipher,
        &ImportInput {
            workspace_id: dest_vault.ws_id.clone(),
            target_parent_id: None,
            source_path: out_rel.path().to_string_lossy().into_owned(),
        },
        &dest_vault.clock,
    )
    .unwrap();

    assert_eq!(imp_res.pages_imported, 2);
    assert_eq!(imp_res.attachments_imported, 2);
    assert!(imp_res.blocks_imported >= 9);

    let imported_tree = dest_vault.db.get_page_tree().unwrap();
    let imp_parent = imported_tree
        .iter()
        .find(|p| p.title == "Knowledge Base")
        .unwrap();
    let imp_child = imported_tree
        .iter()
        .find(|p| p.title == "Crypto Notes")
        .unwrap();
    assert_eq!(imp_child.parent_id.as_deref(), Some(imp_parent.id.as_str()));

    let imp_blocks = dest_vault.db.get_page_blocks(&imp_parent.id).unwrap().blocks;
    assert!(
        imp_blocks
            .iter()
            .any(|b| b.block_type == "table" && b.plain_text.contains("Argon2id")),
        "GFM table must import back as enhanced table block"
    );
    assert!(imp_blocks.iter().any(|b| b.block_type == "math_block"));
    assert!(imp_blocks.iter().any(|b| b.block_type == "mermaid_block"));
    assert!(imp_blocks.iter().any(|b| b.block_type == "callout"));
    assert!(imp_blocks.iter().any(|b| b.block_type == "image"));
    assert!(imp_blocks.iter().any(|b| b.block_type == "pdf"));

    // Verify backlink from Knowledge Base -> Crypto Notes was created
    let backlinks = dest_vault.db.get_backlinks(&imp_child.id, None).unwrap();
    assert_eq!(backlinks.len(), 1);
    assert_eq!(backlinks[0].source_page_id, imp_parent.id);

    // Verify imported assets are encrypted on disk (zero plaintext PNG/PDF bytes)
    let imp_atts = dest_vault.db.list_page_attachments(&imp_parent.id).unwrap();
    assert_eq!(imp_atts.len(), 2);
    for att in &imp_atts {
        let on_disk = fs::read(blob_file_path(&dest_vault.ws_dir, &att.blob_id).unwrap()).unwrap();
        assert!(!contains_bytes(&on_disk, &pdf_bytes));
        let dec = dest_vault
            .db
            .read_blob(&dest_vault.ws_dir, &dest_vault.cipher, &att.blob_id)
            .unwrap();
        if att.original_name.ends_with(".png") {
            assert_eq!(dec, png_bytes);
        } else {
            assert_eq!(dec, pdf_bytes);
        }
    }
}

#[test]
fn test_cold_encrypted_cnote_vault_backup_and_restore_zero_plaintext() {
    let password = "VaultBackupPassword#99";
    let vault = TestVault::new("ws_backup_01", password);

    let title_canary = "BACKUP_SECRET_TITLE_CANARY_4242";
    let body_canary = "BACKUP_SECRET_BODY_CANARY_5353";
    let blob_canary = b"BACKUP_SECRET_ATTACHMENT_BINARY_6464";

    let page = vault
        .db
        .create_page(
            &CreatePageInput {
                workspace_id: vault.ws_id.clone(),
                parent_id: None,
                after_page_id: None,
                node_type: NodeType::Document,
                title: title_canary.into(),
                icon: Some("🛡️".into()),
                template_id: None,
                is_template: None,
            },
            &vault.clock,
        )
        .unwrap();

    vault
        .db
        .apply_block_mutations(
            &page.id,
            &[BlockMutation::UpsertBlock {
                id: new_id(),
                parent_id: None,
                order_key: key_between(None, None, vault.clock.device_id()),
                block_type: "paragraph".into(),
                props_json: "{}".into(),
                content_json: serde_json::json!([{"type":"text","text": body_canary}]).to_string(),
                plain_text: body_canary.into(),
            }],
            &vault.clock,
        )
        .unwrap();

    let att = vault
        .db
        .ingest_attachment(
            &vault.ws_dir,
            &vault.cipher,
            &page.id,
            None,
            "secret_tax_return.bin",
            Some("application/octet-stream"),
            blob_canary,
            &vault.clock,
        )
        .unwrap();

    let backup_dir = TempDir::new().unwrap();
    let backup_file = backup_dir.path().join("snapshot.cnote-vault");

    // Export cold backup — NO BlobCipher / NO decryption!
    let exp = export_vault_backup(
        &vault.db,
        &vault.ws_dir,
        &ExportVaultBackupInput {
            workspace_id: vault.ws_id.clone(),
            output_file_path: backup_file.to_string_lossy().into_owned(),
        },
    )
    .unwrap();
    assert!(backup_file.exists());
    assert_eq!(exp.pages_exported, 1);
    assert_eq!(exp.attachments_exported, 1);
    assert!(exp.bytes_written > 0);

    // Zero-plaintext audit on the raw `.cnote-vault` archive file!
    let raw_zip = fs::read(&backup_file).unwrap();
    assert!(!contains_bytes(&raw_zip, title_canary.as_bytes()));
    assert!(!contains_bytes(&raw_zip, body_canary.as_bytes()));
    assert!(!contains_bytes(&raw_zip, blob_canary));
    assert!(!contains_bytes(&raw_zip, b"secret_tax_return.bin"));

    // Restore into a completely fresh workspace directory
    let restore_root = TempDir::new().unwrap();
    let restored_dir = restore_root.path().join("restored_ws");
    let res = restore_vault_backup(&backup_file, &restored_dir).unwrap();
    assert_eq!(res.workspace_id, vault.ws_id);
    assert_eq!(res.blobs_restored, 1);

    // Unlock restored vault using the original master password and verify 100% intact data
    let restored_meta = VaultMeta::load(restored_dir.join("vault.meta")).unwrap();
    let restored_keys = Arc::new(restored_meta.unlock_with_password(password).unwrap());
    let restored_db =
        VaultDb::open(restored_dir.join("vault.db"), &vault.ws_id, &restored_keys.db_key).unwrap();
    let restored_cipher = CnCryptoBlobCipher::new(Arc::clone(&restored_keys));

    let restored_page = restored_db.get_page_meta(&page.id).unwrap();
    assert_eq!(restored_page.title, title_canary);
    let restored_blocks = restored_db.get_page_blocks(&page.id).unwrap().blocks;
    assert_eq!(restored_blocks.len(), 1);
    assert_eq!(restored_blocks[0].plain_text, body_canary);

    let restored_blob = restored_db
        .read_blob(&restored_dir, &restored_cipher, &att.blob_id)
        .unwrap();
    assert_eq!(restored_blob, blob_canary);
}

#[test]
fn test_import_notion_zip_hierarchy_id_stripping_csv_tables_and_encrypted_blobs() {
    let zip_dir = TempDir::new().unwrap();
    let notion_zip_path = zip_dir.path().join("notion_export.zip");
    let png_bytes = make_sample_png();

    // Create a realistic Notion Export ZIP with 32-char hex suffixes, nested folders, CSVs & PNG
    {
        let f = File::create(&notion_zip_path).unwrap();
        let mut zip = ZipWriter::new(f);
        let opts = SimpleFileOptions::default();

        let root_md = "\
# Engineering Hub

Welcome to the engineering workspace. Check out [Architecture Spec](Engineering%20Hub%200123456789abcdef0123456789abcdef/Architecture%20Spec%20fedcba9876543210fedcba9876543210.md).

![System Diagram](Engineering%20Hub%200123456789abcdef0123456789abcdef/diagram.png)

[Sprint Tasks](Engineering%20Hub%200123456789abcdef0123456789abcdef/Sprint%20Tasks%2011223344556677889900aabbccddeeff_all.csv)
";
        zip.start_file(
            "Engineering Hub 0123456789abcdef0123456789abcdef.md",
            opts,
        )
        .unwrap();
        zip.write_all(root_md.as_bytes()).unwrap();

        let child_md = "\
# Architecture Spec

All local files use streaming AEAD encryption.
";
        zip.start_file(
            "Engineering Hub 0123456789abcdef0123456789abcdef/Architecture Spec fedcba9876543210fedcba9876543210.md",
            opts,
        )
        .unwrap();
        zip.write_all(child_md.as_bytes()).unwrap();

        let linked_csv = "Task,Owner,Priority\nImplement S3 SigV4,Alice,P0\nAudit Zero Plaintext,Bob,P0\n";
        zip.start_file(
            "Engineering Hub 0123456789abcdef0123456789abcdef/Sprint Tasks 11223344556677889900aabbccddeeff_all.csv",
            opts,
        )
        .unwrap();
        zip.write_all(linked_csv.as_bytes()).unwrap();

        zip.start_file(
            "Engineering Hub 0123456789abcdef0123456789abcdef/diagram.png",
            opts,
        )
        .unwrap();
        zip.write_all(&png_bytes).unwrap();

        let standalone_csv = "Quarter,Revenue,Notes\nQ1,120000,Strong launch\nQ2,185000,Mobile release\n";
        zip.start_file(
            "Standalone Budget aabbccddeeff00112233445566778899.csv",
            opts,
        )
        .unwrap();
        zip.write_all(standalone_csv.as_bytes()).unwrap();

        zip.finish().unwrap();
    }

    let vault = TestVault::new("ws_notion_01", "NotionImportPass#2026");
    let res = import_notion_zip(
        &vault.db,
        &vault.ws_dir,
        &vault.cipher,
        &ImportInput {
            workspace_id: vault.ws_id.clone(),
            target_parent_id: None,
            source_path: notion_zip_path.to_string_lossy().into_owned(),
        },
        &vault.clock,
    )
    .unwrap();

    assert_eq!(res.pages_imported, 3, "Engineering Hub, Architecture Spec, Standalone Budget");
    assert_eq!(res.attachments_imported, 1, "diagram.png encrypted as .cnblob");
    assert!(res.blocks_imported >= 4);

    let tree = vault.db.get_page_tree().unwrap();
    let hub = tree.iter().find(|p| p.title == "Engineering Hub").unwrap();
    let spec = tree.iter().find(|p| p.title == "Architecture Spec").unwrap();
    let budget = tree.iter().find(|p| p.title == "Standalone Budget").unwrap();

    // Verify 32-char hex IDs were stripped from all titles
    for node in &tree {
        assert!(!node.title.contains("0123456789abcdef"));
        assert!(!node.title.contains("fedcba9876543210"));
        assert!(!node.title.contains("aabbccddeeff0011"));
    }

    // Verify reconstructed parent-child hierarchy
    assert_eq!(spec.parent_id.as_deref(), Some(hub.id.as_str()));

    // Verify linked CSV became an enhanced `table` block inside Engineering Hub
    let hub_blocks = vault.db.get_page_blocks(&hub.id).unwrap().blocks;
    assert!(
        hub_blocks
            .iter()
            .any(|b| b.block_type == "table" && b.plain_text.contains("Implement S3 SigV4")),
        "linked Notion CSV must become an enhanced table block"
    );

    // Verify standalone CSV became a page containing an enhanced `table` block
    let budget_blocks = vault.db.get_page_blocks(&budget.id).unwrap().blocks;
    assert_eq!(budget_blocks.len(), 1);
    assert_eq!(budget_blocks[0].block_type, "table");
    assert!(budget_blocks[0].plain_text.contains("185000"));

    // Verify cross-page Notion link was rewritten to a live `pageLink` (checked via backlinks)
    let backlinks = vault.db.get_backlinks(&spec.id, None).unwrap();
    assert_eq!(backlinks.len(), 1);
    assert_eq!(backlinks[0].source_page_id, hub.id);

    // Verify diagram.png was encrypted into `.cnblob` and decrypts cleanly
    let atts = vault.db.list_page_attachments(&hub.id).unwrap();
    assert_eq!(atts.len(), 1);
    assert_eq!(atts[0].original_name, "diagram.png");
    let raw_cnblob = fs::read(blob_file_path(&vault.ws_dir, &atts[0].blob_id).unwrap()).unwrap();
    assert!(!contains_bytes(&raw_cnblob, &png_bytes));
    let dec = vault
        .db
        .read_blob(&vault.ws_dir, &vault.cipher, &atts[0].blob_id)
        .unwrap();
    assert_eq!(dec, png_bytes);

    // Verify imported CSV content is immediately searchable via encrypted FTS5!
    let hits = vault
        .db
        .search(
            &SearchQuery {
                query: "SigV4".into(),
                workspace_ids: None,
                scope: SearchScope::All,
                updated_since: None,
                tag_ids: None,
                limit: Some(10),
            },
            &std::collections::HashSet::new(),
        )
        .unwrap();
    assert!(!hits.is_empty());
}
