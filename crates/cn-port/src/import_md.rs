//! Recursive Markdown folder encrypted importer (`import_markdown_folder`).
//!
//! - Walks `input.source_path` recursively
//! - Reconstructs folder & page hierarchy (pairing `<Name>.md` with `<Name>/` child dirs)
//! - Two-pass import so relative `.md` links and `[[Title]]` wikilinks resolve to live `pageLink`s
//! - Converts GFM tables back into enhanced `table` blocks
//! - Encrypts all referenced local images & file assets into `.cnblob` via `VaultDb::ingest_attachment`

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use cn_core::{
    AppError, AppResult, CreatePageInput, HlcClock, ImportInput, ImportResult, NodeType,
};
use cn_storage::{BlobCipher, VaultDb};
use walkdir::WalkDir;

use crate::md_parser::{parse_markdown_to_blocks, ImportContext, ResolvedAsset};
use crate::util::{decode_md_link_target, normalize_virtual_path, resolve_local_asset_path};

const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".obsidian",
    ".trash",
    "assets",
    "images",
    "attachments",
    "_assets",
    "node_modules",
];

struct FsImportContext<'a> {
    root_dir: &'a Path,
    page_dir: &'a Path,
    page_rel_dir: String,
    rel_md_to_page: &'a HashMap<String, (String, String)>,
    title_to_page: &'a HashMap<String, (String, String)>,
}

impl<'a> ImportContext for FsImportContext<'a> {
    fn resolve_asset(&mut self, raw_target: &str) -> Option<ResolvedAsset> {
        let path = resolve_local_asset_path(self.root_dir, self.page_dir, raw_target)
            .or_else(|| resolve_local_asset_path(self.root_dir, self.root_dir, raw_target))
            .or_else(|| {
                // Only infer a bare filename in conventional media directories
                // when it has a single, unambiguous in-vault match.
                let decoded = decode_md_link_target(raw_target);
                if decoded.contains(['/', '\\', ':']) { return None; }
                let mut candidates = ["attachments", "images", "assets", "_assets"].into_iter()
                    .filter_map(|dir| resolve_local_asset_path(self.root_dir, &self.root_dir.join(dir), raw_target));
                let first = candidates.next()?;
                candidates.next().is_none().then_some(first)
            })?;
        let bytes = fs::read(&path).ok()?;
        let original_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("attachment.bin")
            .to_string();
        let mime = mime_guess::from_path(&path)
            .first()
            .map(|m| m.essence_str().to_string());
        Some(ResolvedAsset {
            original_name,
            mime_type: mime,
            bytes,
        })
    }

    fn resolve_csv(&mut self, raw_target: &str) -> Option<Vec<u8>> {
        let path = resolve_local_asset_path(self.root_dir, self.page_dir, raw_target)?;
        fs::read(&path).ok()
    }

    fn resolve_page_link(&self, raw_target: &str) -> Option<(String, String)> {
        let decoded = decode_md_link_target(raw_target);
        if !decoded.to_ascii_lowercase().ends_with(".md") {
            return None;
        }
        let norm = normalize_virtual_path(&self.page_rel_dir, &decoded)?;
        self.rel_md_to_page
            .get(&norm.to_ascii_lowercase())
            .cloned()
    }

    fn resolve_wikilink(&self, title: &str) -> Option<(String, String)> {
        let key = strip_md_ext(&decode_md_link_target(title)).to_ascii_lowercase();
        let file = format!("{key}.md");
        self.resolve_page_link(&file)
            .or_else(|| self.rel_md_to_page.get(&file).cloned())
            .or_else(|| self.title_to_page.get(&key).cloned())
    }
}

