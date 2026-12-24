//! Notion Export ZIP encrypted importer (`import_notion_zip`).
//!
//! - Parses Notion `.zip` archives directly in memory (zero plaintext extraction to temp disk!)
//! - Automatically unwraps Notion's nested export `.zip` container if present
//! - Strips Notion's 32-character hexadecimal ID suffixes from folder & file names
//! - Reconstructs parent-child page hierarchy (`<Page> <hex32>.md` + `<Page> <hex32>/`)
//! - Converts embedded & standalone `.csv` databases into enhanced `table` blocks
//! - Encrypts all bundled images & files into `.cnblob` via `VaultDb::ingest_attachment`
//! - Rewrites image & cross-page Markdown links into encrypted attachment blocks & `pageLink`s

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use cn_core::{
    AppError, AppResult, CreatePageInput, HlcClock, ImportInput, ImportResult, NodeType,
};
use cn_storage::{key_between, BlobCipher, VaultDb};
use zip::ZipArchive;

use crate::import_md::split_leading_h1;
use crate::md_parser::{
    csv_bytes_to_table_mutation, parse_markdown_to_blocks, ImportContext, ResolvedAsset,
};
use crate::util::{decode_md_link_target, normalize_virtual_path, strip_notion_id};

struct ZipImportContext<'a> {
    page_rel_dir: String,
    entries: &'a BTreeMap<String, Vec<u8>>,
    entries_lc: &'a HashMap<String, String>,
    path_to_page: &'a HashMap<String, (String, String)>,
    notion_id_to_page: &'a HashMap<String, (String, String)>,
    title_to_page: &'a HashMap<String, (String, String)>,
    consumed_csvs: &'a mut HashSet<String>,
}

impl<'a> ZipImportContext<'a> {
    fn lookup_zip_entry(&self, raw_target: &str) -> Option<(String, &'a [u8])> {
        let decoded = decode_md_link_target(raw_target);
        let norm = normalize_virtual_path(&self.page_rel_dir, &decoded)?;
        if let Some(bytes) = self.entries.get(&norm) {
            return Some((norm, bytes.as_slice()));
        }
        if let Some(real_key) = self.entries_lc.get(&norm.to_ascii_lowercase()) {
            return self
                .entries
                .get(real_key)
                .map(|b| (real_key.clone(), b.as_slice()));
        }
        None
    }
}

impl<'a> ImportContext for ZipImportContext<'a> {
    fn resolve_asset(&mut self, raw_target: &str) -> Option<ResolvedAsset> {
        let (key, bytes) = self.lookup_zip_entry(raw_target)?;
        let original_name = key
            .rsplit('/')
            .next()
            .unwrap_or("attachment.bin")
            .to_string();
        let mime = mime_guess::from_path(&original_name)
            .first()
            .map(|m| m.essence_str().to_string());
        Some(ResolvedAsset {
            original_name,
            mime_type: mime,
            bytes: bytes.to_vec(),
        })
    }

    fn resolve_csv(&mut self, raw_target: &str) -> Option<Vec<u8>> {
        let (key, bytes) = self.lookup_zip_entry(raw_target)?;
        self.consumed_csvs.insert(key);
        Some(bytes.to_vec())
    }

    fn resolve_page_link(&self, raw_target: &str) -> Option<(String, String)> {
        let decoded = decode_md_link_target(raw_target);
        if !decoded.to_ascii_lowercase().ends_with(".md") {
            return None;
        }
        if let Some(norm) = normalize_virtual_path(&self.page_rel_dir, &decoded) {
            if let Some(hit) = self.path_to_page.get(&norm.to_ascii_lowercase()) {
                return Some(hit.clone());
            }
        }
        // Fallback: extract Notion 32-char hex ID from the target filename stem
        let filename = decoded.rsplit('/').next().unwrap_or(&decoded);
        let stem = filename
            .strip_suffix(".md")
            .or_else(|| filename.strip_suffix(".MD"))
            .unwrap_or(filename);
        let (clean_title, maybe_id) = strip_notion_id(stem);
        if let Some(nid) = maybe_id {
            if let Some(hit) = self.notion_id_to_page.get(&nid) {
                return Some(hit.clone());
            }
        }
        self.title_to_page
            .get(&clean_title.to_ascii_lowercase())
            .cloned()
    }

