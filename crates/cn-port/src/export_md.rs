//! Standard Markdown + `assets/` tree exporter (DESIGN-02 §6 & DESIGN-04 §1.2).
//!
//! - Traverses either a single page subtree (`root_page_id: Some(...)`) or the entire workspace
//! - Writes nested directories + `.md` files + `assets/` relative attachments
//! - Decrypts `.cnblob` attachments via `BlobCipher` ONLY into the user-requested export directory
//! - Converts all block types cleanly (headings, lists, todos, toggles, callouts, quotes, code
//!   blocks, math `$$`, mermaid, enhanced tables -> valid GFM tables, `pageLink` -> relative
//!   `[Title](./path.md)` or `[[Title]]` when `use_wikilinks = true`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use cn_core::{
    AppError, AppResult, AttachmentMeta, BlockRecord, ExportMarkdownInput, ExportResult, NodeType,
    PageNode,
};
use cn_storage::{BlobCipher, VaultDb};
use serde_json::Value;

use crate::util::{relative_posix_path, sanitize_filename};

/// Export a workspace (or single page subtree) to standard Markdown files + `assets/`.
pub fn export_markdown(
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    input: &ExportMarkdownInput,
) -> AppResult<ExportResult> {
    let output_dir = PathBuf::from(&input.output_dir);
    fs::create_dir_all(&output_dir)?;

    let all_nodes = db.get_page_tree()?;
    let node_by_id: HashMap<String, PageNode> = all_nodes
        .iter()
        .cloned()
        .map(|n| (n.id.clone(), n))
        .collect();

    let mut children_map: HashMap<Option<String>, Vec<PageNode>> = HashMap::new();
    for node in &all_nodes {
        children_map
            .entry(node.parent_id.clone())
            .or_default()
            .push(node.clone());
    }
    for kids in children_map.values_mut() {
        kids.sort_by(|a, b| a.order_key.cmp(&b.order_key).then_with(|| a.id.cmp(&b.id)));
    }

    // Determine roots to export
    let roots: Vec<PageNode> = match &input.root_page_id {
        Some(root_id) => {
            let root = node_by_id
                .get(root_id)
                .ok_or_else(|| AppError::NotFound(format!("root page '{root_id}' not found")))?
                .clone();
            vec![root]
        }
        None => children_map.get(&None).cloned().unwrap_or_default(),
    };

    // Pass 1: Assign unique nested output `.md` paths for every exported page so cross-page
    // relative links resolve accurately regardless of traversal order.
    let mut page_paths: HashMap<String, PathBuf> = HashMap::new();
    let mut ordered_pages: Vec<PageNode> = Vec::new();
    assign_page_paths(
        &roots,
        &output_dir,
        &children_map,
        &mut page_paths,
        &mut ordered_pages,
    );

    // Prepare assets exporter state (deduplicated by blob_id)
    let assets_dir = output_dir.join("assets");
    let mut used_asset_names: HashSet<String> = HashSet::new();
    let mut blob_to_asset_path: HashMap<String, PathBuf> = HashMap::new();
    let mut attachments_exported: u32 = 0;
    let mut bytes_written: u64 = 0;

    // Pass 2: Export each page's attachments & render Markdown
    for page in &ordered_pages {
        let md_path = page_paths
            .get(&page.id)
            .expect("assigned in pass 1")
            .clone();
        if let Some(parent) = md_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let page_attachments = db.list_page_attachments(&page.id)?;
        let mut att_by_id: HashMap<String, AttachmentMeta> = HashMap::new();
        let mut att_asset_paths: HashMap<String, PathBuf> = HashMap::new();

        for att in page_attachments {
            let asset_path = match blob_to_asset_path.get(&att.blob_id) {
                Some(existing) => existing.clone(),
                None => {
                    let decrypted = db.read_blob(workspace_dir, cipher, &att.blob_id)?;
                    fs::create_dir_all(&assets_dir)?;
                    let unique_name =
                        make_unique_asset_name(&att.original_name, &mut used_asset_names);
                    let dest = assets_dir.join(unique_name);
                    fs::write(&dest, &decrypted)?;
                    bytes_written += decrypted.len() as u64;
                    attachments_exported += 1;
                    blob_to_asset_path.insert(att.blob_id.clone(), dest.clone());
                    dest
                }
            };
            att_asset_paths.insert(att.id.clone(), asset_path.clone());
            att_asset_paths.insert(att.blob_id.clone(), asset_path);
            att_by_id.insert(att.id.clone(), att);
        }

        let page_blocks_resp = db.get_page_blocks(&page.id)?;
        let ctx = RenderContext {
            current_dir: md_path.parent().unwrap_or(&output_dir),
            use_wikilinks: input.use_wikilinks,
            page_paths: &page_paths,
            node_by_id: &node_by_id,
            att_by_id: &att_by_id,
            att_asset_paths: &att_asset_paths,
        };

        let markdown = render_page_markdown(page, &page_blocks_resp.blocks, &ctx);
        let md_bytes = markdown.as_bytes();
        fs::write(&md_path, md_bytes)?;
        bytes_written += md_bytes.len() as u64;
    }

    Ok(ExportResult {
        output_path: output_dir.to_string_lossy().into_owned(),
        pages_exported: ordered_pages.len() as u32,
        attachments_exported,
        bytes_written,
    })
}

