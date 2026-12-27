//! Shared Markdown & CSV -> CloudNotes [`BlockMutation`] parser for `import_markdown_folder`
//! and `import_notion_zip`.

use std::path::Path;

use cn_core::{new_id, AppError, AppResult, BlockMutation, HlcClock};
use cn_storage::{key_between, BlobCipher, VaultDb};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde_json::{json, Value};

use crate::util::{block_type_for_mime, decode_md_link_target};

/// Resolved binary asset loaded either from local filesystem or directly from an in-memory ZIP.
pub struct ResolvedAsset {
    pub original_name: String,
    pub mime_type: Option<String>,
    pub bytes: Vec<u8>,
}

/// Callback interface allowing the Markdown parser to resolve relative assets, CSV tables,
/// and cross-page links (`[Title](./other.md)` / `[[Title]]`) without disk temp files.
pub trait ImportContext {
    /// Resolve an image or attachment link target relative to the current Markdown file.
    fn resolve_asset(&mut self, raw_target: &str) -> Option<ResolvedAsset>;

    /// Resolve a linked `.csv` file (used by Notion exports) into raw CSV bytes.
    fn resolve_csv(&mut self, raw_target: &str) -> Option<Vec<u8>>;

    /// Resolve a relative `.md` link target into `(target_page_id, target_title)`.
    fn resolve_page_link(&self, raw_target: &str) -> Option<(String, String)>;

    /// Resolve a `[[Title]]` wikilink into `(target_page_id, target_title)`.
    fn resolve_wikilink(&self, title: &str) -> Option<(String, String)>;
}

/// Output from parsing one Markdown document into encrypted blocks & attachments.
pub struct ParsedMarkdownPage {
    pub mutations: Vec<BlockMutation>,
    pub attachments_imported: u32,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
struct InlineRun {
    node: Value,
    plain: String,
}

#[derive(Debug, Clone)]
enum ActiveMark {
    Bold,
    Italic,
    Strike,
    Link(String),
}

struct OrderKeyGen {
    device_id: String,
    last: Option<String>,
}

impl OrderKeyGen {
    fn new(device_id: &str) -> Self {
        Self {
            device_id: device_id.to_string(),
            last: None,
        }
    }

    fn next(&mut self) -> String {
        let k = key_between(self.last.as_deref(), None, &self.device_id);
        self.last = Some(k.clone());
        k
    }
}

/// Parse a CSV byte slice into an enhanced CloudNotes `table` [`BlockMutation`].
pub fn csv_bytes_to_table_mutation(
    csv_bytes: &[u8],
    order_key: String,
) -> AppResult<Option<BlockMutation>> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(csv_bytes);

    let mut rows: Vec<Vec<String>> = Vec::new();
    for rec in reader.records() {
        let record = rec.map_err(|e| AppError::InvalidInput(format!("CSV parse error: {e}")))?;
        let row: Vec<String> = record.iter().map(|s| s.trim().to_string()).collect();
        if row.iter().any(|c| !c.is_empty()) {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        return Ok(None);
    }

    let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    for r in &mut rows {
        r.resize(col_count, String::new());
    }

    let json_rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            let cells: Vec<Value> = row
                .iter()
                .map(|cell| {
                    json!({
                        "text": cell,
                        "content": [{ "type": "text", "text": cell }]
                    })
                })
                .collect();
            json!({ "cells": cells })
        })
        .collect();

    let plain_text = rows
        .iter()
        .map(|r| r.join(" "))
        .collect::<Vec<_>>()
        .join("\n");

    let props_json = json!({
        "hasHeaderRow": true,
        "hasHeaderCol": false,
        "alignments": vec!["left"; col_count],
    })
    .to_string();
    let content_json = json!({ "rows": json_rows }).to_string();

    Ok(Some(BlockMutation::UpsertBlock {
        id: new_id(),
        parent_id: None,
        order_key,
        block_type: "table".to_string(),
        props_json,
        content_json,
        plain_text,
    }))
}

