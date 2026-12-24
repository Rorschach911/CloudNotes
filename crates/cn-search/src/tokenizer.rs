use std::collections::HashSet;

use once_cell::sync::Lazy;
use pinyin::ToPinyin;

use cn_core::HighlightSpan;

/// Global lazy-initialized Jieba dictionary singleton (DESIGN-02 §3).
static JIEBA: Lazy<jieba_rs::Jieba> = Lazy::new(jieba_rs::Jieba::new);

/// Maximum length of a contiguous CJK run for which we also emit whole-run full pinyin & initials.
const MAX_WHOLE_RUN_CJK_LEN: usize = 24;

#[inline]
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
            | 0x2F800..=0x2FA1F
    )
}

#[inline]
fn char_pinyin_plain(c: char) -> Option<&'static str> {
    c.to_pinyin().map(|p| p.plain())
}

fn cjk_full_and_initials(s: &str) -> (String, String) {
    let mut full = String::new();
    let mut initials = String::new();
    for c in s.chars() {
        if let Some(py) = char_pinyin_plain(c) {
            full.push_str(py);
            if let Some(first) = py.chars().next() {
                initials.push(first);
            }
        }
    }
    (full, initials)
}

fn push_unique(out: &mut Vec<String>, seen: &mut HashSet<String>, token: String) {
    if !token.is_empty() && seen.insert(token.clone()) {
        out.push(token);
    }
}

/// Pre-tokenize text for SQLCipher FTS5 indexing (DESIGN-02 §3.2).
///
/// Emits space-separated tokens containing:
/// - `jieba-rs` search-mode segments (`cut_for_search(text, true)`)
/// - Full pinyin (no tone, joined) and pinyin initials for Chinese segments and short CJK runs
///   (e.g. `云笔记` includes `云 笔记 云笔记 yunbiji ybj biji bj`)
/// - Individual CJK characters & their pinyin for single-char recall
/// - Lowercased ASCII alphanumeric tokens (preserving underscores & split parts)
pub fn tokenize_for_fts(text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }

    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // 1. Search-mode segmentation via Jieba
    for seg in JIEBA.cut_for_search(text, true) {
        let trimmed = seg.trim();
        if trimmed.is_empty() {
            continue;
        }

        let has_cjk = trimmed.chars().any(is_cjk);
        if has_cjk {
            let cjk_only: String = trimmed.chars().filter(|&c| is_cjk(c)).collect();
            if !cjk_only.is_empty() {
                push_unique(&mut out, &mut seen, cjk_only.clone());
                let (full, initials) = cjk_full_and_initials(&cjk_only);
                push_unique(&mut out, &mut seen, full);
                if cjk_only.chars().count() >= 2 {
                    push_unique(&mut out, &mut seen, initials);
                }
            }
        } else {
            // ASCII / numeric / mixed non-CJK
            let cleaned: String = trimmed
                .chars()
                .filter(|c| c.is_alphanumeric() || *c == '_')
                .collect::<String>()
                .to_ascii_lowercase();
            if !cleaned.is_empty() {
                push_unique(&mut out, &mut seen, cleaned.clone());
                if cleaned.contains('_') {
                    for part in cleaned.split('_').filter(|p| !p.is_empty()) {
                        push_unique(&mut out, &mut seen, part.to_string());
                    }
                }
            }
        }
    }

    // 2. Contiguous CJK runs & ASCII runs (guarantees whole-phrase pinyin like `云笔记` -> `yunbiji ybj`
    //    even when Jieba splits a phrase into shorter dictionary words, and handles mixed CJK/ASCII cleanly)
    let mut cjk_run = String::new();
    let mut ascii_run = String::new();

    let flush_cjk = |run: &mut String, out: &mut Vec<String>, seen: &mut HashSet<String>| {
        if run.is_empty() {
            return;
        }
        let char_count = run.chars().count();
        if char_count <= MAX_WHOLE_RUN_CJK_LEN {
            push_unique(out, seen, run.clone());
            let (full, initials) = cjk_full_and_initials(run);
            push_unique(out, seen, full);
            if char_count >= 2 {
                push_unique(out, seen, initials);
            }
        }
        // Adjacent 2- and 3-word CJK combinations (using non-overlapping Jieba cut) so compound
        // phrases like `云` + `笔记` -> `云笔记` / `yunbiji` / `ybj` match anywhere inside a paragraph.
        let words: Vec<&str> = JIEBA.cut(run, false);
        for i in 0..words.len() {
            let mut combined = String::from(words[i]);
            let mut combined_chars = words[i].chars().count();
            for span in 2..=3 {
                if i + span > words.len() {
                    break;
                }
                let next_word = words[i + span - 1];
                combined_chars += next_word.chars().count();
                if combined_chars > 8 {
                    break;
                }
                combined.push_str(next_word);
                push_unique(out, seen, combined.clone());
                let (full, initials) = cjk_full_and_initials(&combined);
                push_unique(out, seen, full);
                if combined_chars >= 2 {
                    push_unique(out, seen, initials);
                }
            }
        }
        // Individual CJK characters & their pinyin for single-character queries
        for c in run.chars() {
            push_unique(out, seen, c.to_string());
            if let Some(py) = char_pinyin_plain(c) {
                push_unique(out, seen, py.to_string());
            }
        }
        run.clear();
    };

    let flush_ascii = |run: &mut String, out: &mut Vec<String>, seen: &mut HashSet<String>| {
        if run.is_empty() {
            return;
        }
        let lower = run.to_ascii_lowercase();
        push_unique(out, seen, lower.clone());
        if lower.contains('_') {
            for part in lower.split('_').filter(|p| !p.is_empty()) {
                push_unique(out, seen, part.to_string());
            }
        }
        run.clear();
    };

    for c in text.chars() {
        if is_cjk(c) {
            flush_ascii(&mut ascii_run, &mut out, &mut seen);
            cjk_run.push(c);
        } else if c.is_ascii_alphanumeric() || c == '_' {
            flush_cjk(&mut cjk_run, &mut out, &mut seen);
            ascii_run.push(c);
        } else {
            flush_cjk(&mut cjk_run, &mut out, &mut seen);
            flush_ascii(&mut ascii_run, &mut out, &mut seen);
        }
    }
    flush_cjk(&mut cjk_run, &mut out, &mut seen);
    flush_ascii(&mut ascii_run, &mut out, &mut seen);

    out.join(" ")
}

