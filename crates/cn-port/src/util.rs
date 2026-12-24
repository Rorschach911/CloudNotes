//! Shared path, filename, Notion ID stripping, and MIME utilities for `cn-port`.

use std::path::{Component, Path, PathBuf};

use percent_encoding::percent_decode_str;

/// Sanitize a page title or attachment name into a cross-platform safe file/directory name.
pub fn sanitize_filename(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control()
            || matches!(
                ch,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            )
        {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        // Keep filenames reasonable on Windows MAX_PATH
        let mut s: String = trimmed.chars().take(120).collect();
        while s.ends_with('.') || s.ends_with(' ') {
            s.pop();
        }
        if s.is_empty() {
            fallback.to_string()
        } else {
            s
        }
    }
}

/// Compute a POSIX-style relative path (using `/`) from directory `from_dir` to file `to_file`.
pub fn relative_posix_path(from_dir: &Path, to_file: &Path) -> String {
    let from_comps: Vec<_> = from_dir.components().collect();
    let to_comps: Vec<_> = to_file.components().collect();

    let mut common = 0;
    while common < from_comps.len()
        && common < to_comps.len()
        && from_comps[common] == to_comps[common]
    {
        common += 1;
    }

    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_comps.len() {
        parts.push("..".to_string());
    }
    for comp in &to_comps[common..] {
        if let Component::Normal(os) = comp {
            parts.push(os.to_string_lossy().into_owned());
        }
    }

    if parts.is_empty() {
        ".".to_string()
    } else if !parts[0].starts_with('.') {
        format!("./{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

/// Strip Notion's trailing 32-character hexadecimal ID suffix from a file stem or folder name.
///
/// Examples:
/// - `"Project Roadmap 0123456789abcdef0123456789abcdef"` -> `("Project Roadmap", Some("0123456789abcdef0123456789abcdef"))`
/// - `"Tasks 11223344556677889900aabbccddeeff_all"` -> `("Tasks", Some("11223344556677889900aabbccddeeff"))`
/// - `"Plain Notes"` -> `("Plain Notes", None)`
pub fn strip_notion_id(stem: &str) -> (String, Option<String>) {
    let trimmed = stem.trim();
    let without_all = trimmed.strip_suffix("_all").unwrap_or(trimmed);

    if without_all.len() > 32 {
        let split_idx = without_all.len() - 32;
        if without_all.is_char_boundary(split_idx) {
            let (prefix, suffix) = without_all.split_at(split_idx);
            if suffix.bytes().all(|b| b.is_ascii_hexdigit())
                && (prefix.ends_with(' ') || prefix.ends_with('_') || prefix.ends_with('-'))
            {
                let clean = prefix.trim_end_matches([' ', '_', '-']).trim();
                let final_name = if clean.is_empty() {
                    "Untitled".to_string()
                } else {
                    clean.to_string()
                };
                return (final_name, Some(suffix.to_ascii_lowercase()));
            }
        }
    } else if without_all.len() == 32 && without_all.bytes().all(|b| b.is_ascii_hexdigit()) {
        return ("Untitled".to_string(), Some(without_all.to_ascii_lowercase()));
    }

    (trimmed.to_string(), None)
}

/// Decode a percent-encoded Markdown link/image destination and strip any query/fragment.
pub fn decode_md_link_target(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(['<', '>']);
    let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    percent_decode_str(without_query)
        .decode_utf8_lossy()
        .into_owned()
}

/// Normalize a relative path inside a virtual tree (resolving `.` and `..`) using `/` separators.
pub fn normalize_virtual_path(base_dir: &str, rel: &str) -> Option<String> {
    let rel_clean = rel.replace('\\', "/");
    if rel_clean.starts_with("http://")
        || rel_clean.starts_with("https://")
        || rel_clean.starts_with("mailto:")
        || rel_clean.starts_with("data:")
        || rel_clean.starts_with('#')
    {
        return None;
    }

    let mut stack: Vec<String> = Vec::new();
    if !rel_clean.starts_with('/') {
        for part in base_dir.split('/').filter(|s| !s.is_empty()) {
            stack.push(part.to_string());
        }
    }
    for part in rel_clean.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other.to_string()),
        }
    }
    Some(stack.join("/"))
}

/// Map a MIME type to the corresponding CloudNotes attachment `block_type`.
pub fn block_type_for_mime(mime: &str) -> &'static str {
    let lc = mime.to_ascii_lowercase();
    if lc.starts_with("image/") {
        "image"
    } else if lc.starts_with("audio/") {
        "audio"
    } else if lc.starts_with("video/") {
        "video"
    } else if lc == "application/pdf" {
        "pdf"
    } else {
        "file"
    }
}

/// Resolve a filesystem path safely relative to `base_dir`, preventing escape outside `root_dir`.
pub fn resolve_local_asset_path(
    root_dir: &Path,
    page_dir: &Path,
    raw_target: &str,
) -> Option<PathBuf> {
    let decoded = decode_md_link_target(raw_target);
    if decoded.is_empty()
        || decoded.starts_with("http://")
        || decoded.starts_with("https://")
        || decoded.starts_with("mailto:")
        || decoded.starts_with("data:")
    {
        return None;
    }
    let rel = Path::new(&decoded);
    let candidate = if rel.is_absolute() {
        return None;
    } else {
        page_dir.join(rel)
    };
    let canon_root = root_dir.canonicalize().ok()?;
    let canon_cand = candidate.canonicalize().ok()?;
    if canon_cand.starts_with(&canon_root) && canon_cand.is_file() {
        Some(canon_cand)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_notion_id() {
        let (title, id) = strip_notion_id("Project Roadmap 0123456789abcdef0123456789abcdef");
        assert_eq!(title, "Project Roadmap");
        assert_eq!(id.as_deref(), Some("0123456789abcdef0123456789abcdef"));

        let (title2, id2) = strip_notion_id("Tasks 11223344556677889900aabbccddeeff_all");
        assert_eq!(title2, "Tasks");
        assert_eq!(id2.as_deref(), Some("11223344556677889900aabbccddeeff"));

        let (title3, id3) = strip_notion_id("Regular Markdown File");
        assert_eq!(title3, "Regular Markdown File");
        assert!(id3.is_none());
    }
}