/// Recursively import a folder of Markdown files & relative assets into the encrypted workspace.
pub fn import_markdown_folder(
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    input: &ImportInput,
    hlc_clock: &HlcClock,
) -> AppResult<ImportResult> {
    let root_dir = PathBuf::from(&input.source_path);
    if !root_dir.exists() || !root_dir.is_dir() {
        return Err(AppError::NotFound(format!(
            "markdown source folder '{}' not found",
            root_dir.display()
        )));
    }

    // Discover all `.md` files (skipping ignored dirs like `assets/`, `.git/`)
    let mut md_files: Vec<(String, PathBuf)> = Vec::new();
    let mut dirs_with_md: HashSet<String> = HashSet::new();
    let mut warnings = Vec::new();

    for entry in WalkDir::new(&root_dir)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            if e.file_type().is_dir() {
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                return !IGNORED_DIRS.contains(&name.as_str());
            }
            true
        })
    {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                warnings.push(format!("目录扫描失败：{err}"));
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let is_md = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
        if !is_md {
            continue;
        }

        let rel = path.strip_prefix(&root_dir).map_err(|e| {
            AppError::IoError(format!("failed to compute relative md path: {e}"))
        })?;
        let rel_posix = path_to_posix(rel);
        if let Err(err) = fs::read_to_string(path) {
            warnings.push(format!("{rel_posix} · 跳过无法读取的文件（{err}）"));
            continue;
        }
        // Record every ancestor directory containing at least one markdown file
        let mut cur = rel.parent();
        while let Some(dir) = cur {
            let dp = path_to_posix(dir);
            if !dp.is_empty() {
                dirs_with_md.insert(dp);
            }
            cur = dir.parent();
        }
        md_files.push((rel_posix, path.to_path_buf()));
    }

    // Build lookup of `<dir>/<stem>` -> matching `.md` relative path (so `<Name>.md` acts as parent for `<Name>/`)
    let md_by_stem: HashMap<String, String> = md_files
        .iter()
        .map(|(rel, _)| {
            let stem = strip_md_ext(rel);
            (stem.to_ascii_lowercase(), rel.clone())
        })
        .collect();

    // Pass 1: Create folders & document pages in top-down depth order
    let mut dir_to_page_id: HashMap<String, String> = HashMap::new();
    let mut rel_md_to_page: HashMap<String, (String, String)> = HashMap::new();
    let mut title_to_page: HashMap<String, (String, String)> = HashMap::new();
    let mut created_pages: Vec<(String, PathBuf, String)> = Vec::new();
    let mut pages_imported: u32 = 0;

    // Sort all directories by depth ASC so parents are created before children
    let mut sorted_dirs: Vec<String> = dirs_with_md.into_iter().collect();
    sorted_dirs.sort_by(|a, b| {
        a.matches('/')
            .count()
            .cmp(&b.matches('/').count())
            .then_with(|| a.cmp(b))
    });

    // Sort md files by depth ASC
    md_files.sort_by(|a, b| {
        a.0.matches('/')
            .count()
            .cmp(&b.0.matches('/').count())
            .then_with(|| a.0.cmp(&b.0))
    });

    // Index md files by depth for interleaved creation with directories
    let mut md_by_dir: BTreeMap<String, Vec<(String, PathBuf)>> = BTreeMap::new();
    for (rel, path) in md_files {
        let parent_dir = parent_posix(&rel);
        md_by_dir.entry(parent_dir).or_default().push((rel, path));
    }

    // Create root-level md files first (some may act as parents for subdirectories!)
    if let Some(root_mds) = md_by_dir.remove("") {
        for (rel, path) in root_mds {
            let (title, _) = extract_md_title_and_body(&path)?;
            let page = db.create_page(
                &CreatePageInput {
                    workspace_id: input.workspace_id.clone(),
                    parent_id: input.target_parent_id.clone(),
                    after_page_id: None,
                    node_type: NodeType::Document,
                    title: title.clone(),
                    icon: None,
                    template_id: None,
                    is_template: None,
                },
                hlc_clock,
            )?;
            pages_imported += 1;
            let stem_lc = strip_md_ext(&rel).to_ascii_lowercase();
            dir_to_page_id.insert(stem_lc, page.id.clone());
            rel_md_to_page.insert(rel.to_ascii_lowercase(), (page.id.clone(), title.clone()));
            title_to_page
                .entry(title.to_ascii_lowercase())
                .or_insert_with(|| (page.id.clone(), title.clone()));
            created_pages.push((page.id, path, rel));
        }
    }

    for dir in sorted_dirs {
        let dir_lc = dir.to_ascii_lowercase();
        let dir_page_id = if let Some(existing_id) = dir_to_page_id.get(&dir_lc) {
            existing_id.clone()
        } else {
            let parent_dir = parent_posix(&dir);
            let parent_id = if parent_dir.is_empty() {
                input.target_parent_id.clone()
            } else {
                dir_to_page_id
                    .get(&parent_dir.to_ascii_lowercase())
                    .cloned()
                    .or_else(|| input.target_parent_id.clone())
            };
            let folder_name = dir.rsplit('/').next().unwrap_or(&dir).to_string();
            let folder = db.create_page(
                &CreatePageInput {
                    workspace_id: input.workspace_id.clone(),
                    parent_id,
                    after_page_id: None,
                    node_type: NodeType::Folder,
                    title: folder_name.clone(),
                    icon: Some("📁".into()),
                    template_id: None,
                    is_template: None,
                },
                hlc_clock,
            )?;
            pages_imported += 1;
            dir_to_page_id.insert(dir_lc, folder.id.clone());
            title_to_page
                .entry(folder_name.to_ascii_lowercase())
                .or_insert_with(|| (folder.id.clone(), folder_name));
            folder.id
        };

        if let Some(files) = md_by_dir.remove(&dir) {
            for (rel, path) in files {
                let (title, _) = extract_md_title_and_body(&path)?;
                let page = db.create_page(
                    &CreatePageInput {
                        workspace_id: input.workspace_id.clone(),
                        parent_id: Some(dir_page_id.clone()),
                        after_page_id: None,
                        node_type: NodeType::Document,
                        title: title.clone(),
                        icon: None,
                        template_id: None,
                        is_template: None,
                    },
                    hlc_clock,
                )?;
                pages_imported += 1;
                let stem_lc = strip_md_ext(&rel).to_ascii_lowercase();
                if md_by_stem.contains_key(&stem_lc) {
                    dir_to_page_id.insert(stem_lc, page.id.clone());
                }
                rel_md_to_page.insert(rel.to_ascii_lowercase(), (page.id.clone(), title.clone()));
                title_to_page
                    .entry(title.to_ascii_lowercase())
                    .or_insert_with(|| (page.id.clone(), title.clone()));
                created_pages.push((page.id, path, rel));
            }
        }
    }

    // Pass 2: Parse Markdown content, ingest encrypted assets, resolve cross-page links, persist blocks
    let mut blocks_imported: u32 = 0;
    let mut attachments_imported: u32 = 0;
    // Obsidian resolves links by filename even when the leading H1 differs.
    let mut stems = HashMap::new();
    for (rel, page) in &rel_md_to_page {
        let key = strip_md_ext(rel.rsplit('/').next().unwrap_or(rel));
        stems.entry(key).and_modify(|entry| *entry = None).or_insert(Some(page));
    }
    for (key, item) in stems {
        if let Some(page) = item {
            title_to_page.insert(key, page.clone());
        } else {
            title_to_page.remove(&key);
            warnings.push(format!("存在同名笔记「{key}」，请检查未指定路径的双链。"));
        }
    }

    for (page_id, abs_path, rel_posix) in created_pages {
        let (_, body) = extract_md_title_and_body(&abs_path)?;
        let page_dir = abs_path.parent().unwrap_or(&root_dir);
        let page_rel_dir = parent_posix(&rel_posix);

        let mut ctx = FsImportContext {
            root_dir: &root_dir,
            page_dir,
            page_rel_dir,
            rel_md_to_page: &rel_md_to_page,
            title_to_page: &title_to_page,
        };

        let parsed = parse_markdown_to_blocks(
            &body,
            db,
            workspace_dir,
            cipher,
            &page_id,
            hlc_clock,
            &mut ctx,
        )?;
        attachments_imported += parsed.attachments_imported;
        warnings.extend(parsed.warnings.into_iter().map(|msg| format!("{rel_posix} · {msg}")));
        for m in &parsed.mutations {
            if let cn_core::BlockMutation::UpsertBlock { block_type, plain_text, .. } = m {
                if block_type != "code" && block_type != "code_block" && plain_text.contains("[[") && plain_text.contains("]]") {
                    warnings.push(format!("{rel_posix} · 未解析的双链：{}", plain_text.chars().take(140).collect::<String>()));
                }
            }
        }

        if !parsed.mutations.is_empty() {
            let res = db.apply_block_mutations(&page_id, &parsed.mutations, hlc_clock)?;
            blocks_imported += res.applied_count;
        }
    }

    Ok(ImportResult {
        pages_imported,
        blocks_imported,
        attachments_imported,
        warnings,
    })
}