/// Parse Markdown text into CloudNotes [`BlockMutation`]s, ingesting any referenced local
/// images/attachments into the encrypted `.cnblob` pool via `db.ingest_attachment`.
#[allow(clippy::too_many_arguments)]
pub fn parse_markdown_to_blocks(
    markdown: &str,
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    page_id: &str,
    hlc_clock: &HlcClock,
    ctx: &mut dyn ImportContext,
) -> AppResult<ParsedMarkdownPage> {
    let mut mutations: Vec<BlockMutation> = Vec::new();
    let mut attachments_imported: u32 = 0;
    let mut warnings: Vec<String> = Vec::new();
    let mut order_gen = OrderKeyGen::new(hlc_clock.device_id());

    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_STRIKETHROUGH);

    // CommonMark can emit each bracket as a separate Text event. Merge text
    // only within the same formatting context, never across code or links.
    let events: Vec<Event<'_>> = pulldown_cmark::utils::TextMergeStream::new(
        Parser::new_ext(markdown, options)
    ).collect();
    let mut i = 0;

    while i < events.len() {
        match &events[i] {
            Event::Start(Tag::Heading { level, .. }) => {
                let lvl = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    _ => 3,
                };
                i += 1;
                let (runs, next_i) = collect_inline_until(
                    &events,
                    i,
                    |e| matches!(e, Event::End(TagEnd::Heading(_))),
                    ctx,
                );
                i = next_i;
                let (content_json, plain_text) = finalize_inline_runs(&runs);
                mutations.push(BlockMutation::UpsertBlock {
                    id: new_id(),
                    parent_id: None,
                    order_key: order_gen.next(),
                    block_type: "heading".to_string(),
                    props_json: json!({ "level": lvl }).to_string(),
                    content_json,
                    plain_text,
                });
            }

            Event::Start(Tag::Paragraph) => {
                i += 1;
                let end_idx = find_matching_end(&events, i, |e| {
                    matches!(e, Event::End(TagEnd::Paragraph))
                });
                let slice = &events[i..end_idx];
                i = (end_idx + 1).min(events.len());

                // Check for display math `$$ ... $$`
                if let Some(latex) = try_extract_display_math(slice) {
                    mutations.push(BlockMutation::UpsertBlock {
                        id: new_id(),
                        parent_id: None,
                        order_key: order_gen.next(),
                        block_type: "math_block".to_string(),
                        props_json: json!({ "latex": latex }).to_string(),
                        content_json: json!([{ "type": "text", "text": latex }]).to_string(),
                        plain_text: latex,
                    });
                    continue;
                }

                // Check if paragraph consists of standalone image / local attachment / CSV link
                if let Some(handled) = try_handle_standalone_media_or_csv(
                    slice,
                    db,
                    workspace_dir,
                    cipher,
                    page_id,
                    hlc_clock,
                    ctx,
                    &mut order_gen,
                    &mut mutations,
                    &mut attachments_imported,
                    &mut warnings,
                )? {
                    if handled {
                        continue;
                    }
                }

                // Standard paragraph (also extracting any embedded images as separate image blocks)
                let parsed_para = collect_paragraph_inlines_and_embeds(slice, ctx);

                if !parsed_para.runs.is_empty() {
                    let (content_json, plain_text) = finalize_inline_runs(&parsed_para.runs);
                    if !plain_text.trim().is_empty() {
                        mutations.push(BlockMutation::UpsertBlock {
                            id: new_id(),
                            parent_id: None,
                            order_key: order_gen.next(),
                            block_type: "paragraph".to_string(),
                            props_json: "{}".to_string(),
                            content_json,
                            plain_text,
                        });
                    }
                }

                for (alt, dest) in parsed_para.embedded_images {
                    ingest_media_block(
                        &alt,
                        &dest,
                        true,
                        db,
                        workspace_dir,
                        cipher,
                        page_id,
                        hlc_clock,
                        ctx,
                        &mut order_gen,
                        &mut mutations,
                        &mut attachments_imported,
                        &mut warnings,
                    )?;
                }
                for csv_bytes in parsed_para.embedded_csvs {
                    if let Some(tbl) = csv_bytes_to_table_mutation(&csv_bytes, order_gen.next())? {
                        mutations.push(tbl);
                    }
                }
            }

            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                i += 1;
                let mut code = String::new();
                while i < events.len() {
                    match &events[i] {
                        Event::End(TagEnd::CodeBlock) => {
                            i += 1;
                            break;
                        }
                        Event::Text(t) | Event::Code(t) => {
                            code.push_str(t);
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
                let code_trimmed = code.trim_end_matches('\n').to_string();
                let lang_lc = lang.to_ascii_lowercase();
                if lang_lc == "mermaid" {
                    mutations.push(BlockMutation::UpsertBlock {
                        id: new_id(),
                        parent_id: None,
                        order_key: order_gen.next(),
                        block_type: "mermaid_block".to_string(),
                        props_json: json!({ "code": code_trimmed, "viewMode": "preview" }).to_string(),
                        content_json: json!([{ "type": "text", "text": code_trimmed }]).to_string(),
                        plain_text: code_trimmed,
                    });
                } else if lang_lc == "math" || lang_lc == "latex" {
                    mutations.push(BlockMutation::UpsertBlock {
                        id: new_id(),
                        parent_id: None,
                        order_key: order_gen.next(),
                        block_type: "math_block".to_string(),
                        props_json: json!({ "latex": code_trimmed }).to_string(),
                        content_json: json!([{ "type": "text", "text": code_trimmed }]).to_string(),
                        plain_text: code_trimmed,
                    });
                } else {
                    mutations.push(BlockMutation::UpsertBlock {
                        id: new_id(),
                        parent_id: None,
                        order_key: order_gen.next(),
                        block_type: "code_block".to_string(),
                        props_json: json!({ "language": lang }).to_string(),
                        content_json: json!([{ "type": "text", "text": code_trimmed }]).to_string(),
                        plain_text: code_trimmed,
                    });
                }
            }

            Event::Start(Tag::BlockQuote(_)) => {
                i += 1;
                let mut depth = 1usize;
                let start = i;
                while i < events.len() && depth > 0 {
                    match &events[i] {
                        Event::Start(Tag::BlockQuote(_)) => depth += 1,
                        Event::End(TagEnd::BlockQuote(_)) => depth -= 1,
                        _ => {}
                    }
                    if depth > 0 {
                        i += 1;
                    }
                }
                let inner = &events[start..i];
                if i < events.len() {
                    i += 1;
                }

                let runs = collect_inlines_from_slice(inner, ctx);
                let (content_json, plain_text) = finalize_inline_runs(&runs);
                let trimmed = plain_text.trim();
                if let Some((variant, icon, body)) = parse_callout_prefix(trimmed) {
                    mutations.push(BlockMutation::UpsertBlock {
                        id: new_id(),
                        parent_id: None,
                        order_key: order_gen.next(),
                        block_type: "callout".to_string(),
                        props_json: json!({ "variant": variant, "icon": icon }).to_string(),
                        content_json: json!([{ "type": "text", "text": body }]).to_string(),
                        plain_text: body,
                    });
                } else {
                    mutations.push(BlockMutation::UpsertBlock {
                        id: new_id(),
                        parent_id: None,
                        order_key: order_gen.next(),
                        block_type: "quote".to_string(),
                        props_json: "{}".to_string(),
                        content_json,
                        plain_text,
                    });
                }
            }

            Event::Start(Tag::List(first_num)) => {
                let ordered_start = *first_num;
                i += 1;
                i = parse_list_events(
                    &events,
                    i,
                    ordered_start,
                    None,
                    &mut order_gen,
                    ctx,
                    &mut mutations,
                );
            }

            Event::Start(Tag::Table(aligns)) => {
                let alignments: Vec<String> = aligns
                    .iter()
                    .map(|a| match a {
                        Alignment::Left => "left",
                        Alignment::Center => "center",
                        Alignment::Right => "right",
                        Alignment::None => "none",
                    }
                    .to_string())
                    .collect();
                i += 1;
                let (tbl_mutation, next_i) =
                    parse_gfm_table(&events, i, alignments, order_gen.next(), ctx);
                i = next_i;
                if let Some(m) = tbl_mutation {
                    mutations.push(m);
                }
            }

            Event::Rule => {
                mutations.push(BlockMutation::UpsertBlock {
                    id: new_id(),
                    parent_id: None,
                    order_key: order_gen.next(),
                    block_type: "divider".to_string(),
                    props_json: "{}".to_string(),
                    content_json: "[]".to_string(),
                    plain_text: String::new(),
                });
                i += 1;
            }

            _ => {
                i += 1;
            }
        }
    }

    Ok(ParsedMarkdownPage {
        mutations,
        attachments_imported,
        warnings,
    })
}

