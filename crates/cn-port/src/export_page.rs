//! Single-page exporter supporting Markdown (`.md`), Word (`.docx`), and PDF (`.pdf`).
//!
//! - **Markdown**: clean `.md` with headings, checklists, callouts, code/math/mermaid blocks,
//!   GFM tables (including embedded/full-page Multi-View Databases), and sibling `assets/` if needed.
//! - **Word (`.docx`)**: native OOXML ZIP archive (`word/document.xml`, `word/styles.xml`,
//!   `[Content_Types].xml`, `_rels/.rels`) with Chinese typography (`Microsoft YaHei`), inline
//!   bold/italic/underline/strike/code runs, lists, shaded callouts/code boxes, and native `<w:tbl>`.
//! - **PDF (`.pdf`)**: renders self-contained print-ready HTML (with decrypted base64 inline images)
//!   via headless Microsoft Edge / Chromium `--print-to-pdf`, then securely shreds the temporary HTML
//!   via `cn_crypto::secure_wipe_dir` inside a `Drop` guard so zero plaintext temp files remain.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use cn_core::{
    new_id, AppError, AppResult, AttachmentMeta, BlockRecord, DatabaseFullData, ExportPageInput,
    ExportResult, NodeType, PageExportFormat, PageMeta,
};
use cn_crypto::secure_wipe_dir;
use cn_storage::{BlobCipher, VaultDb};
use serde_json::Value;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

use crate::util::sanitize_filename;

/// Export a single CloudNotes page (document or full-page database) to Markdown, Word `.docx`, or PDF.
pub fn export_page_document(
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    input: &ExportPageInput,
) -> AppResult<ExportResult> {
    let out_path = PathBuf::from(input.output_file_path.trim());
    if input.output_file_path.trim().is_empty() {
        return Err(AppError::InvalidInput("导出文件路径不能为空".to_string()));
    }
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let page_resp = db.get_page_blocks(&input.page_id)?;
    let page = page_resp.page;
    let blocks = page_resp.blocks;
    let attachments = db.list_page_attachments(&page.id)?;

    let mut att_by_id: HashMap<String, AttachmentMeta> = HashMap::new();
    for att in attachments {
        att_by_id.insert(att.blob_id.clone(), att.clone());
        att_by_id.insert(att.id.clone(), att);
    }

    // If this page is a full-page Multi-View Database, fetch its schema & rows too.
    let full_page_db = if page.node_type == NodeType::Database {
        db.get_database_by_page_id(&page.id)?
    } else {
        None
    };

    // Preload any embedded inline databases referenced by `database_ref` blocks.
    let mut embedded_dbs: HashMap<String, DatabaseFullData> = HashMap::new();
    for b in &blocks {
        if b.block_type == "database_ref" {
            let props: Value = serde_json::from_str(&b.props_json).unwrap_or(Value::Null);
            if let Some(db_id) = props
                .get("databaseId")
                .or_else(|| props.get("database_id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                if !embedded_dbs.contains_key(db_id) {
                    if let Ok(dbf) = db.get_database(db_id) {
                        embedded_dbs.insert(db_id.to_string(), dbf);
                    }
                }
            }
        }
    }

    match input.format {
        PageExportFormat::Markdown => export_single_markdown(
            db,
            workspace_dir,
            cipher,
            &page,
            &blocks,
            &att_by_id,
            full_page_db.as_ref(),
            &embedded_dbs,
            &out_path,
        ),
        PageExportFormat::Docx => export_single_docx(
            &page,
            &blocks,
            full_page_db.as_ref(),
            &embedded_dbs,
            &out_path,
        ),
        PageExportFormat::Pdf => export_single_pdf(
            db,
            workspace_dir,
            cipher,
            &page,
            &blocks,
            &att_by_id,
            full_page_db.as_ref(),
            &embedded_dbs,
            &out_path,
        ),
    }
}

// ============================================================================
// Shared Block / Inline Parsing Helpers
// ============================================================================

#[derive(Debug, Clone, Default)]
struct InlineRun {
    text: String,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    href: Option<String>,
}

fn parse_inline_runs(content_json: &str, plain_text: &str) -> Vec<InlineRun> {
    let val: Value = match serde_json::from_str(content_json) {
        Ok(v) => v,
        Err(_) => {
            return if plain_text.is_empty() {
                Vec::new()
            } else {
                vec![InlineRun {
                    text: plain_text.to_string(),
                    ..Default::default()
                }]
            };
        }
    };

    let arr = match val.as_array() {
        Some(a) => a,
        None => {
            return if plain_text.is_empty() {
                Vec::new()
            } else {
                vec![InlineRun {
                    text: plain_text.to_string(),
                    ..Default::default()
                }]
            };
        }
    };

    let mut runs = Vec::new();
    for node in arr {
        let ntype = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match ntype {
            "text" => {
                let text = node.get("text").and_then(|v| v.as_str()).unwrap_or("");
                if text.is_empty() {
                    continue;
                }
                let mut run = InlineRun {
                    text: text.to_string(),
                    ..Default::default()
                };
                if let Some(marks) = node.get("marks").and_then(|v| v.as_array()) {
                    for m in marks {
                        let mtype = m.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        match mtype {
                            "bold" => run.bold = true,
                            "italic" => run.italic = true,
                            "underline" => run.underline = true,
                            "strike" => run.strike = true,
                            "code" => run.code = true,
                            "link" => {
                                run.href = m
                                    .get("attrs")
                                    .and_then(|a| a.get("href"))
                                    .and_then(|h| h.as_str())
                                    .map(|s| s.to_string());
                            }
                            _ => {}
                        }
                    }
                }
                runs.push(run);
            }
            "hardBreak" => runs.push(InlineRun {
                text: "\n".to_string(),
                ..Default::default()
            }),
            "pageLink" => {
                let label = node
                    .get("attrs")
                    .and_then(|a| a.get("label"))
                    .and_then(|l| l.as_str())
                    .unwrap_or("链接页面");
                runs.push(InlineRun {
                    text: format!("[[{label}]]"),
                    underline: true,
                    ..Default::default()
                });
            }
            "blockRef" => {
                let label = node
                    .get("attrs")
                    .and_then(|a| a.get("label"))
                    .and_then(|l| l.as_str())
                    .unwrap_or("引用块");
                runs.push(InlineRun {
                    text: format!("(({label}))"),
                    italic: true,
                    ..Default::default()
                });
            }
            "inlineMath" => {
                let latex = node
                    .get("attrs")
                    .and_then(|a| a.get("latex"))
                    .and_then(|l| l.as_str())
                    .unwrap_or("");
                runs.push(InlineRun {
                    text: format!("${latex}$"),
                    code: true,
                    ..Default::default()
                });
            }
            _ => {}
        }
    }

    if runs.is_empty() && !plain_text.is_empty() {
        runs.push(InlineRun {
            text: plain_text.to_string(),
            ..Default::default()
        });
    }
    runs
}