/// Extract sanitized search terms from a raw user query.
fn extract_query_terms(raw_query: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = HashSet::new();

    // Split on whitespace and non-alphanumeric separators (keeps CJK and ASCII letters/digits).
    let mut current = String::new();
    let mut current_is_cjk = false;

    let flush = |buf: &mut String, terms: &mut Vec<String>, seen: &mut HashSet<String>| {
        if buf.is_empty() {
            return;
        }
        if buf.chars().any(is_cjk) {
            // Segment multi-char CJK query phrases so long phrases match indexed segments
            let segs = JIEBA.cut(buf, false);
            if segs.len() <= 1 {
                if seen.insert(buf.clone()) {
                    terms.push(buf.clone());
                }
            } else {
                for seg in segs {
                    let s = seg.trim();
                    if !s.is_empty() && seen.insert(s.to_string()) {
                        terms.push(s.to_string());
                    }
                }
            }
        } else {
            let lower = buf.to_ascii_lowercase();
            if !lower.is_empty() && seen.insert(lower.clone()) {
                terms.push(lower);
            }
        }
        buf.clear();
    };

    for c in raw_query.chars() {
        if is_cjk(c) {
            if !current.is_empty() && !current_is_cjk {
                flush(&mut current, &mut terms, &mut seen);
            }
            current_is_cjk = true;
            current.push(c);
        } else if c.is_alphanumeric() {
            if !current.is_empty() && current_is_cjk {
                flush(&mut current, &mut terms, &mut seen);
            }
            current_is_cjk = false;
            current.push(c);
        } else {
            flush(&mut current, &mut terms, &mut seen);
        }
    }
    flush(&mut current, &mut terms, &mut seen);

    terms
}