fn path_to_posix(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn parent_posix(rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

fn strip_md_ext(rel: &str) -> String {
    if let Some(s) = rel.strip_suffix(".md").or_else(|| rel.strip_suffix(".MD")) {
        s.to_string()
    } else if let Some(s) = rel
        .strip_suffix(".markdown")
        .or_else(|| rel.strip_suffix(".MARKDOWN"))
    {
        s.to_string()
    } else {
        rel.to_string()
    }
}

/// Extract page title (from leading `# Heading` if present, otherwise filename stem)
/// and return `(title, body_without_duplicate_h1)`.
fn extract_md_title_and_body(path: &Path) -> AppResult<(String, String)> {
    let raw = fs::read_to_string(path)?;
    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .trim()
        .to_string();
    Ok(split_leading_h1(&raw, &fallback_title))
}

pub(crate) fn split_leading_h1(markdown: &str, fallback_title: &str) -> (String, String) {
    let trimmed = markdown.trim_start_matches('\u{feff}');
    let mut lines = trimmed.lines();
    if let Some(first_line) = lines.next() {
        let fl = first_line.trim();
        if let Some(rest) = fl.strip_prefix("# ") {
            let title = rest.trim();
            if !title.is_empty() {
                let body: Vec<&str> = lines.collect();
                return (title.to_string(), body.join("\n"));
            }
        }
    }
    let fallback = if fallback_title.is_empty() {
        "Untitled".to_string()
    } else {
        fallback_title.to_string()
    };
    (fallback, trimmed.to_string())
}