fn build_children_map(blocks: &[BlockRecord]) -> HashMap<Option<String>, Vec<&BlockRecord>> {
    let mut map: HashMap<Option<String>, Vec<&BlockRecord>> = HashMap::new();
    for b in blocks {
        map.entry(b.parent_id.clone()).or_default().push(b);
    }
    for kids in map.values_mut() {
        kids.sort_by(|a, b| a.order_key.cmp(&b.order_key).then_with(|| a.id.cmp(&b.id)));
    }
    map
}

fn extract_table_matrix(block: &BlockRecord) -> (bool, Vec<Vec<String>>) {
    let parsed: Value = serde_json::from_str(&block.content_json)
        .or_else(|_| serde_json::from_str(&block.props_json))
        .unwrap_or(Value::Null);
    let has_header = parsed
        .get("hasHeaderRow")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let mut matrix: Vec<Vec<String>> = Vec::new();
    if let Some(rows) = parsed.get("rows").and_then(|v| v.as_array()) {
        for r in rows {
            if let Some(cells) = r.as_array() {
                let mut row_texts = Vec::new();
                for cell in cells {
                    let cell_text = extract_cell_text(cell);
                    row_texts.push(cell_text);
                }
                matrix.push(row_texts);
            }
        }
    }
    (has_header, matrix)
}

fn extract_cell_text(cell: &Value) -> String {
    if let Some(s) = cell.as_str() {
        return s.to_string();
    }
    let mut out = String::new();
    if let Some(content) = cell.get("content").and_then(|v| v.as_array()) {
        for item in content {
            collect_json_text(item, &mut out);
        }
    } else if let Some(text) = cell.get("text").and_then(|v| v.as_str()) {
        out.push_str(text);
    }
    out.trim().to_string()
}

fn collect_json_text(val: &Value, out: &mut String) {
    if let Some(t) = val.get("text").and_then(|v| v.as_str()) {
        out.push_str(t);
    }
    if let Some(arr) = val.get("content").and_then(|v| v.as_array()) {
        for child in arr {
            collect_json_text(child, out);
        }
        if val.get("type").and_then(|v| v.as_str()) == Some("paragraph") && !out.is_empty() {
            out.push(' ');
        }
    }
}

fn database_to_matrix(dbf: &DatabaseFullData) -> Vec<Vec<String>> {
    let mut matrix = Vec::new();
    let header: Vec<String> = dbf.fields.iter().map(|f| f.name.clone()).collect();
    matrix.push(header);

    for row in &dbf.rows {
        let vals: Value = serde_json::from_str(&row.values_json).unwrap_or(Value::Null);
        let mut r = Vec::new();
        for f in &dbf.fields {
            let cell = match f.field_type {
                cn_core::DatabaseFieldType::Title => {
                    if let Some(ic) = &row.icon {
                        format!("{ic} {}", row.title)
                    } else {
                        row.title.clone()
                    }
                }
                cn_core::DatabaseFieldType::AutoId => {
                    let number = format!("{}-{}", dbf.database.auto_id_prefix, row.auto_id);
                    match &row.auto_id_suffix {
                        Some(suffix) => format!("{number}·{suffix}"),
                        None => number,
                    }
                }
                cn_core::DatabaseFieldType::CreatedTime => row.created_at.to_string(),
                cn_core::DatabaseFieldType::UpdatedTime => row.updated_at.to_string(),
                cn_core::DatabaseFieldType::Select => {
                    let raw = vals.get(&f.id).and_then(|v| v.as_str()).unwrap_or("");
                    resolve_choice_label(&f.options_json, raw)
                }
                cn_core::DatabaseFieldType::MultiSelect => {
                    if let Some(arr) = vals.get(&f.id).and_then(|v| v.as_array()) {
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .map(|id| resolve_choice_label(&f.options_json, id))
                            .collect::<Vec<_>>()
                            .join(", ")
                    } else {
                        String::new()
                    }
                }
                cn_core::DatabaseFieldType::Checkbox => {
                    if vals.get(&f.id).and_then(|v| v.as_bool()).unwrap_or(false) {
                        "☑".to_string()
                    } else {
                        "☐".to_string()
                    }
                }
                _ => match vals.get(&f.id) {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::Bool(b)) => b.to_string(),
                    _ => String::new(),
                },
            };
            r.push(cell);
        }
        matrix.push(r);
    }
    matrix
}

fn resolve_choice_label(options_json: &str, id: &str) -> String {
    if id.is_empty() {
        return String::new();
    }
    let val: Value = serde_json::from_str(options_json).unwrap_or(Value::Null);
    let arr = val
        .get("choices")
        .or_else(|| val.get("options"))
        .and_then(|v| v.as_array());
    if let Some(list) = arr {
        for item in list {
            if item.get("id").and_then(|v| v.as_str()) == Some(id) {
                if let Some(label) = item.get("label").and_then(|v| v.as_str()) {
                    return label.to_string();
                }
            }
        }
    }
    id.to_string()
}

fn page_display_title(page: &PageMeta) -> String {
    let base = if page.title.trim().is_empty() {
        "无标题文档"
    } else {
        page.title.trim()
    };
    if let Some(icon) = page.icon.as_deref().filter(|s| !s.trim().is_empty()) {
        if base.starts_with(icon) {
            base.to_string()
        } else {
            format!("{icon} {base}")
        }
    } else {
        base.to_string()
    }
}