/// Build a safe SQLite FTS5 `MATCH` query string from raw user input.
///
/// Sanitizes all FTS5 special operators (`"`, `*`, `^`, `-`, `+`, `:`, `()`, `AND`/`OR`/`NOT`/`NEAR`)
/// by quoting each sanitized term and appending a prefix wildcard `*` (e.g. `"bj"* "jiami"*`).
pub fn build_fts5_match_query(raw_query: &str) -> String {
    let terms = extract_query_terms(raw_query);
    if terms.is_empty() {
        return String::new();
    }
    terms
        .into_iter()
        .map(|t| format!("\"{}\"*", t.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone)]
struct CharInfo {
    utf16_start: u32,
    utf16_end: u32,
    lower: String,
    pinyin: Option<&'static str>,
}

/// Compute highlight spans for `query` against `text`.
///
/// **Offset semantics**: `HighlightSpan.start` and `HighlightSpan.end` are **UTF-16 code unit offsets**
/// (inclusive start, exclusive end), directly compatible with JavaScript/TypeScript `String.prototype.slice(start, end)`.
/// For all BMP characters (ASCII + common CJK), UTF-16 code unit offsets equal Unicode scalar (`char`) offsets.
///
/// Supports:
/// - Case-insensitive direct substring matching (CJK and ASCII)
/// - Pinyin initials matching against CJK text (e.g. `ybj` -> `云笔记`, `bj` -> `笔记`)
/// - Full pinyin & pinyin prefix matching against CJK text (e.g. `yunbiji` -> `云笔记`, `jiami` -> `加密`)
pub fn compute_highlights(text: &str, query: &str) -> Vec<HighlightSpan> {
    if text.is_empty() || query.trim().is_empty() {
        return Vec::new();
    }

    let mut chars: Vec<CharInfo> = Vec::with_capacity(text.chars().count());
    let mut utf16_pos: u32 = 0;
    for c in text.chars() {
        let len16 = c.len_utf16() as u32;
        chars.push(CharInfo {
            utf16_start: utf16_pos,
            utf16_end: utf16_pos + len16,
            lower: c.to_lowercase().to_string(),
            pinyin: char_pinyin_plain(c),
        });
        utf16_pos += len16;
    }

    // Build flat lowercase string + byte-offset -> char index map for direct substring search
    let mut lower_text = String::with_capacity(text.len());
    let mut byte_to_char_idx: Vec<(usize, usize)> = Vec::with_capacity(chars.len());
    for (idx, info) in chars.iter().enumerate() {
        let start_b = lower_text.len();
        lower_text.push_str(&info.lower);
        byte_to_char_idx.push((start_b, idx));
    }

    let raw_terms = extract_raw_highlight_terms(query);
    let mut spans: Vec<HighlightSpan> = Vec::new();

    for term in raw_terms {
        if term.is_empty() {
            continue;
        }
        let lower_term = term.to_lowercase();

        // 1. Direct case-insensitive substring matches
        let mut search_from = 0usize;
        while search_from < lower_text.len() {
            if let Some(rel) = lower_text[search_from..].find(&lower_term) {
                let match_start_b = search_from + rel;
                let match_end_b = match_start_b + lower_term.len();
                if let (Some(start_ci), Some(end_ci)) = (
                    find_char_idx_at_byte(&byte_to_char_idx, match_start_b),
                    find_char_idx_ending_at_byte(&byte_to_char_idx, &chars, match_end_b),
                ) {
                    spans.push(HighlightSpan {
                        start: chars[start_ci].utf16_start,
                        end: chars[end_ci].utf16_end,
                    });
                }
                // Advance by one char to find subsequent matches
                if let Some(ch) = lower_text[match_start_b..].chars().next() {
                    search_from = match_start_b + ch.len_utf8();
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        // 2. Pinyin initials and full/prefix pinyin matches for pure ASCII alphabetic terms
        if lower_term.chars().all(|c| c.is_ascii_alphabetic()) {
            let term_bytes = lower_term.as_bytes();
            let n = chars.len();

            for i in 0..n {
                if chars[i].pinyin.is_none() {
                    continue;
                }

                // 2a. Pinyin initials match (e.g. `ybj` matches `云笔记`, `bj` matches `笔记`)
                if term_bytes.len() >= 2 && i + term_bytes.len() <= n {
                    let mut all_match = true;
                    for (offset, &tb) in term_bytes.iter().enumerate() {
                        match chars[i + offset].pinyin {
                            Some(py) if py.as_bytes().first() == Some(&tb) => {}
                            _ => {
                                all_match = false;
                                break;
                            }
                        }
                    }
                    if all_match {
                        spans.push(HighlightSpan {
                            start: chars[i].utf16_start,
                            end: chars[i + term_bytes.len() - 1].utf16_end,
                        });
                    }
                }

                // 2b. Full pinyin / prefix match across consecutive CJK chars
                let mut rem = lower_term.as_str();
                let mut j = i;
                while j < n && !rem.is_empty() {
                    let Some(py) = chars[j].pinyin else {
                        break;
                    };
                    if let Some(rest) = rem.strip_prefix(py) {
                        rem = rest;
                        j += 1;
                    } else if py.starts_with(rem) && (j > i || rem.len() >= 2) {
                        // Prefix match on the last character (require len >= 2 for single-char prefix
                        // so a single letter doesn't highlight every char starting with that letter)
                        rem = "";
                        j += 1;
                    } else {
                        break;
                    }
                }
                if rem.is_empty() && j > i {
                    spans.push(HighlightSpan {
                        start: chars[i].utf16_start,
                        end: chars[j - 1].utf16_end,
                    });
                }
            }
        }
    }

    merge_spans(spans)
}

fn extract_raw_highlight_terms(raw_query: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = HashSet::new();

    // Include both unsegmented raw alphanumeric/CJK runs (for exact phrase highlight)
    // and Jieba-segmented terms (for multi-word CJK phrases).
    let mut buf = String::new();
    let mut buf_cjk = false;

    let mut push_buf = |b: &mut String, is_cjk_run: bool| {
        if b.is_empty() {
            return;
        }
        let s = b.clone();
        if seen.insert(s.to_lowercase()) {
            terms.push(s.clone());
        }
        if is_cjk_run {
            for seg in JIEBA.cut(&s, false) {
                let seg = seg.trim();
                if !seg.is_empty() && seen.insert(seg.to_lowercase()) {
                    terms.push(seg.to_string());
                }
            }
        }
        b.clear();
    };

    for c in raw_query.chars() {
        if is_cjk(c) {
            if !buf.is_empty() && !buf_cjk {
                push_buf(&mut buf, false);
            }
            buf_cjk = true;
            buf.push(c);
        } else if c.is_alphanumeric() {
            if !buf.is_empty() && buf_cjk {
                push_buf(&mut buf, true);
            }
            buf_cjk = false;
            buf.push(c);
        } else {
            push_buf(&mut buf, buf_cjk);
        }
    }
    push_buf(&mut buf, buf_cjk);

    terms
}

fn find_char_idx_at_byte(map: &[(usize, usize)], byte_pos: usize) -> Option<usize> {
    map.binary_search_by_key(&byte_pos, |&(b, _)| b)
        .ok()
        .map(|pos| map[pos].1)
}

fn find_char_idx_ending_at_byte(
    map: &[(usize, usize)],
    chars: &[CharInfo],
    end_byte: usize,
) -> Option<usize> {
    if map.is_empty() || end_byte == 0 {
        return None;
    }
    // Find the last char whose start byte < end_byte and start_byte + lower.len() == end_byte
    let idx = match map.binary_search_by_key(&end_byte, |&(b, _)| b) {
        Ok(pos) => pos.checked_sub(1)?,
        Err(pos) => pos.checked_sub(1)?,
    };
    let (start_b, ci) = map[idx];
    if start_b + chars[ci].lower.len() == end_byte {
        Some(ci)
    } else {
        None
    }
}

fn merge_spans(mut spans: Vec<HighlightSpan>) -> Vec<HighlightSpan> {
    if spans.len() <= 1 {
        return spans;
    }
    spans.sort_by_key(|s| (s.start, s.end));
    let mut merged: Vec<HighlightSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        if let Some(last) = merged.last_mut() {
            if span.start <= last.end {
                if span.end > last.end {
                    last.end = span.end;
                }
                continue;
            }
        }
        merged.push(span);
    }
    merged
}

/// Extract a concise snippet centered around the first highlight match (in char count).
pub(crate) fn build_snippet(text: &str, query: &str, max_chars: usize) -> String {
    let total_chars = text.chars().count();
    if total_chars <= max_chars {
        return text.to_string();
    }

    let highlights = compute_highlights(text, query);
    let focus_utf16 = highlights.first().map(|h| h.start).unwrap_or(0);

    // Map UTF-16 offset to char index
    let mut utf16 = 0u32;
    let mut focus_char = 0usize;
    for (ci, c) in text.chars().enumerate() {
        if utf16 >= focus_utf16 {
            focus_char = ci;
            break;
        }
        utf16 += c.len_utf16() as u32;
    }

    let half = max_chars / 3;
    let start_char = focus_char.saturating_sub(half);
    let end_char = (start_char + max_chars).min(total_chars);
    let start_char = end_char.saturating_sub(max_chars);

    let slice: String = text
        .chars()
        .skip(start_char)
        .take(end_char - start_char)
        .collect();

    let mut result = String::new();
    if start_char > 0 {
        result.push('…');
    }
    result.push_str(slice.trim());
    if end_char < total_chars {
        result.push('…');
    }
    result
}