fn parse_list_events(
    events: &[Event<'_>],
    mut i: usize,
    ordered_start: Option<u64>,
    parent_block_id: Option<&str>,
    top_order_gen: &mut OrderKeyGen,
    ctx: &mut dyn ImportContext,
    mutations: &mut Vec<BlockMutation>,
) -> usize {
    let mut item_num = ordered_start.unwrap_or(1);
    let mut child_order = OrderKeyGen::new(&top_order_gen.device_id);

    while i < events.len() {
        match &events[i] {
            Event::End(TagEnd::List(_)) => {
                i += 1;
                break;
            }
            Event::Start(Tag::Item) => {
                i += 1;
                let mut task_checked: Option<bool> = None;
                let mut runs: Vec<InlineRun> = Vec::new();
                let mut marks: Vec<ActiveMark> = Vec::new();
                let item_id = new_id();
                let mut item_emitted = false;

                while i < events.len() {
                    match &events[i] {
                        Event::End(TagEnd::Item) => {
                            i += 1;
                            break;
                        }
                        Event::TaskListMarker(checked) => {
                            task_checked = Some(*checked);
                            i += 1;
                        }
                        Event::Start(Tag::List(nested_start)) => {
                            if !item_emitted {
                                let ok = if parent_block_id.is_none() {
                                    top_order_gen.next()
                                } else {
                                    child_order.next()
                                };
                                emit_list_item(
                                    &item_id,
                                    parent_block_id,
                                    ok,
                                    ordered_start.is_some(),
                                    item_num,
                                    task_checked,
                                    &runs,
                                    mutations,
                                );
                                item_emitted = true;
                            }
                            let ns = *nested_start;
                            i += 1;
                            i = parse_list_events(
                                events,
                                i,
                                ns,
                                Some(&item_id),
                                top_order_gen,
                                ctx,
                                mutations,
                            );
                        }
                        ev => {
                            push_inline_event(ev, &mut marks, &mut runs, ctx);
                            i += 1;
                        }
                    }
                }

                if !item_emitted {
                    let ok = if parent_block_id.is_none() {
                        top_order_gen.next()
                    } else {
                        child_order.next()
                    };
                    emit_list_item(
                        &item_id,
                        parent_block_id,
                        ok,
                        ordered_start.is_some(),
                        item_num,
                        task_checked,
                        &runs,
                        mutations,
                    );
                }
                item_num += 1;
            }
            _ => i += 1,
        }
    }

    i
}

#[allow(clippy::too_many_arguments)]
fn emit_list_item(
    id: &str,
    parent_id: Option<&str>,
    order_key: String,
    is_ordered: bool,
    item_num: u64,
    task_checked: Option<bool>,
    runs: &[InlineRun],
    mutations: &mut Vec<BlockMutation>,
) {
    let (content_json, plain_text) = finalize_inline_runs(runs);
    let (block_type, props_json) = if let Some(checked) = task_checked {
        ("todo_item", json!({ "checked": checked }).to_string())
    } else if is_ordered {
        ("ordered_list_item", json!({ "start": item_num }).to_string())
    } else {
        ("bullet_list_item", "{}".to_string())
    };
    mutations.push(BlockMutation::UpsertBlock {
        id: id.to_string(),
        parent_id: parent_id.map(|s| s.to_string()),
        order_key,
        block_type: block_type.to_string(),
        props_json,
        content_json,
        plain_text,
    });
}

fn parse_gfm_table(
    events: &[Event<'_>],
    mut i: usize,
    alignments: Vec<String>,
    order_key: String,
    ctx: &mut dyn ImportContext,
) -> (Option<BlockMutation>, usize) {
    let mut rows: Vec<Vec<(Value, String)>> = Vec::new();
    let mut current_row: Vec<(Value, String)> = Vec::new();
    let mut in_cell = false;
    let mut cell_runs: Vec<InlineRun> = Vec::new();
    let mut cell_marks: Vec<ActiveMark> = Vec::new();

    while i < events.len() {
        match &events[i] {
            Event::End(TagEnd::Table) => {
                i += 1;
                break;
            }
            Event::Start(Tag::TableHead) | Event::Start(Tag::TableRow) => {
                current_row.clear();
                i += 1;
            }
            Event::End(TagEnd::TableHead) | Event::End(TagEnd::TableRow) => {
                if !current_row.is_empty() {
                    rows.push(std::mem::take(&mut current_row));
                }
                i += 1;
            }
            Event::Start(Tag::TableCell) => {
                in_cell = true;
                cell_runs.clear();
                cell_marks.clear();
                i += 1;
            }
            Event::End(TagEnd::TableCell) => {
                in_cell = false;
                let nodes: Vec<Value> = cell_runs.iter().map(|r| r.node.clone()).collect();
                let plain: String = cell_runs.iter().map(|r| r.plain.as_str()).collect();
                current_row.push((Value::Array(nodes), plain));
                i += 1;
            }
            ev if in_cell => {
                push_inline_event(ev, &mut cell_marks, &mut cell_runs, ctx);
                i += 1;
            }
            _ => i += 1,
        }
    }

    if rows.is_empty() {
        return (None, i);
    }

    let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut norm_aligns = alignments;
    norm_aligns.resize(col_count, "none".to_string());

    let mut plain_lines = Vec::with_capacity(rows.len());
    let json_rows: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            let mut row_plains = Vec::with_capacity(row.len());
            let cells: Vec<Value> = row
                .into_iter()
                .enumerate()
                .map(|(col_idx, (content_arr, plain))| {
                    row_plains.push(plain.clone());
                    let align = norm_aligns
                        .get(col_idx)
                        .cloned()
                        .unwrap_or_else(|| "none".into());
                    json!({
                        "text": plain,
                        "align": align,
                        "content": content_arr
                    })
                })
                .collect();
            plain_lines.push(row_plains.join(" "));
            json!({ "cells": cells })
        })
        .collect();

    let props_json = json!({
        "hasHeaderRow": true,
        "hasHeaderCol": false,
        "alignments": norm_aligns,
    })
    .to_string();
    let content_json = json!({ "rows": json_rows }).to_string();

    (
        Some(BlockMutation::UpsertBlock {
            id: new_id(),
            parent_id: None,
            order_key,
            block_type: "table".to_string(),
            props_json,
            content_json,
            plain_text: plain_lines.join("\n"),
        }),
        i,
    )
}