// ============================================================================
// 1. Single-Page Markdown Exporter (.md)
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn export_single_markdown(
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    page: &PageMeta,
    blocks: &[BlockRecord],
    att_by_id: &HashMap<String, AttachmentMeta>,
    full_page_db: Option<&DatabaseFullData>,
    embedded_dbs: &HashMap<String, DatabaseFullData>,
    out_path: &Path,
) -> AppResult<ExportResult> {
    let mut md = String::new();
    md.push_str(&format!("# {}\n\n", page_display_title(page)));

    let children_map = build_children_map(blocks);
    let roots = children_map.get(&None).cloned().unwrap_or_default();

    let stem = out_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("page");
    let assets_dir_name = format!("{stem}_assets");
    let assets_dir = out_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(&assets_dir_name);
    let mut attachments_exported = 0u32;
    let mut bytes_written = 0u64;

    if let Some(dbf) = full_page_db {
        if !dbf.database.description.trim().is_empty() {
            md.push_str(&format!("> {}\n\n", dbf.database.description.trim()));
        }
        append_gfm_table(&database_to_matrix(dbf), &mut md);
    } else {
        render_md_blocks(
            &roots,
            &children_map,
            db,
            workspace_dir,
            cipher,
            att_by_id,
            embedded_dbs,
            &assets_dir,
            &assets_dir_name,
            0,
            &mut attachments_exported,
            &mut bytes_written,
            &mut md,
        );
    }

    if !md.ends_with('\n') {
        md.push('\n');
    }
    fs::write(out_path, md.as_bytes())?;
    bytes_written += md.len() as u64;

    Ok(ExportResult {
        output_path: out_path.to_string_lossy().into_owned(),
        pages_exported: 1,
        attachments_exported,
        bytes_written,
    })
}

fn runs_to_markdown(runs: &[InlineRun]) -> String {
    let mut out = String::new();
    for r in runs {
        if r.text == "\n" {
            out.push_str("  \n");
            continue;
        }
        let mut s = r.text.clone();
        if r.code {
            s = format!("`{s}`");
        } else {
            if r.bold {
                s = format!("**{s}**");
            }
            if r.italic {
                s = format!("*{s}*");
            }
            if r.strike {
                s = format!("~~{s}~~");
            }
            if r.underline && r.href.is_none() && !s.starts_with("[[") {
                s = format!("<u>{s}</u>");
            }
        }
        if let Some(href) = &r.href {
            s = format!("[{s}]({href})");
        }
        out.push_str(&s);
    }
    out
}

fn append_gfm_table(matrix: &[Vec<String>], out: &mut String) {
    if matrix.is_empty() {
        return;
    }
    let cols = matrix.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return;
    }
    let esc = |s: &str| s.replace('|', "\\|").replace('\n', "<br>");
    for (idx, row) in matrix.iter().enumerate() {
        out.push('|');
        for c in 0..cols {
            let cell = row.get(c).map(|s| esc(s)).unwrap_or_default();
            out.push_str(&format!(" {cell} |"));
        }
        out.push('\n');
        if idx == 0 {
            out.push('|');
            for _ in 0..cols {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out.push('\n');
}

#[allow(clippy::too_many_arguments)]
fn render_md_blocks(
    blocks: &[&BlockRecord],
    children_map: &HashMap<Option<String>, Vec<&BlockRecord>>,
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    att_by_id: &HashMap<String, AttachmentMeta>,
    embedded_dbs: &HashMap<String, DatabaseFullData>,
    assets_dir: &Path,
    assets_dir_name: &str,
    indent: usize,
    attachments_exported: &mut u32,
    bytes_written: &mut u64,
    out: &mut String,
) {
    let pad = "  ".repeat(indent);
    let mut ordered_idx = 0usize;

    for b in blocks {
        if b.block_type == "ordered_list_item" {
            ordered_idx += 1;
        } else {
            ordered_idx = 0;
        }
        let props: Value = serde_json::from_str(&b.props_json).unwrap_or(Value::Null);
        let runs = parse_inline_runs(&b.content_json, &b.plain_text);
        let text = runs_to_markdown(&runs);
        let kids = children_map.get(&Some(b.id.clone())).cloned().unwrap_or_default();

        match b.block_type.as_str() {
            "heading" => {
                let lvl = props.get("level").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 6) as usize;
                out.push_str(&format!("{pad}{} {text}\n\n", "#".repeat(lvl)));
            }
            "bullet_list_item" => {
                out.push_str(&format!("{pad}- {text}\n"));
                if !kids.is_empty() {
                    render_md_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, assets_dir, assets_dir_name, indent + 1, attachments_exported, bytes_written, out);
                }
                if indent == 0 {
                    out.push('\n');
                }
                continue;
            }
            "ordered_list_item" => {
                out.push_str(&format!("{pad}{ordered_idx}. {text}\n"));
                if !kids.is_empty() {
                    render_md_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, assets_dir, assets_dir_name, indent + 1, attachments_exported, bytes_written, out);
                }
                if indent == 0 {
                    out.push('\n');
                }
                continue;
            }
            "todo_list_item" => {
                let checked = props.get("checked").and_then(|v| v.as_bool()).unwrap_or(false);
                let mark = if checked { "x" } else { " " };
                out.push_str(&format!("{pad}- [{mark}] {text}\n"));
                if !kids.is_empty() {
                    render_md_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, assets_dir, assets_dir_name, indent + 1, attachments_exported, bytes_written, out);
                }
                if indent == 0 {
                    out.push('\n');
                }
                continue;
            }
            "quote" => {
                if !text.is_empty() {
                    out.push_str(&format!("{pad}> {text}\n\n"));
                }
                for k in &kids {
                    let kr = runs_to_markdown(&parse_inline_runs(&k.content_json, &k.plain_text));
                    out.push_str(&format!("{pad}> {kr}\n"));
                }
                if !kids.is_empty() {
                    out.push('\n');
                }
                continue;
            }
            "callout" => {
                let icon = props.get("icon").and_then(|v| v.as_str()).unwrap_or("💡");
                out.push_str(&format!("{pad}> {icon} "));
                if !text.is_empty() {
                    out.push_str(&format!("{text}\n"));
                }
                for (i, k) in kids.iter().enumerate() {
                    let kr = runs_to_markdown(&parse_inline_runs(&k.content_json, &k.plain_text));
                    if i == 0 && text.is_empty() {
                        out.push_str(&format!("{kr}\n"));
                    } else {
                        out.push_str(&format!("{pad}> {kr}\n"));
                    }
                }
                out.push('\n');
                continue;
            }
            "toggle" => {
                let summary = props.get("summary").and_then(|v| v.as_str()).unwrap_or(&b.plain_text);
                out.push_str(&format!("{pad}<details>\n{pad}<summary>{summary}</summary>\n\n"));
                render_md_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, assets_dir, assets_dir_name, indent, attachments_exported, bytes_written, out);
                out.push_str(&format!("{pad}</details>\n\n"));
                continue;
            }
            "code_block" => {
                let lang = props.get("language").and_then(|v| v.as_str()).unwrap_or("");
                out.push_str(&format!("{pad}```{lang}\n{}\n{pad}```\n\n", b.plain_text));
            }
            "math_block" => {
                let latex = props.get("latex").and_then(|v| v.as_str()).unwrap_or(&b.plain_text);
                out.push_str(&format!("{pad}$$\n{latex}\n{pad}$$\n\n"));
            }
            "mermaid" => {
                let code = props.get("code").and_then(|v| v.as_str()).unwrap_or(&b.plain_text);
                out.push_str(&format!("{pad}```mermaid\n{code}\n{pad}```\n\n"));
            }
            "divider" => {
                out.push_str(&format!("{pad}---\n\n"));
            }
            "table" => {
                let (_, matrix) = extract_table_matrix(b);
                append_gfm_table(&matrix, out);
            }
            "database_ref" => {
                let db_id = props
                    .get("databaseId")
                    .or_else(|| props.get("database_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if let Some(dbf) = embedded_dbs.get(db_id) {
                    out.push_str(&format!("### {}\n\n", dbf.database.title));
                    append_gfm_table(&database_to_matrix(dbf), out);
                }
            }
            "image" | "file" | "pdf" | "audio" | "video" => {
                let att_id = props
                    .get("attachmentId")
                    .or_else(|| props.get("attachment_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let caption = props
                    .get("caption")
                    .or_else(|| props.get("title"))
                    .or_else(|| props.get("originalName"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("attachment");
                if let Some(att) = att_by_id.get(att_id) {
                    if let Ok(plain) = db.read_blob(workspace_dir, cipher, &att.blob_id) {
                        let _ = fs::create_dir_all(assets_dir);
                        let fname = sanitize_filename(&att.original_name, "attachment.bin");
                        let dest = assets_dir.join(&fname);
                        if fs::write(&dest, &plain).is_ok() {
                            *attachments_exported += 1;
                            *bytes_written += plain.len() as u64;
                            let rel = format!("./{assets_dir_name}/{fname}");
                            if b.block_type == "image" {
                                out.push_str(&format!("{pad}![{caption}]({rel})\n\n"));
                            } else {
                                out.push_str(&format!("{pad}[{caption}]({rel})\n\n"));
                            }
                        }
                    }
                }
            }
            "column_list" | "column" | "synced_block" => {
                render_md_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, assets_dir, assets_dir_name, indent, attachments_exported, bytes_written, out);
                continue;
            }
            _ => {
                if !text.is_empty() {
                    out.push_str(&format!("{pad}{text}\n\n"));
                }
            }
        }

        if !kids.is_empty() {
            render_md_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, assets_dir, assets_dir_name, indent, attachments_exported, bytes_written, out);
        }
    }
}