fn assign_page_paths(
    siblings: &[PageNode],
    dir: &Path,
    children_map: &HashMap<Option<String>, Vec<PageNode>>,
    page_paths: &mut HashMap<String, PathBuf>,
    ordered_pages: &mut Vec<PageNode>,
) {
    let mut used_stems: HashSet<String> = HashSet::new();
    for node in siblings {
        let base_stem = sanitize_filename(&node.title, "Untitled");
        let stem = deduplicate_stem(&base_stem, &mut used_stems);
        let md_file = dir.join(format!("{stem}.md"));
        page_paths.insert(node.id.clone(), md_file);
        ordered_pages.push(node.clone());

        let kids = children_map
            .get(&Some(node.id.clone()))
            .cloned()
            .unwrap_or_default();
        if !kids.is_empty() || node.node_type == NodeType::Folder {
            let child_dir = dir.join(&stem);
            assign_page_paths(&kids, &child_dir, children_map, page_paths, ordered_pages);
        }
    }
}

fn deduplicate_stem(base: &str, used: &mut HashSet<String>) -> String {
    let key = base.to_ascii_lowercase();
    if used.insert(key) {
        return base.to_string();
    }
    let mut n = 2u32;
    loop {
        let candidate = format!("{base} ({n})");
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

fn make_unique_asset_name(original_name: &str, used: &mut HashSet<String>) -> String {
    let safe = sanitize_filename(original_name, "attachment.bin");
    let key = safe.to_ascii_lowercase();
    if used.insert(key) {
        return safe;
    }
    let path = Path::new(&safe);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment");
    let ext = path.extension().and_then(|e| e.to_str());
    let mut n = 2u32;
    loop {
        let candidate = match ext {
            Some(e) if !e.is_empty() => format!("{stem}_{n}.{e}"),
            _ => format!("{stem}_{n}"),
        };
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

struct RenderContext<'a> {
    current_dir: &'a Path,
    use_wikilinks: bool,
    page_paths: &'a HashMap<String, PathBuf>,
    node_by_id: &'a HashMap<String, PageNode>,
    att_by_id: &'a HashMap<String, AttachmentMeta>,
    att_asset_paths: &'a HashMap<String, PathBuf>,
}

fn render_page_markdown(
    page: &PageNode,
    blocks: &[BlockRecord],
    ctx: &RenderContext<'_>,
) -> String {
    let mut out = String::new();
    let title = if page.title.trim().is_empty() {
        "Untitled"
    } else {
        page.title.trim()
    };
    out.push_str(&format!("# {title}\n\n"));

    let mut children_by_parent: HashMap<Option<String>, Vec<&BlockRecord>> = HashMap::new();
    for b in blocks {
        children_by_parent
            .entry(b.parent_id.clone())
            .or_default()
            .push(b);
    }
    for kids in children_by_parent.values_mut() {
        kids.sort_by(|a, b| a.order_key.cmp(&b.order_key).then_with(|| a.id.cmp(&b.id)));
    }

    let roots = children_by_parent
        .get(&None)
        .cloned()
        .unwrap_or_default();
    let mut referenced_att_ids: HashSet<String> = HashSet::new();

    render_block_list(
        &roots,
        &children_by_parent,
        ctx,
        0,
        &mut referenced_att_ids,
        &mut out,
    );

    // For folder pages (or direct page attachments not tied to a media block), list attached files
    let unreferenced: Vec<&AttachmentMeta> = ctx
        .att_by_id
        .values()
        .filter(|a| !referenced_att_ids.contains(&a.id) && !referenced_att_ids.contains(&a.blob_id))
        .collect();
    if !unreferenced.is_empty() {
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str("## Attachments\n\n");
        let mut sorted = unreferenced;
        sorted.sort_by(|a, b| a.original_name.cmp(&b.original_name));
        for att in sorted {
            if let Some(asset_path) = ctx.att_asset_paths.get(&att.id) {
                let rel = encode_md_href(&relative_posix_path(ctx.current_dir, asset_path));
                if att.mime_type.starts_with("image/") {
                    out.push_str(&format!("![{}]({rel})\n\n", att.original_name));
                } else {
                    out.push_str(&format!("- [{}]({rel})\n", att.original_name));
                }
            }
        }
    }

    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn render_block_list(
    blocks: &[&BlockRecord],
    children_by_parent: &HashMap<Option<String>, Vec<&BlockRecord>>,
    ctx: &RenderContext<'_>,
    indent: usize,
    referenced_att_ids: &mut HashSet<String>,
    out: &mut String,
) {
    let mut ordered_counter: u64 = 0;

    for block in blocks {
        if block.block_type == "ordered_list_item" {
            ordered_counter += 1;
        } else {
            ordered_counter = 0;
        }
        render_single_block(
            block,
            children_by_parent,
            ctx,
            indent,
            ordered_counter,
            referenced_att_ids,
            out,
        );
    }
}

fn render_single_block(
    block: &BlockRecord,
    children_by_parent: &HashMap<Option<String>, Vec<&BlockRecord>>,
    ctx: &RenderContext<'_>,
    indent: usize,
    ordered_idx: u64,
    referenced_att_ids: &mut HashSet<String>,
    out: &mut String,
) {
    let props: Value = serde_json::from_str(&block.props_json).unwrap_or(Value::Null);
    let pad = "  ".repeat(indent);
    let children = children_by_parent
        .get(&Some(block.id.clone()))
        .cloned()
        .unwrap_or_default();

    match block.block_type.as_str() {
        "heading" => {
            let level = props
                .get("level")
                .and_then(|v| v.as_u64())
                .unwrap_or(1)
                .clamp(1, 6) as usize;
            let hashes = "#".repeat(level);
            let text = render_inline_content(&block.content_json, &block.plain_text, ctx);
            out.push_str(&format!("{pad}{hashes} {text}\n\n"));
            if !children.is_empty() {
                render_block_list(&children, children_by_parent, ctx, indent, referenced_att_ids, out);
            }
        }
        "bullet_list_item" => {
            let text = render_inline_content(&block.content_json, &block.plain_text, ctx);
            out.push_str(&format!("{pad}- {text}\n"));
            if !children.is_empty() {
                render_block_list(&children, children_by_parent, ctx, indent + 1, referenced_att_ids, out);
            }
            if indent == 0 {
                out.push('\n');
            }
        }
        "ordered_list_item" => {
            let start = props
                .get("start")
                .and_then(|v| v.as_u64())
                .unwrap_or(ordered_idx.max(1));
            let text = render_inline_content(&block.content_json, &block.plain_text, ctx);
            out.push_str(&format!("{pad}{start}. {text}\n"));
            if !children.is_empty() {
                render_block_list(&children, children_by_parent, ctx, indent + 1, referenced_att_ids, out);
            }
            if indent == 0 {
                out.push('\n');
            }
        }
        "todo_item" => {
            let checked = props
                .get("checked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let box_str = if checked { "[x]" } else { "[ ]" };
            let text = render_inline_content(&block.content_json, &block.plain_text, ctx);
            out.push_str(&format!("{pad}- {box_str} {text}\n"));
            if !children.is_empty() {
                render_block_list(&children, children_by_parent, ctx, indent + 1, referenced_att_ids, out);
            }
            if indent == 0 {
                out.push('\n');
            }
        }
        "toggle" => {
            let summary = render_inline_content(&block.content_json, &block.plain_text, ctx);
            out.push_str(&format!("{pad}<details>\n{pad}<summary>{summary}</summary>\n\n"));
            if !children.is_empty() {
                render_block_list(&children, children_by_parent, ctx, indent, referenced_att_ids, out);
            }
            out.push_str(&format!("{pad}</details>\n\n"));
        }
        "quote" => {
            let text = render_inline_content(&block.content_json, &block.plain_text, ctx);
            for line in text.lines() {
                out.push_str(&format!("{pad}> {line}\n"));
            }
            if !children.is_empty() {
                let mut child_buf = String::new();
                render_block_list(&children, children_by_parent, ctx, 0, referenced_att_ids, &mut child_buf);
                for line in child_buf.trim_end().lines() {
                    out.push_str(&format!("{pad}> {line}\n"));
                }
            }
            out.push('\n');
        }
        "callout" => {
            let variant = props
                .get("variant")
                .and_then(|v| v.as_str())
                .unwrap_or("note");
            let alert_tag = match variant.to_ascii_lowercase().as_str() {
                "warning" | "warn" => "WARNING",
                "tip" | "success" => "TIP",
                "important" => "IMPORTANT",
                "caution" | "danger" | "error" => "CAUTION",
                _ => "NOTE",
            };
            let icon = props.get("icon").and_then(|v| v.as_str()).unwrap_or("");
            let text = render_inline_content(&block.content_json, &block.plain_text, ctx);
            out.push_str(&format!("{pad}> [!{alert_tag}]\n"));
            let prefix = if !icon.is_empty() && !text.starts_with(icon) {
                format!("{icon} ")
            } else {
                String::new()
            };
            for (i, line) in text.lines().enumerate() {
                if i == 0 {
                    out.push_str(&format!("{pad}> {prefix}{line}\n"));
                } else {
                    out.push_str(&format!("{pad}> {line}\n"));
                }
            }
            if !children.is_empty() {
                let mut child_buf = String::new();
                render_block_list(&children, children_by_parent, ctx, 0, referenced_att_ids, &mut child_buf);
                for line in child_buf.trim_end().lines() {
                    out.push_str(&format!("{pad}> {line}\n"));
                }
            }
            out.push('\n');
        }
        "divider" => {
            out.push_str(&format!("{pad}---\n\n"));
        }
        "code_block" => {
            let lang = props
                .get("language")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let code = extract_raw_code_text(&block.content_json, &block.plain_text);
            out.push_str(&format!("{pad}```{lang}\n{code}\n{pad}```\n\n"));
        }
        "math_block" => {
            let latex = props
                .get("latex")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| extract_raw_code_text(&block.content_json, &block.plain_text));
            out.push_str(&format!("{pad}$$\n{latex}\n{pad}$$\n\n"));
        }
        "mermaid_block" => {
            let code = props
                .get("code")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| extract_raw_code_text(&block.content_json, &block.plain_text));
            out.push_str(&format!("{pad}```mermaid\n{code}\n{pad}```\n\n"));
        }
        "table" => {
            let gfm = render_table_gfm(&block.content_json, &props, &block.plain_text, ctx);
            for line in gfm.lines() {
                out.push_str(&format!("{pad}{line}\n"));
            }
            out.push('\n');
        }
        "column_list" | "column" => {
            if !children.is_empty() {
                render_block_list(&children, children_by_parent, ctx, indent, referenced_att_ids, out);
            }
        }
        "image" | "audio" | "video" | "pdf" | "file" => {
            let att_id = props
                .get("attachmentId")
                .or_else(|| props.get("attachment_id"))
                .and_then(|v| v.as_str());
            let blob_id = props
                .get("blobId")
                .or_else(|| props.get("blob_id"))
                .and_then(|v| v.as_str());
            let caption = props
                .get("caption")
                .or_else(|| props.get("originalName"))
                .or_else(|| props.get("original_name"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());

            let resolved_path = att_id
                .and_then(|id| ctx.att_asset_paths.get(id))
                .or_else(|| blob_id.and_then(|bid| ctx.att_asset_paths.get(bid)));

            if let Some(id) = att_id {
                referenced_att_ids.insert(id.to_string());
            }
            if let Some(bid) = blob_id {
                referenced_att_ids.insert(bid.to_string());
            }

            let label = caption
                .or_else(|| att_id.and_then(|id| ctx.att_by_id.get(id)).map(|a| a.original_name.as_str()))
                .filter(|s| !s.is_empty())
                .unwrap_or(&block.plain_text);
            let label = if label.is_empty() { "attachment" } else { label };

            if let Some(asset_path) = resolved_path {
                let rel = encode_md_href(&relative_posix_path(ctx.current_dir, asset_path));
                if block.block_type == "image" {
                    out.push_str(&format!("{pad}![{label}]({rel})\n\n"));
                } else {
                    out.push_str(&format!("{pad}[{label}]({rel})\n\n"));
                }
            } else {
                out.push_str(&format!("{pad}[{label}]\n\n"));
            }
        }
        "bookmark" => {
            let url = props.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let title = props
                .get("title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(url);
            if !url.is_empty() {
                out.push_str(&format!("{pad}[{title}]({url})\n\n"));
            }
        }
        "subpage_ref" => {
            if let Some(target_id) = props
                .get("targetPageId")
                .or_else(|| props.get("target_page_id"))
                .and_then(|v| v.as_str())
            {
                let link = format_page_link(target_id, None, ctx);
                out.push_str(&format!("{pad}{link}\n\n"));
            }
        }
        "toc" => {
            out.push_str(&format!("{pad}[[_TOC_]]\n\n"));
        }
        _ => {
            // paragraph, synced_block, and any custom block fallback
            let text = render_inline_content(&block.content_json, &block.plain_text, ctx);
            if !text.is_empty() {
                out.push_str(&format!("{pad}{text}\n\n"));
            }
            if !children.is_empty() {
                render_block_list(&children, children_by_parent, ctx, indent + 1, referenced_att_ids, out);
            }
        }
    }
}

fn format_page_link(
    target_page_id: &str,
    fallback_title: Option<&str>,
    ctx: &RenderContext<'_>,
) -> String {
    let title = ctx
        .node_by_id
        .get(target_page_id)
        .map(|n| n.title.as_str())
        .filter(|s| !s.is_empty())
        .or(fallback_title)
        .unwrap_or("Untitled");

    if ctx.use_wikilinks {
        return format!("[[{title}]]");
    }
    if let Some(target_path) = ctx.page_paths.get(target_page_id) {
        let rel = encode_md_href(&relative_posix_path(ctx.current_dir, target_path));
        format!("[{title}]({rel})")
    } else {
        format!("[[{title}]]")
    }
}

/// Percent-encode characters that break CommonMark link destinations (spaces, parens, angle brackets)
/// while keeping `/` and Unicode filenames readable.
fn encode_md_href(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_inline_content(content_json: &str, fallback_plain: &str, ctx: &RenderContext<'_>) -> String {
    let Ok(val) = serde_json::from_str::<Value>(content_json) else {
        return fallback_plain.to_string();
    };
    let rendered = render_inline_value(&val, ctx);
    if rendered.is_empty() && !fallback_plain.is_empty() {
        fallback_plain.to_string()
    } else {
        rendered
    }
}

fn render_inline_value(val: &Value, ctx: &RenderContext<'_>) -> String {
    match val {
        Value::Array(items) => items.iter().map(|v| render_inline_value(v, ctx)).collect(),
        Value::String(s) => s.clone(),
        Value::Object(map) => {
            let node_type = map.get("type").and_then(|v| v.as_str()).unwrap_or("");
            match node_type {
                "text" => {
                    let raw = map.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    apply_inline_marks(raw, map.get("marks"))
                }
                "hardBreak" | "hard_break" => "\n".to_string(),
                "pageLink" | "page_link" => {
                    let attrs = map.get("attrs").and_then(|v| v.as_object()).unwrap_or(map);
                    let target_id = attrs
                        .get("pageId")
                        .or_else(|| attrs.get("targetPageId"))
                        .or_else(|| attrs.get("page_id"))
                        .or_else(|| attrs.get("target_page_id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let fallback = attrs.get("title").and_then(|v| v.as_str());
                    format_page_link(target_id, fallback, ctx)
                }
                "blockRef" | "block_ref" => {
                    let attrs = map.get("attrs").and_then(|v| v.as_object()).unwrap_or(map);
                    let label = attrs
                        .get("label")
                        .or_else(|| attrs.get("text"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("Block Reference");
                    if let Some(page_id) = attrs
                        .get("pageId")
                        .or_else(|| attrs.get("targetPageId"))
                        .or_else(|| attrs.get("page_id"))
                        .and_then(|v| v.as_str())
                    {
                        format_page_link(page_id, Some(label), ctx)
                    } else {
                        label.to_string()
                    }
                }
                _ => {
                    if let Some(content) = map.get("content") {
                        render_inline_value(content, ctx)
                    } else if let Some(text) = map.get("text").and_then(|v| v.as_str()) {
                        text.to_string()
                    } else {
                        String::new()
                    }
                }
            }
        }
        _ => String::new(),
    }
}

fn apply_inline_marks(text: &str, marks: Option<&Value>) -> String {
    let Some(Value::Array(mark_list)) = marks else {
        return text.to_string();
    };
    let mut out = text.to_string();
    for mark in mark_list {
        let Some(obj) = mark.as_object() else {
            continue;
        };
        let mtype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match mtype {
            "code" => out = format!("`{out}`"),
            "bold" | "strong" => out = format!("**{out}**"),
            "italic" | "em" => out = format!("*{out}*"),
            "strike" | "strikethrough" => out = format!("~~{out}~~"),
            "link" => {
                if let Some(href) = obj
                    .get("attrs")
                    .and_then(|a| a.get("href"))
                    .or_else(|| obj.get("href"))
                    .and_then(|v| v.as_str())
                {
                    out = format!("[{out}]({href})");
                }
            }
            _ => {}
        }
    }
    out
}

fn extract_raw_code_text(content_json: &str, fallback_plain: &str) -> String {
    if !fallback_plain.is_empty() {
        return fallback_plain.to_string();
    }
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(content_json) {
        let mut s = String::new();
        for item in items {
            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                s.push_str(t);
            }
        }
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}

/// Render an enhanced `table` block into a standards-compliant GFM Markdown table.
fn render_table_gfm(
    content_json: &str,
    props: &Value,
    fallback_plain: &str,
    ctx: &RenderContext<'_>,
) -> String {
    let Ok(val) = serde_json::from_str::<Value>(content_json) else {
        return fallback_plain.to_string();
    };

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut alignments: Vec<String> = props
        .get("alignments")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|a| a.as_str().unwrap_or("none").to_string())
                .collect()
        })
        .unwrap_or_default();

    // Shape 1: { "rows": [ { "cells": [...] } | [...] ] }
    if let Some(row_arr) = val.get("rows").and_then(|v| v.as_array()) {
        for row_val in row_arr {
            let cells_val = row_val
                .get("cells")
                .and_then(|v| v.as_array())
                .or_else(|| row_val.as_array());
            if let Some(cells) = cells_val {
                let mut row_texts = Vec::with_capacity(cells.len());
                for (col_idx, cell) in cells.iter().enumerate() {
                    if alignments.len() <= col_idx {
                        if let Some(al) = cell
                            .get("align")
                            .or_else(|| cell.get("attrs").and_then(|a| a.get("align")))
                            .and_then(|v| v.as_str())
                        {
                            alignments.resize(col_idx + 1, "none".to_string());
                            alignments[col_idx] = al.to_string();
                        }
                    }
                    row_texts.push(render_table_cell(cell, ctx));
                }
                rows.push(row_texts);
            }
        }
    } else if let Some(arr) = val.as_array() {
        // Shape 2: ProseMirror [ { "type": "tableRow", "content": [...] } ] or Vec<Vec<String>>
        for item in arr {
            if let Some(cells) = item.get("content").and_then(|v| v.as_array()) {
                let mut row_texts = Vec::with_capacity(cells.len());
                for (col_idx, cell) in cells.iter().enumerate() {
                    if alignments.len() <= col_idx {
                        if let Some(al) = cell
                            .get("attrs")
                            .and_then(|a| a.get("align").or_else(|| a.get("textAlign")))
                            .and_then(|v| v.as_str())
                        {
                            alignments.resize(col_idx + 1, "none".to_string());
                            alignments[col_idx] = al.to_string();
                        }
                    }
                    row_texts.push(render_table_cell(cell, ctx));
                }
                rows.push(row_texts);
            } else if let Some(cells) = item.as_array() {
                rows.push(cells.iter().map(|c| render_table_cell(c, ctx)).collect());
            }
        }
    }

    if rows.is_empty() {
        return fallback_plain.to_string();
    }

    let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if col_count == 0 {
        return fallback_plain.to_string();
    }

    // Pad ragged rows
    for row in &mut rows {
        row.resize(col_count, String::new());
    }

    let has_header = props
        .get("hasHeaderRow")
        .or_else(|| props.get("has_header_row"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mut out = String::new();
    let header_row = if has_header {
        rows[0].clone()
    } else {
        (1..=col_count).map(|i| format!("Col {i}")).collect()
    };
    let data_rows = if has_header { &rows[1..] } else { &rows[..] };

    out.push_str("| ");
    out.push_str(&header_row.join(" | "));
    out.push_str(" |\n| ");

    let sep_cells: Vec<&str> = (0..col_count)
        .map(|i| match alignments.get(i).map(|s| s.as_str()) {
            Some("left") => ":---",
            Some("center") => ":---:",
            Some("right") => "---:",
            _ => "---",
        })
        .collect();
    out.push_str(&sep_cells.join(" | "));
    out.push_str(" |");

    for row in data_rows {
        out.push_str("\n| ");
        out.push_str(&row.join(" | "));
        out.push_str(" |");
    }

    out
}

fn render_table_cell(cell: &Value, ctx: &RenderContext<'_>) -> String {
    let raw = match cell {
        Value::String(s) => s.clone(),
        Value::Object(map) => {
            if let Some(content) = map.get("content") {
                let s = render_inline_value(content, ctx);
                if !s.is_empty() {
                    s
                } else {
                    map.get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string()
                }
            } else {
                map.get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            }
        }
        _ => String::new(),
    };
    escape_gfm_cell(&raw)
}

fn escape_gfm_cell(raw: &str) -> String {
    raw.replace('|', "\\|")
        .replace("\r\n", "<br>")
        .replace('\n', "<br>")
}