fn find_matching_end<F>(events: &[Event<'_>], mut i: usize, is_end: F) -> usize
where
    F: Fn(&Event<'_>) -> bool,
{
    while i < events.len() {
        if is_end(&events[i]) {
            return i;
        }
        i += 1;
    }
    events.len()
}

fn try_extract_display_math(slice: &[Event<'_>]) -> Option<String> {
    let mut text = String::new();
    for ev in slice {
        match ev {
            Event::Text(t) => text.push_str(t),
            Event::SoftBreak | Event::HardBreak => text.push('\n'),
            _ => return None,
        }
    }
    let trimmed = text.trim();
    if trimmed.len() >= 4 && trimmed.starts_with("$$") && trimmed.ends_with("$$") {
        let inner = trimmed[2..trimmed.len() - 2].trim();
        if !inner.is_empty() {
            return Some(inner.to_string());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn try_handle_standalone_media_or_csv(
    slice: &[Event<'_>],
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    page_id: &str,
    hlc_clock: &HlcClock,
    ctx: &mut dyn ImportContext,
    order_gen: &mut OrderKeyGen,
    mutations: &mut Vec<BlockMutation>,
    attachments_imported: &mut u32,
    warnings: &mut Vec<String>,
) -> AppResult<Option<bool>> {
    // Pattern 1: Standalone image `![alt](dest)`
    if let Some(Event::Start(Tag::Image { dest_url, .. })) = slice.first() {
        if matches!(slice.last(), Some(Event::End(TagEnd::Image))) {
            let mut alt = String::new();
            for ev in &slice[1..slice.len() - 1] {
                if let Event::Text(t) | Event::Code(t) = ev {
                    alt.push_str(t);
                }
            }
            ingest_media_block(
                &alt,
                dest_url,
                true,
                db,
                workspace_dir,
                cipher,
                page_id,
                hlc_clock,
                ctx,
                order_gen,
                mutations,
                attachments_imported,
                warnings,
            )?;
            return Ok(Some(true));
        }
    }

    // Pattern 2: Standalone link to local `.csv` or local binary attachment `[label](dest)`
    if let Some(Event::Start(Tag::Link { dest_url, .. })) = slice.first() {
        if matches!(slice.last(), Some(Event::End(TagEnd::Link))) {
            let decoded = decode_md_link_target(dest_url);
            let lc = decoded.to_ascii_lowercase();
            if lc.ends_with(".csv") {
                if let Some(csv_bytes) = ctx.resolve_csv(dest_url) {
                    if let Some(tbl) = csv_bytes_to_table_mutation(&csv_bytes, order_gen.next())? {
                        mutations.push(tbl);
                        return Ok(Some(true));
                    }
                }
            }
            // Local non-.md attachment file (PDF, image, audio, video, etc.)
            if !lc.ends_with(".md")
                && !lc.starts_with("http://")
                && !lc.starts_with("https://")
                && ctx.resolve_page_link(dest_url).is_none()
            {
                let mut label = String::new();
                for ev in &slice[1..slice.len() - 1] {
                    if let Event::Text(t) | Event::Code(t) = ev {
                        label.push_str(t);
                    }
                }
                if ingest_media_block(
                    &label,
                    dest_url,
                    false,
                    db,
                    workspace_dir,
                    cipher,
                    page_id,
                    hlc_clock,
                    ctx,
                    order_gen,
                    mutations,
                    attachments_imported,
                    warnings,
                )? {
                    return Ok(Some(true));
                }
            }
        }
    }

    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn ingest_media_block(
    label: &str,
    dest_url: &str,
    prefer_image: bool,
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    page_id: &str,
    hlc_clock: &HlcClock,
    ctx: &mut dyn ImportContext,
    order_gen: &mut OrderKeyGen,
    mutations: &mut Vec<BlockMutation>,
    attachments_imported: &mut u32,
    warnings: &mut Vec<String>,
) -> AppResult<bool> {
    let Some(asset) = ctx.resolve_asset(dest_url) else {
        if prefer_image {
            warnings.push(format!("missing image asset referenced: '{dest_url}'"));
        }
        return Ok(false);
    };

    let block_id = new_id();
    let att = db.ingest_attachment(
        workspace_dir,
        cipher,
        page_id,
        Some(&block_id),
        &asset.original_name,
        asset.mime_type.as_deref(),
        &asset.bytes,
        hlc_clock,
    )?;
    *attachments_imported += 1;

    let btype = if prefer_image && att.mime_type.starts_with("image/") {
        "image"
    } else {
        block_type_for_mime(&att.mime_type)
    };
    let caption = if label.trim().is_empty() {
        att.original_name.clone()
    } else {
        label.trim().to_string()
    };

    let props_json = json!({
        "attachmentId": att.id,
        "blobId": att.blob_id,
        "blobUri": att.blob_uri,
        "thumbBlobId": att.thumb_blob_id,
        "originalName": att.original_name,
        "mimeType": att.mime_type,
        "caption": caption,
    })
    .to_string();

    mutations.push(BlockMutation::UpsertBlock {
        id: block_id,
        parent_id: None,
        order_key: order_gen.next(),
        block_type: btype.to_string(),
        props_json,
        content_json: json!([{ "type": "text", "text": caption }]).to_string(),
        plain_text: caption,
    });
    Ok(true)
}

fn collect_inline_until<F>(
    events: &[Event<'_>],
    mut i: usize,
    is_end: F,
    ctx: &dyn ImportContext,
) -> (Vec<InlineRun>, usize)
where
    F: Fn(&Event<'_>) -> bool,
{
    let mut runs = Vec::new();
    let mut marks = Vec::new();
    while i < events.len() {
        if is_end(&events[i]) {
            i += 1;
            break;
        }
        push_inline_event(&events[i], &mut marks, &mut runs, ctx);
        i += 1;
    }
    (runs, i)
}

fn collect_inlines_from_slice(slice: &[Event<'_>], ctx: &dyn ImportContext) -> Vec<InlineRun> {
    let mut runs = Vec::new();
    let mut marks = Vec::new();
    for ev in slice {
        push_inline_event(ev, &mut marks, &mut runs, ctx);
    }
    runs
}

struct ParagraphInlinesAndEmbeds {
    runs: Vec<InlineRun>,
    embedded_images: Vec<(String, String)>,
    embedded_csvs: Vec<Vec<u8>>,
}

fn collect_paragraph_inlines_and_embeds(
    slice: &[Event<'_>],
    ctx: &mut dyn ImportContext,
) -> ParagraphInlinesAndEmbeds {
    let mut runs = Vec::new();
    let mut marks = Vec::new();
    let mut images: Vec<(String, String)> = Vec::new();
    let mut csvs: Vec<Vec<u8>> = Vec::new();

    let mut i = 0;
    while i < slice.len() {
        match &slice[i] {
            Event::Text(text) if text.contains("![[") => {
                let mut remaining = text.as_ref();
                while let Some((prefix, rest)) = remaining.split_once("![[") {
                    let Some((inner, tail)) = rest.split_once("]]") else { break };
                    push_text_with_wikilinks(prefix, &marks, &mut runs, ctx);
                    let (path, label) = inner.split_once('|').unwrap_or((inner, ""));
                    if ctx.resolve_wikilink(path).is_some() || !path.contains('.') {
                        push_text_with_wikilinks(&format!("[[{inner}]]"), &marks, &mut runs, ctx);
                    } else {
                        images.push((label.to_owned(), path.trim().to_owned()));
                    }
                    remaining = tail;
                }
                push_text_with_wikilinks(remaining, &marks, &mut runs, ctx);
                i += 1;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                let dest = dest_url.to_string();
                let mut alt = String::new();
                i += 1;
                while i < slice.len() {
                    match &slice[i] {
                        Event::End(TagEnd::Image) => {
                            i += 1;
                            break;
                        }
                        Event::Text(t) | Event::Code(t) => {
                            alt.push_str(t);
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
                images.push((alt, dest));
            }
            Event::Start(Tag::Link { dest_url, .. })
                if decode_md_link_target(dest_url)
                    .to_ascii_lowercase()
                    .ends_with(".csv") =>
            {
                if let Some(bytes) = ctx.resolve_csv(dest_url) {
                    csvs.push(bytes);
                    i += 1;
                    while i < slice.len() {
                        if matches!(slice[i], Event::End(TagEnd::Link)) {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                push_inline_event(&slice[i], &mut marks, &mut runs, ctx);
                i += 1;
            }
            ev => {
                push_inline_event(ev, &mut marks, &mut runs, ctx);
                i += 1;
            }
        }
    }

    ParagraphInlinesAndEmbeds {
        runs,
        embedded_images: images,
        embedded_csvs: csvs,
    }
}

fn push_inline_event(
    ev: &Event<'_>,
    marks: &mut Vec<ActiveMark>,
    runs: &mut Vec<InlineRun>,
    ctx: &dyn ImportContext,
) {
    match ev {
        Event::Start(Tag::Strong) => marks.push(ActiveMark::Bold),
        Event::End(TagEnd::Strong) => {
            if let Some(pos) = marks.iter().rposition(|m| matches!(m, ActiveMark::Bold)) {
                marks.remove(pos);
            }
        }
        Event::Start(Tag::Emphasis) => marks.push(ActiveMark::Italic),
        Event::End(TagEnd::Emphasis) => {
            if let Some(pos) = marks.iter().rposition(|m| matches!(m, ActiveMark::Italic)) {
                marks.remove(pos);
            }
        }
        Event::Start(Tag::Strikethrough) => marks.push(ActiveMark::Strike),
        Event::End(TagEnd::Strikethrough) => {
            if let Some(pos) = marks.iter().rposition(|m| matches!(m, ActiveMark::Strike)) {
                marks.remove(pos);
            }
        }
        Event::Start(Tag::Link { dest_url, .. }) => {
            marks.push(ActiveMark::Link(dest_url.to_string()));
        }
        Event::End(TagEnd::Link) => {
            if let Some(pos) = marks
                .iter()
                .rposition(|m| matches!(m, ActiveMark::Link(_)))
            {
                marks.remove(pos);
            }
        }
        Event::Code(code) => {
            let mut m = marks_to_json(marks);
            m.push(json!({ "type": "code" }));
            runs.push(InlineRun {
                node: json!({ "type": "text", "text": code.as_ref(), "marks": m }),
                plain: code.to_string(),
            });
        }
        Event::Text(text) => {
            // If currently inside a link pointing to another imported page, emit a `pageLink` node!
            if let Some(ActiveMark::Link(href)) = marks
                .iter()
                .rev()
                .find(|m| matches!(m, ActiveMark::Link(_)))
            {
                if let Some((target_id, target_title)) = ctx.resolve_page_link(href) {
                    let display = if text.trim().is_empty() {
                        target_title
                    } else {
                        text.to_string()
                    };
                    runs.push(InlineRun {
                        node: json!({
                            "type": "pageLink",
                            "attrs": { "pageId": target_id, "title": display }
                        }),
                        plain: display,
                    });
                    return;
                }
            }

            // Expand any `[[Wikilink]]` syntax within plain text
            push_text_with_wikilinks(text, marks, runs, ctx);
        }
        Event::SoftBreak => {
            runs.push(InlineRun {
                node: json!({ "type": "text", "text": "\n" }),
                plain: "\n".to_string(),
            });
        }
        Event::HardBreak => {
            runs.push(InlineRun {
                node: json!({ "type": "hardBreak" }),
                plain: "\n".to_string(),
            });
        }
        _ => {}
    }
}

fn push_text_with_wikilinks(
    mut remaining: &str,
    marks: &[ActiveMark],
    runs: &mut Vec<InlineRun>,
    ctx: &dyn ImportContext,
) {
    while let Some(open) = remaining.find("[[") {
        let before = &remaining[..open];
        if !before.is_empty() {
            push_plain_text_run(before, marks, runs);
        }
        let after_open = &remaining[open + 2..];
        if let Some(close) = after_open.find("]]") {
            let inner = &after_open[..close];
            let target_key = inner.split('|').next().unwrap_or(inner).trim();
            let display = inner
                .split_once('|')
                .map(|(_, alias)| alias.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(target_key);
            if let Some((target_id, target_title)) = ctx.resolve_wikilink(target_key) {
                let label = if display.is_empty() {
                    target_title
                } else {
                    display.to_string()
                };
                runs.push(InlineRun {
                    node: json!({
                        "type": "pageLink",
                        "attrs": { "pageId": target_id, "title": label }
                    }),
                    plain: label,
                });
            } else {
                push_plain_text_run(&format!("[[{inner}]]"), marks, runs);
            }
            remaining = &after_open[close + 2..];
        } else {
            push_plain_text_run(&remaining[open..], marks, runs);
            return;
        }
    }
    if !remaining.is_empty() {
        push_plain_text_run(remaining, marks, runs);
    }
}

fn push_plain_text_run(text: &str, marks: &[ActiveMark], runs: &mut Vec<InlineRun>) {
    let m = marks_to_json(marks);
    let node = if m.is_empty() {
        json!({ "type": "text", "text": text })
    } else {
        json!({ "type": "text", "text": text, "marks": m })
    };
    runs.push(InlineRun {
        node,
        plain: text.to_string(),
    });
}

fn marks_to_json(marks: &[ActiveMark]) -> Vec<Value> {
    marks
        .iter()
        .map(|m| match m {
            ActiveMark::Bold => json!({ "type": "bold" }),
            ActiveMark::Italic => json!({ "type": "italic" }),
            ActiveMark::Strike => json!({ "type": "strike" }),
            ActiveMark::Link(href) => json!({ "type": "link", "attrs": { "href": href } }),
        })
        .collect()
}

fn finalize_inline_runs(runs: &[InlineRun]) -> (String, String) {
    let nodes: Vec<Value> = runs.iter().map(|r| r.node.clone()).collect();
    let plain: String = runs.iter().map(|r| r.plain.as_str()).collect();
    let json = serde_json::to_string(&nodes).unwrap_or_else(|_| "[]".to_string());
    (json, plain)
}

fn parse_callout_prefix(text: &str) -> Option<(&'static str, &'static str, String)> {
    let tags = [
        ("[!NOTE]", "note", "ℹ️"),
        ("[!TIP]", "tip", "💡"),
        ("[!IMPORTANT]", "important", "❗"),
        ("[!WARNING]", "warning", "⚠️"),
        ("[!CAUTION]", "caution", "🚨"),
    ];
    for (tag, variant, icon) in tags {
        if let Some(rest) = text.strip_prefix(tag) {
            return Some((variant, icon, rest.trim().to_string()));
        }
    }
    None
}