// ============================================================================
// 2. Native Word (.docx) OOXML Exporter
// ============================================================================

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Strip illegal XML 1.0 control chars except tab/lf/cr
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

fn docx_runs_xml(runs: &[InlineRun]) -> String {
    let mut xml = String::new();
    for r in runs {
        if r.text == "\n" {
            xml.push_str("<w:r><w:br/></w:r>");
            continue;
        }
        xml.push_str("<w:r><w:rPr>");
        xml.push_str(r#"<w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Microsoft YaHei"/>"#);
        if r.bold {
            xml.push_str("<w:b/>");
        }
        if r.italic {
            xml.push_str("<w:i/>");
        }
        if r.underline || r.href.is_some() {
            xml.push_str(r#"<w:u w:val="single"/>"#);
        }
        if r.strike {
            xml.push_str("<w:strike/>");
        }
        if r.href.is_some() {
            xml.push_str(r#"<w:color w:val="2563EB"/>"#);
        }
        if r.code {
            xml.push_str(r#"<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Microsoft YaHei"/>"#);
            xml.push_str(r#"<w:shd w:val="clear" w:color="auto" w:fill="F1F5F9"/>"#);
        }
        xml.push_str("</w:rPr>");
        xml.push_str(&format!(
            r#"<w:t xml:space="preserve">{}</w:t>"#,
            xml_escape(&r.text)
        ));
        xml.push_str("</w:r>");
    }
    xml
}

fn docx_paragraph(style: Option<&str>, runs_xml: &str, extra_ppr: &str) -> String {
    let style_xml = style
        .map(|s| format!(r#"<w:pStyle w:val="{s}"/>"#))
        .unwrap_or_default();
    format!("<w:p><w:pPr>{style_xml}{extra_ppr}</w:pPr>{runs_xml}</w:p>")
}

fn docx_table_xml(matrix: &[Vec<String>], has_header: bool) -> String {
    if matrix.is_empty() {
        return String::new();
    }
    let cols = matrix.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return String::new();
    }
    let mut xml = String::from(
        r#"<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/><w:left w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/><w:right w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/></w:tblBorders></w:tblPr>"#,
    );
    let col_w = 9000 / (cols.max(1) as u32);
    for (r_idx, row) in matrix.iter().enumerate() {
        let is_hdr = has_header && r_idx == 0;
        xml.push_str("<w:tr>");
        for c_idx in 0..cols {
            let text = row.get(c_idx).map(|s| s.as_str()).unwrap_or("");
            let shd = if is_hdr {
                r#"<w:shd w:val="clear" w:color="auto" w:fill="EEF2FF"/>"#
            } else {
                ""
            };
            let run = docx_runs_xml(&[InlineRun {
                text: text.to_string(),
                bold: is_hdr,
                ..Default::default()
            }]);
            xml.push_str(&format!(
                r#"<w:tc><w:tcPr><w:tcW w:w="{col_w}" w:type="dxa"/>{shd}</w:tcPr><w:p>{run}</w:p></w:tc>"#
            ));
        }
        xml.push_str("</w:tr>");
    }
    xml.push_str("</w:tbl><w:p/>");
    xml
}

fn render_docx_blocks(
    blocks: &[&BlockRecord],
    children_map: &HashMap<Option<String>, Vec<&BlockRecord>>,
    embedded_dbs: &HashMap<String, DatabaseFullData>,
    indent: usize,
    body_xml: &mut String,
) {
    let mut ordered_idx = 0usize;
    let indent_twips = (indent as u32) * 360;

    for b in blocks {
        if b.block_type == "ordered_list_item" {
            ordered_idx += 1;
        } else {
            ordered_idx = 0;
        }
        let props: Value = serde_json::from_str(&b.props_json).unwrap_or(Value::Null);
        let runs = parse_inline_runs(&b.content_json, &b.plain_text);
        let kids = children_map.get(&Some(b.id.clone())).cloned().unwrap_or_default();

        match b.block_type.as_str() {
            "heading" => {
                let lvl = props.get("level").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 3);
                let style = format!("Heading{lvl}");
                body_xml.push_str(&docx_paragraph(Some(&style), &docx_runs_xml(&runs), ""));
            }
            "bullet_list_item" => {
                let mut prefixed = vec![InlineRun {
                    text: "• ".to_string(),
                    bold: true,
                    ..Default::default()
                }];
                prefixed.extend(runs);
                let ppr = format!(r#"<w:ind w:left="{}"/>"#, 360 + indent_twips);
                body_xml.push_str(&docx_paragraph(None, &docx_runs_xml(&prefixed), &ppr));
                if !kids.is_empty() {
                    render_docx_blocks(&kids, children_map, embedded_dbs, indent + 1, body_xml);
                }
                continue;
            }
            "ordered_list_item" => {
                let mut prefixed = vec![InlineRun {
                    text: format!("{ordered_idx}. "),
                    bold: true,
                    ..Default::default()
                }];
                prefixed.extend(runs);
                let ppr = format!(r#"<w:ind w:left="{}"/>"#, 360 + indent_twips);
                body_xml.push_str(&docx_paragraph(None, &docx_runs_xml(&prefixed), &ppr));
                if !kids.is_empty() {
                    render_docx_blocks(&kids, children_map, embedded_dbs, indent + 1, body_xml);
                }
                continue;
            }
            "todo_list_item" => {
                let checked = props.get("checked").and_then(|v| v.as_bool()).unwrap_or(false);
                let mut prefixed = vec![InlineRun {
                    text: if checked { "☑ " } else { "☐ " }.to_string(),
                    ..Default::default()
                }];
                prefixed.extend(runs);
                let ppr = format!(r#"<w:ind w:left="{}"/>"#, 360 + indent_twips);
                body_xml.push_str(&docx_paragraph(None, &docx_runs_xml(&prefixed), &ppr));
                if !kids.is_empty() {
                    render_docx_blocks(&kids, children_map, embedded_dbs, indent + 1, body_xml);
                }
                continue;
            }
            "quote" => {
                let ppr = r#"<w:ind w:left="480"/><w:pBdr><w:left w:val="single" w:sz="18" w:space="8" w:color="94A3B8"/></w:pBdr>"#;
                if !runs.is_empty() {
                    body_xml.push_str(&docx_paragraph(None, &docx_runs_xml(&runs), ppr));
                }
                for k in &kids {
                    let kr = parse_inline_runs(&k.content_json, &k.plain_text);
                    body_xml.push_str(&docx_paragraph(None, &docx_runs_xml(&kr), ppr));
                }
                continue;
            }
            "callout" => {
                let icon = props.get("icon").and_then(|v| v.as_str()).unwrap_or("💡");
                let ppr = r#"<w:shd w:val="clear" w:color="auto" w:fill="EFF6FF"/><w:ind w:left="240" w:right="240"/>"#;
                let mut prefixed = vec![InlineRun {
                    text: format!("{icon} "),
                    ..Default::default()
                }];
                prefixed.extend(runs);
                body_xml.push_str(&docx_paragraph(None, &docx_runs_xml(&prefixed), ppr));
                for k in &kids {
                    let kr = parse_inline_runs(&k.content_json, &k.plain_text);
                    body_xml.push_str(&docx_paragraph(None, &docx_runs_xml(&kr), ppr));
                }
                continue;
            }
            "code_block" | "math_block" | "mermaid" => {
                let text = if b.block_type == "math_block" {
                    props.get("latex").and_then(|v| v.as_str()).unwrap_or(&b.plain_text)
                } else if b.block_type == "mermaid" {
                    props.get("code").and_then(|v| v.as_str()).unwrap_or(&b.plain_text)
                } else {
                    b.plain_text.as_str()
                };
                let ppr = r#"<w:shd w:val="clear" w:color="auto" w:fill="F1F5F9"/><w:ind w:left="240" w:right="240"/>"#;
                for line in text.lines() {
                    let r = docx_runs_xml(&[InlineRun {
                        text: line.to_string(),
                        code: true,
                        ..Default::default()
                    }]);
                    body_xml.push_str(&docx_paragraph(None, &r, ppr));
                }
            }
            "divider" => {
                let ppr = r#"<w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="CBD5E1"/></w:pBdr>"#;
                body_xml.push_str(&docx_paragraph(None, "", ppr));
            }
            "table" => {
                let (has_header, matrix) = extract_table_matrix(b);
                body_xml.push_str(&docx_table_xml(&matrix, has_header));
            }
            "database_ref" => {
                let db_id = props
                    .get("databaseId")
                    .or_else(|| props.get("database_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if let Some(dbf) = embedded_dbs.get(db_id) {
                    let h = docx_runs_xml(&[InlineRun {
                        text: dbf.database.title.clone(),
                        bold: true,
                        ..Default::default()
                    }]);
                    body_xml.push_str(&docx_paragraph(Some("Heading3"), &h, ""));
                    body_xml.push_str(&docx_table_xml(&database_to_matrix(dbf), true));
                }
            }
            "toggle" => {
                let summary = props.get("summary").and_then(|v| v.as_str()).unwrap_or(&b.plain_text);
                let r = docx_runs_xml(&[InlineRun {
                    text: format!("▸ {summary}"),
                    bold: true,
                    ..Default::default()
                }]);
                body_xml.push_str(&docx_paragraph(None, &r, ""));
                render_docx_blocks(&kids, children_map, embedded_dbs, indent + 1, body_xml);
                continue;
            }
            "column_list" | "column" | "synced_block" => {
                render_docx_blocks(&kids, children_map, embedded_dbs, indent, body_xml);
                continue;
            }
            _ => {
                if !runs.is_empty() {
                    body_xml.push_str(&docx_paragraph(None, &docx_runs_xml(&runs), ""));
                }
            }
        }

        if !kids.is_empty() {
            render_docx_blocks(&kids, children_map, embedded_dbs, indent, body_xml);
        }
    }
}

fn export_single_docx(
    page: &PageMeta,
    blocks: &[BlockRecord],
    full_page_db: Option<&DatabaseFullData>,
    embedded_dbs: &HashMap<String, DatabaseFullData>,
    out_path: &Path,
) -> AppResult<ExportResult> {
    let mut body_xml = String::new();
    let title_run = docx_runs_xml(&[InlineRun {
        text: page_display_title(page),
        bold: true,
        ..Default::default()
    }]);
    body_xml.push_str(&docx_paragraph(Some("Title"), &title_run, ""));

    if let Some(dbf) = full_page_db {
        if !dbf.database.description.trim().is_empty() {
            let d = docx_runs_xml(&[InlineRun {
                text: dbf.database.description.clone(),
                italic: true,
                ..Default::default()
            }]);
            body_xml.push_str(&docx_paragraph(None, &d, ""));
        }
        body_xml.push_str(&docx_table_xml(&database_to_matrix(dbf), true));
    } else {
        let children_map = build_children_map(blocks);
        let roots = children_map.get(&None).cloned().unwrap_or_default();
        render_docx_blocks(&roots, &children_map, embedded_dbs, 0, &mut body_xml);
    }

    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    {body_xml}
    <w:sectPr>
      <w:pgSz w:w="11906" w:h="16838"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
    </w:sectPr>
  </w:body>
</w:document>"#
    );

    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#;

    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

    let doc_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults>
    <w:rPrDefault>
      <w:rPr>
        <w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Microsoft YaHei"/>
        <w:sz w:val="22"/>
      </w:rPr>
    </w:rPrDefault>
    <w:pPrDefault>
      <w:pPr><w:spacing w:after="140" w:line="300" w:lineRule="auto"/></w:pPr>
    </w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:styleId="Title">
    <w:name w:val="Title"/>
    <w:pPr><w:spacing w:after="240"/></w:pPr>
    <w:rPr><w:b/><w:sz w:val="44"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading1">
    <w:name w:val="heading 1"/>
    <w:pPr><w:spacing w:before="240" w:after="120"/></w:pPr>
    <w:rPr><w:b/><w:sz w:val="34"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/>
    <w:pPr><w:spacing w:before="200" w:after="100"/></w:pPr>
    <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading3">
    <w:name w:val="heading 3"/>
    <w:pPr><w:spacing w:before="160" w:after="80"/></w:pPr>
    <w:rPr><w:b/><w:sz w:val="24"/></w:rPr>
  </w:style>
</w:styles>"#;

    let file = fs::File::create(out_path)?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let write_entry = |z: &mut ZipWriter<fs::File>, name: &str, data: &str| -> AppResult<()> {
        z.start_file(name, opts)
            .map_err(|e| AppError::IoError(e.to_string()))?;
        z.write_all(data.as_bytes())?;
        Ok(())
    };

    write_entry(&mut zip, "[Content_Types].xml", content_types)?;
    write_entry(&mut zip, "_rels/.rels", root_rels)?;
    write_entry(&mut zip, "word/_rels/document.xml.rels", doc_rels)?;
    write_entry(&mut zip, "word/styles.xml", styles_xml)?;
    write_entry(&mut zip, "word/document.xml", &document_xml)?;
    zip.finish()
        .map_err(|e| AppError::IoError(e.to_string()))?;

    let bytes_written = fs::metadata(out_path)?.len();
    Ok(ExportResult {
        output_path: out_path.to_string_lossy().into_owned(),
        pages_exported: 1,
        attachments_exported: 0,
        bytes_written,
    })
}

// ============================================================================
// 3. Printable PDF Exporter (.pdf) via Headless Edge / Chromium (zero temp leak)
// ============================================================================

struct SecureTempDirGuard(PathBuf);
impl Drop for SecureTempDirGuard {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = secure_wipe_dir(&self.0);
        }
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn runs_to_html(runs: &[InlineRun]) -> String {
    let mut out = String::new();
    for r in runs {
        if r.text == "\n" {
            out.push_str("<br/>");
            continue;
        }
        let mut s = html_escape(&r.text);
        if r.code {
            s = format!("<code>{s}</code>");
        } else {
            if r.bold {
                s = format!("<strong>{s}</strong>");
            }
            if r.italic {
                s = format!("<em>{s}</em>");
            }
            if r.underline && r.href.is_none() {
                s = format!("<u>{s}</u>");
            }
            if r.strike {
                s = format!("<s>{s}</s>");
            }
        }
        if let Some(href) = &r.href {
            s = format!(r#"<a href="{}">{s}</a>"#, html_escape(href));
        }
        out.push_str(&s);
    }
    out
}

fn html_table(matrix: &[Vec<String>], has_header: bool) -> String {
    if matrix.is_empty() {
        return String::new();
    }
    let cols = matrix.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut out = String::from("<table>");
    for (idx, row) in matrix.iter().enumerate() {
        let is_hdr = has_header && idx == 0;
        let tag = if is_hdr { "th" } else { "td" };
        out.push_str("<tr>");
        for c in 0..cols {
            let val = row.get(c).map(|s| html_escape(s)).unwrap_or_default();
            out.push_str(&format!("<{tag}>{val}</{tag}>"));
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
    out
}

#[allow(clippy::too_many_arguments)]
fn render_html_blocks(
    blocks: &[&BlockRecord],
    children_map: &HashMap<Option<String>, Vec<&BlockRecord>>,
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    att_by_id: &HashMap<String, AttachmentMeta>,
    embedded_dbs: &HashMap<String, DatabaseFullData>,
    out: &mut String,
) {
    let mut ordered_idx = 0usize;
    for b in blocks {
        if b.block_type == "ordered_list_item" {
            ordered_idx += 1;
        } else {
            ordered_idx = 0;
        }
        let props: Value = serde_json::from_str(&b.props_json).unwrap_or(Value::Null);
        let runs = parse_inline_runs(&b.content_json, &b.plain_text);
        let html = runs_to_html(&runs);
        let kids = children_map.get(&Some(b.id.clone())).cloned().unwrap_or_default();

        match b.block_type.as_str() {
            "heading" => {
                let lvl = props.get("level").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 3);
                out.push_str(&format!("<h{lvl}>{html}</h{lvl}>"));
            }
            "bullet_list_item" => {
                out.push_str(&format!(r#"<div class="li">• {html}</div>"#));
            }
            "ordered_list_item" => {
                out.push_str(&format!(r#"<div class="li">{ordered_idx}. {html}</div>"#));
            }
            "todo_list_item" => {
                let checked = props.get("checked").and_then(|v| v.as_bool()).unwrap_or(false);
                let mark = if checked { "☑" } else { "☐" };
                let cls = if checked { "li todo-done" } else { "li" };
                out.push_str(&format!(r#"<div class="{cls}">{mark} {html}</div>"#));
            }
            "quote" => {
                out.push_str("<blockquote>");
                if !html.is_empty() {
                    out.push_str(&format!("<p>{html}</p>"));
                }
                render_html_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, out);
                out.push_str("</blockquote>");
                continue;
            }
            "callout" => {
                let icon = props.get("icon").and_then(|v| v.as_str()).unwrap_or("💡");
                out.push_str(&format!(r#"<div class="callout"><span class="callout-icon">{}</span><div class="callout-body">"#, html_escape(icon)));
                if !html.is_empty() {
                    out.push_str(&format!("<p>{html}</p>"));
                }
                render_html_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, out);
                out.push_str("</div></div>");
                continue;
            }
            "code_block" | "math_block" | "mermaid" => {
                let raw = if b.block_type == "math_block" {
                    props.get("latex").and_then(|v| v.as_str()).unwrap_or(&b.plain_text)
                } else if b.block_type == "mermaid" {
                    props.get("code").and_then(|v| v.as_str()).unwrap_or(&b.plain_text)
                } else {
                    b.plain_text.as_str()
                };
                out.push_str(&format!("<pre><code>{}</code></pre>", html_escape(raw)));
            }
            "divider" => out.push_str("<hr/>"),
            "table" => {
                let (has_hdr, matrix) = extract_table_matrix(b);
                out.push_str(&html_table(&matrix, has_hdr));
            }
            "database_ref" => {
                let db_id = props
                    .get("databaseId")
                    .or_else(|| props.get("database_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if let Some(dbf) = embedded_dbs.get(db_id) {
                    out.push_str(&format!("<h3>{}</h3>", html_escape(&dbf.database.title)));
                    out.push_str(&html_table(&database_to_matrix(dbf), true));
                }
            }
            "image" => {
                let att_id = props
                    .get("attachmentId")
                    .or_else(|| props.get("attachment_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if let Some(att) = att_by_id.get(att_id) {
                    if let Ok(plain) = db.read_blob(workspace_dir, cipher, &att.blob_id) {
                        let b64 = BASE64.encode(&plain);
                        out.push_str(&format!(
                            r#"<figure><img src="data:{};base64,{}" alt="{}"/></figure>"#,
                            html_escape(&att.mime_type),
                            b64,
                            html_escape(&att.original_name)
                        ));
                    }
                }
            }
            "column_list" | "column" | "synced_block" | "toggle" => {
                if b.block_type == "toggle" {
                    let summary = props.get("summary").and_then(|v| v.as_str()).unwrap_or(&b.plain_text);
                    out.push_str(&format!("<p><strong>▸ {}</strong></p>", html_escape(summary)));
                }
                render_html_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, out);
                continue;
            }
            _ => {
                if !html.is_empty() {
                    out.push_str(&format!("<p>{html}</p>"));
                }
            }
        }

        if !kids.is_empty() {
            render_html_blocks(&kids, children_map, db, workspace_dir, cipher, att_by_id, embedded_dbs, out);
        }
    }
}

fn find_headless_chromium_binary() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ];
    #[cfg(target_os = "macos")]
    let candidates = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ];
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let candidates = [
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/microsoft-edge",
    ];

    for c in candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn export_single_pdf(
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    page: &PageMeta,
    blocks: &[BlockRecord],
    att_by_id: &HashMap<String, AttachmentMeta>,
    full_page_db: Option<&DatabaseFullData>,
    embedded_dbs: &HashMap<String, DatabaseFullData>,
    out_path: &Path,
) -> AppResult<ExportResult> {
    let browser = find_headless_chromium_binary().ok_or_else(|| {
        AppError::IoError(
            "未检测到 Microsoft Edge 或 Chrome 浏览器，无法生成 PDF（请确认已安装 Edge/Chrome）"
                .to_string(),
        )
    })?;

    let mut body = String::new();
    body.push_str(&format!(
        r#"<h1 class="doc-title">{}</h1>"#,
        html_escape(&page_display_title(page))
    ));

    if let Some(dbf) = full_page_db {
        if !dbf.database.description.trim().is_empty() {
            body.push_str(&format!(
                r#"<p class="doc-desc">{}</p>"#,
                html_escape(&dbf.database.description)
            ));
        }
        body.push_str(&html_table(&database_to_matrix(dbf), true));
    } else {
        let children_map = build_children_map(blocks);
        let roots = children_map.get(&None).cloned().unwrap_or_default();
        render_html_blocks(
            &roots,
            &children_map,
            db,
            workspace_dir,
            cipher,
            att_by_id,
            embedded_dbs,
            &mut body,
        );
    }

    let full_html = format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8" />
<title>{}</title>
<style>
  @page {{ size: A4; margin: 18mm 16mm; }}
  body {{
    font-family: "Microsoft YaHei", "PingFang SC", "Noto Sans CJK SC", "Segoe UI Emoji", sans-serif;
    color: #1e293b;
    font-size: 13.5px;
    line-height: 1.7;
    margin: 0;
  }}
  .doc-title {{ font-size: 24px; font-weight: 700; margin: 0 0 14px; border-bottom: 1px solid #e2e8f0; padding-bottom: 10px; }}
  .doc-desc {{ color: #64748b; margin: 0 0 14px; font-size: 12.5px; }}
  h1 {{ font-size: 20px; margin: 18px 0 8px; }}
  h2 {{ font-size: 17px; margin: 16px 0 6px; }}
  h3 {{ font-size: 15px; margin: 14px 0 6px; }}
  p {{ margin: 0 0 10px; }}
  .li {{ margin: 0 0 6px; padding-left: 16px; }}
  .todo-done {{ color: #64748b; text-decoration: line-through; }}
  blockquote {{ margin: 10px 0; padding: 6px 14px; border-left: 3px solid #94a3b8; color: #475569; background: #f8fafc; }}
  .callout {{ display: flex; gap: 10px; padding: 10px 14px; margin: 10px 0; border-radius: 8px; background: #eff6ff; border: 1px solid #bfdbfe; }}
  .callout-icon {{ font-size: 16px; }}
  pre {{ background: #f1f5f9; padding: 10px 12px; border-radius: 6px; overflow-x: auto; font-family: Consolas, monospace; font-size: 12px; white-space: pre-wrap; word-break: break-word; }}
  code {{ background: #f1f5f9; padding: 1px 4px; border-radius: 4px; font-family: Consolas, monospace; font-size: 12px; }}
  pre code {{ background: none; padding: 0; }}
  table {{ width: 100%; border-collapse: collapse; margin: 12px 0; font-size: 12.5px; }}
  th, td {{ border: 1px solid #cbd5e1; padding: 6px 8px; text-align: left; vertical-align: top; }}
  th {{ background: #eef2ff; font-weight: 600; }}
  hr {{ border: none; border-top: 1px solid #cbd5e1; margin: 16px 0; }}
  figure {{ margin: 12px 0; text-align: center; }}
  img {{ max-width: 100%; max-height: 480px; border-radius: 6px; }}
  a {{ color: #2563eb; }}
</style>
</head>
<body>
{body}
</body>
</html>"#,
        html_escape(&page_display_title(page))
    );

    let tmp_dir = std::env::temp_dir().join(format!("cn_pdf_export_{}", new_id()));
    fs::create_dir_all(&tmp_dir)?;
    let _guard = SecureTempDirGuard(tmp_dir.clone());
    let html_path = tmp_dir.join("render.html");
    let profile_dir = tmp_dir.join("profile");
    fs::write(&html_path, full_html.as_bytes())?;

    let abs_out = if out_path.is_absolute() {
        out_path.to_path_buf()
    } else {
        std::env::current_dir()?.join(out_path)
    };
    let html_url = format!(
        "file:///{}",
        html_path.to_string_lossy().replace('\\', "/")
    );

    let mut cmd = Command::new(&browser);
    cmd.arg("--headless=new")
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--no-pdf-header-footer")
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg(format!("--print-to-pdf={}", abs_out.display()))
        .arg(&html_url);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd.output().map_err(|e| {
        AppError::IoError(format!("调用无头浏览器生成 PDF 失败: {e}"))
    })?;

    if !output.status.success() || !abs_out.exists() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::IoError(format!(
            "PDF 导出失败 (exit {:?}): {}",
            output.status.code(),
            stderr.trim()
        )));
    }

    let bytes_written = fs::metadata(&abs_out)?.len();
    Ok(ExportResult {
        output_path: abs_out.to_string_lossy().into_owned(),
        pages_exported: 1,
        attachments_exported: 0,
        bytes_written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cn_core::{BlockMutation, CreatePageInput, HlcClock};
    use cn_crypto::VaultKeys;
    use cn_storage::CnCryptoBlobCipher;
    use tempfile::TempDir;

    #[test]
    fn test_single_page_export_markdown_docx_and_pdf() {
        let dir = TempDir::new().unwrap();
        let db_key = [0x33u8; 32];
        let db = VaultDb::open(&dir.path().join("vault.db"), "ws1", &db_key).unwrap();
        let clock = HlcClock::new("dev1");
        let keys = std::sync::Arc::new(VaultKeys {
            dek: [0x22u8; 32],
            db_key,
            blob_master_key: [0x44u8; 32],
            sync_key: [0x55u8; 32],
            node_wrap_key: [0x66u8; 32],
        });
        let cipher = CnCryptoBlobCipher::new(keys);

        let page = db
            .create_page(
                &CreatePageInput {
                    workspace_id: "ws1".into(),
                    parent_id: None,
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: "🚀 项目周报".into(),
                    icon: Some("🚀".into()),
                    template_id: None,
                    is_template: Some(false),
                },
                &clock,
            )
            .unwrap();

        let table_json = serde_json::json!({
            "hasHeaderRow": true,
            "hasHeaderCol": false,
            "colWidths": [150, 150],
            "rows": [
                [{"content": [{"type": "text", "text": "模块"}]}, {"content": [{"type": "text", "text": "状态"}]}],
                [{"content": [{"type": "text", "text": "多维表"}]}, {"content": [{"type": "text", "text": "已完成"}]}]
            ]
        })
        .to_string();

        db.apply_block_mutations(
            &page.id,
            &[
                BlockMutation::UpsertBlock {
                    id: new_id(),
                    parent_id: None,
                    order_key: "a0".into(),
                    block_type: "heading".into(),
                    props_json: r#"{"level":2}"#.into(),
                    content_json: r#"[{"type":"text","text":"核心进展"}]"#.into(),
                    plain_text: "核心进展".into(),
                },
                BlockMutation::UpsertBlock {
                    id: new_id(),
                    parent_id: None,
                    order_key: "a1".into(),
                    block_type: "todo_list_item".into(),
                    props_json: r#"{"checked":true}"#.into(),
                    content_json: r#"[{"type":"text","text":"支持 Word 与 PDF 导出","marks":[{"type":"bold"}]}]"#.into(),
                    plain_text: "支持 Word 与 PDF 导出".into(),
                },
                BlockMutation::UpsertBlock {
                    id: new_id(),
                    parent_id: None,
                    order_key: "a2".into(),
                    block_type: "table".into(),
                    props_json: "{}".into(),
                    content_json: table_json,
                    plain_text: "模块 状态".into(),
                },
            ],
            &clock,
        )
        .unwrap();

        // 1. Markdown export
        let md_path = dir.path().join("report.md");
        let md_res = export_page_document(
            &db,
            dir.path(),
            &cipher,
            &ExportPageInput {
                workspace_id: "ws1".into(),
                page_id: page.id.clone(),
                format: PageExportFormat::Markdown,
                output_file_path: md_path.to_string_lossy().into_owned(),
            },
        )
        .unwrap();
        assert_eq!(md_res.pages_exported, 1);
        let md_text = fs::read_to_string(&md_path).unwrap();
        assert!(md_text.contains("# 🚀 项目周报"));
        assert!(md_text.contains("## 核心进展"));
        assert!(md_text.contains("- [x] **支持 Word 与 PDF 导出**"));
        assert!(md_text.contains("| 多维表 | 已完成 |"));

        // 2. Word (.docx) export
        let docx_path = dir.path().join("report.docx");
        let docx_res = export_page_document(
            &db,
            dir.path(),
            &cipher,
            &ExportPageInput {
                workspace_id: "ws1".into(),
                page_id: page.id.clone(),
                format: PageExportFormat::Docx,
                output_file_path: docx_path.to_string_lossy().into_owned(),
            },
        )
        .unwrap();
        assert!(docx_res.bytes_written > 500);
        let zip_file = fs::File::open(&docx_path).unwrap();
        let mut archive = zip::ZipArchive::new(zip_file).unwrap();
        let mut doc_xml = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("word/document.xml").unwrap(), &mut doc_xml).unwrap();
        assert!(doc_xml.contains("项目周报"));
        assert!(doc_xml.contains("<w:tbl>"));
        assert!(doc_xml.contains("多维表"));

        // 3. PDF export (runs when Edge/Chrome is installed on host)
        if find_headless_chromium_binary().is_some() {
            let pdf_path = dir.path().join("report.pdf");
            let pdf_res = export_page_document(
                &db,
                dir.path(),
                &cipher,
                &ExportPageInput {
                    workspace_id: "ws1".into(),
                    page_id: page.id.clone(),
                    format: PageExportFormat::Pdf,
                    output_file_path: pdf_path.to_string_lossy().into_owned(),
                },
            )
            .unwrap();
            assert!(pdf_res.bytes_written > 1000);
            let pdf_bytes = fs::read(&pdf_path).unwrap();
            assert!(pdf_bytes.starts_with(b"%PDF-"), "exported file must be a valid PDF");
        }
    }
}