    fn resolve_wikilink(&self, title: &str) -> Option<(String, String)> {
        self.title_to_page
            .get(&title.trim().to_ascii_lowercase())
            .cloned()
    }
}

/// Import a Notion Export `.zip` archive directly into the encrypted CloudNotes workspace.
pub fn import_notion_zip(
    db: &VaultDb,
    workspace_dir: &Path,
    cipher: &dyn BlobCipher,
    input: &ImportInput,
    hlc_clock: &HlcClock,
) -> AppResult<ImportResult> {
    let zip_path = Path::new(&input.source_path);
    if !zip_path.exists() {
        return Err(AppError::NotFound(format!(
            "Notion export zip '{}' not found",
            zip_path.display()
        )));
    }

    let entries = load_zip_entries_unwrapping_nested(zip_path)?;
    let entries_lc: HashMap<String, String> = entries
        .keys()
        .map(|k| (k.to_ascii_lowercase(), k.clone()))
        .collect();

    // Collect markdown and CSV entries
    let mut md_keys: Vec<String> = Vec::new();
    let mut csv_keys: Vec<String> = Vec::new();
    let mut dirs_needed: HashSet<String> = HashSet::new();

    for key in entries.keys() {
        let lc = key.to_ascii_lowercase();
        if lc.ends_with(".md") {
            md_keys.push(key.clone());
            collect_ancestor_dirs(key, &mut dirs_needed);
        } else if lc.ends_with(".csv") {
            csv_keys.push(key.clone());
            collect_ancestor_dirs(key, &mut dirs_needed);
        }
    }

    // Sort markdown files & directories top-down by depth
    md_keys.sort_by(|a, b| {
        a.matches('/')
            .count()
            .cmp(&b.matches('/').count())
            .then_with(|| a.cmp(b))
    });
    let mut sorted_dirs: Vec<String> = dirs_needed.into_iter().collect();
    sorted_dirs.sort_by(|a, b| {
        a.matches('/')
            .count()
            .cmp(&b.matches('/').count())
            .then_with(|| a.cmp(b))
    });

    // Map `<dir>/<stem_with_notion_id>` -> page_id so sibling folders attach as children
    let mut dir_to_page_id: HashMap<String, String> = HashMap::new();
    let mut path_to_page: HashMap<String, (String, String)> = HashMap::new();
    let mut notion_id_to_page: HashMap<String, (String, String)> = HashMap::new();
    let mut title_to_page: HashMap<String, (String, String)> = HashMap::new();
    let mut created_md_pages: Vec<(String, String, String)> = Vec::new(); // (page_id, zip_key, body)
    let mut pages_imported: u32 = 0;

    let mut md_by_parent_dir: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for key in md_keys {
        let parent = parent_dir(&key);
        md_by_parent_dir.entry(parent).or_default().push(key);
    }

    // Helper closure-style function for creating a Notion markdown page
    let create_md_page = |zip_key: &str,
                          parent_id: Option<String>,
                          entries: &BTreeMap<String, Vec<u8>>,
                          dir_to_page_id: &mut HashMap<String, String>,
                          path_to_page: &mut HashMap<String, (String, String)>,
                          notion_id_to_page: &mut HashMap<String, (String, String)>,
                          title_to_page: &mut HashMap<String, (String, String)>,
                          created_md_pages: &mut Vec<(String, String, String)>,
                          pages_imported: &mut u32|
     -> AppResult<()> {
        let raw_bytes = &entries[zip_key];
        let raw_text = String::from_utf8_lossy(raw_bytes);
        let filename = zip_key.rsplit('/').next().unwrap_or(zip_key);
        let stem = strip_md_suffix(filename);
        let (clean_name, maybe_notion_id) = strip_notion_id(stem);
        let (title, body) = split_leading_h1(&raw_text, &clean_name);

        let page = db.create_page(
            &CreatePageInput {
                workspace_id: input.workspace_id.clone(),
                parent_id,
                after_page_id: None,
                node_type: NodeType::Document,
                title: title.clone(),
                icon: None,
                template_id: None,
                is_template: None,
            },
            hlc_clock,
        )?;
        *pages_imported += 1;

        // Register sibling folder key (with exact Notion suffix) -> this page_id
        let full_stem = strip_md_suffix(zip_key).to_ascii_lowercase();
        dir_to_page_id.insert(full_stem, page.id.clone());

        // Also register clean folder path in case Notion exported children under stripped name
        let pdir = parent_dir(zip_key);
        let clean_dir_key = if pdir.is_empty() {
            clean_name.to_ascii_lowercase()
        } else {
            format!("{}/{}", pdir.to_ascii_lowercase(), clean_name.to_ascii_lowercase())
        };
        dir_to_page_id
            .entry(clean_dir_key)
            .or_insert_with(|| page.id.clone());

        path_to_page.insert(zip_key.to_ascii_lowercase(), (page.id.clone(), title.clone()));
        if let Some(nid) = maybe_notion_id {
            notion_id_to_page.insert(nid, (page.id.clone(), title.clone()));
        }
        title_to_page
            .entry(title.to_ascii_lowercase())
            .or_insert_with(|| (page.id.clone(), title.clone()));
        created_md_pages.push((page.id, zip_key.to_string(), body));
        Ok(())
    };

    // Pass 1a: Root-level markdown files
    if let Some(root_mds) = md_by_parent_dir.remove("") {
        for key in root_mds {
            create_md_page(
                &key,
                input.target_parent_id.clone(),
                &entries,
                &mut dir_to_page_id,
                &mut path_to_page,
                &mut notion_id_to_page,
                &mut title_to_page,
                &mut created_md_pages,
                &mut pages_imported,
            )?;
        }
    }

    // Pass 1b: Directories and their child markdown pages
    for dir in sorted_dirs {
        let dir_lc = dir.to_ascii_lowercase();
        let dir_page_id = if let Some(existing_id) = dir_to_page_id.get(&dir_lc) {
            existing_id.clone()
        } else {
            let pdir = parent_dir(&dir);
            let parent_id = if pdir.is_empty() {
                input.target_parent_id.clone()
            } else {
                dir_to_page_id
                    .get(&pdir.to_ascii_lowercase())
                    .cloned()
                    .or_else(|| input.target_parent_id.clone())
            };
            let raw_dir_name = dir.rsplit('/').next().unwrap_or(&dir);
            let (clean_dir_name, maybe_nid) = strip_notion_id(raw_dir_name);
            let folder = db.create_page(
                &CreatePageInput {
                    workspace_id: input.workspace_id.clone(),
                    parent_id,
                    after_page_id: None,
                    node_type: NodeType::Folder,
                    title: clean_dir_name.clone(),
                    icon: Some("📁".into()),
                    template_id: None,
                    is_template: None,
                },
                hlc_clock,
            )?;
            pages_imported += 1;
            dir_to_page_id.insert(dir_lc, folder.id.clone());
            if let Some(nid) = maybe_nid {
                notion_id_to_page.insert(nid, (folder.id.clone(), clean_dir_name.clone()));
            }
            title_to_page
                .entry(clean_dir_name.to_ascii_lowercase())
                .or_insert_with(|| (folder.id.clone(), clean_dir_name));
            folder.id
        };

        if let Some(child_mds) = md_by_parent_dir.remove(&dir) {
            for key in child_mds {
                create_md_page(
                    &key,
                    Some(dir_page_id.clone()),
                    &entries,
                    &mut dir_to_page_id,
                    &mut path_to_page,
                    &mut notion_id_to_page,
                    &mut title_to_page,
                    &mut created_md_pages,
                    &mut pages_imported,
                )?;
            }
        }
    }

    // Pass 2: Parse Markdown bodies, ingest bundled images/files into `.cnblob`, inline linked CSVs
    let mut blocks_imported: u32 = 0;
    let mut attachments_imported: u32 = 0;
    let mut warnings: Vec<String> = Vec::new();
    let mut consumed_csvs: HashSet<String> = HashSet::new();

    for (page_id, zip_key, body) in created_md_pages {
        let mut ctx = ZipImportContext {
            page_rel_dir: parent_dir(&zip_key),
            entries: &entries,
            entries_lc: &entries_lc,
            path_to_page: &path_to_page,
            notion_id_to_page: &notion_id_to_page,
            title_to_page: &title_to_page,
            consumed_csvs: &mut consumed_csvs,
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
        warnings.extend(parsed.warnings);

        if !parsed.mutations.is_empty() {
            let res = db.apply_block_mutations(&page_id, &parsed.mutations, hlc_clock)?;
            blocks_imported += res.applied_count;
        }
    }

    // Pass 3: Convert any standalone (unlinked) `.csv` database files into pages with enhanced `table` blocks
    for csv_key in csv_keys {
        if consumed_csvs.contains(&csv_key) {
            continue;
        }
        let csv_bytes = &entries[&csv_key];
        let order_key = key_between(None, None, hlc_clock.device_id());
        let Some(tbl_mutation) = csv_bytes_to_table_mutation(csv_bytes, order_key)? else {
            continue;
        };

        let pdir = parent_dir(&csv_key);
        let parent_id = if pdir.is_empty() {
            input.target_parent_id.clone()
        } else {
            dir_to_page_id
                .get(&pdir.to_ascii_lowercase())
                .cloned()
                .or_else(|| input.target_parent_id.clone())
        };

        let filename = csv_key.rsplit('/').next().unwrap_or(&csv_key);
        let stem = filename
            .strip_suffix(".csv")
            .or_else(|| filename.strip_suffix(".CSV"))
            .unwrap_or(filename);
        let (clean_title, _) = strip_notion_id(stem);

        let page = db.create_page(
            &CreatePageInput {
                workspace_id: input.workspace_id.clone(),
                parent_id,
                after_page_id: None,
                node_type: NodeType::Document,
                title: clean_title,
                icon: Some("📊".into()),
                template_id: None,
                is_template: None,
            },
            hlc_clock,
        )?;
        pages_imported += 1;

        let res = db.apply_block_mutations(&page.id, &[tbl_mutation], hlc_clock)?;
        blocks_imported += res.applied_count;
    }

    Ok(ImportResult {
        pages_imported,
        blocks_imported,
        attachments_imported,
        warnings,
    })
}

/// Read all entries from a Notion ZIP into memory, automatically unwrapping Notion's
/// double-zipped `Export-*.zip` outer wrapper if present.
fn load_zip_entries_unwrapping_nested(zip_path: &Path) -> AppResult<BTreeMap<String, Vec<u8>>> {
    let file = File::open(zip_path)?;
    let entries = read_zip_archive_to_map(file)?;

    // Notion sometimes exports a ZIP containing a single inner `Export-xxxx.zip`
    if entries.len() == 1 {
        let (only_name, only_bytes) = entries.iter().next().expect("len == 1");
        if only_name.to_ascii_lowercase().ends_with(".zip") {
            let cursor = Cursor::new(only_bytes.clone());
            return read_zip_archive_to_map(cursor);
        }
    }

    Ok(entries)
}

fn read_zip_archive_to_map<R: Read + std::io::Seek>(
    reader: R,
) -> AppResult<BTreeMap<String, Vec<u8>>> {
    let mut archive = ZipArchive::new(reader)
        .map_err(|e| AppError::InvalidInput(format!("failed to read Notion ZIP: {e}")))?;
    let mut map = BTreeMap::new();

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| AppError::InvalidInput(format!("zip entry error: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let norm_name = entry
            .name()
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_string();
        if norm_name.is_empty()
            || norm_name.contains("..")
            || norm_name.starts_with("__MACOSX/")
            || norm_name.ends_with(".DS_Store")
        {
            continue;
        }
        let mut buf = Vec::with_capacity(entry.size().min(16 * 1024 * 1024) as usize);
        entry.read_to_end(&mut buf)?;
        map.insert(norm_name, buf);
    }

    Ok(map)
}

fn parent_dir(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

fn collect_ancestor_dirs(path: &str, dirs: &mut HashSet<String>) {
    let mut cur = parent_dir(path);
    while !cur.is_empty() {
        dirs.insert(cur.clone());
        cur = parent_dir(&cur);
    }
}

fn strip_md_suffix(name: &str) -> &str {
    name.strip_suffix(".md")
        .or_else(|| name.strip_suffix(".MD"))
        .unwrap_or(name)
}
