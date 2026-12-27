//! Markdown heading/section chunker (`chunker_version = 1`) for GOAT 2 Memory v2.
//!
//! Splits Markdown memory documents by `## ` and `### ` headings into bounded chunks with
//! breadcrumb prefixes, `Current` vs `History` section weighting, frontmatter metadata
//! extraction (never embedding frontmatter), `observed:`/`superseded:` date parsing, and
//! UTF-8 safe splitting with character overlap for oversized sections.

use std::borrow::Cow;

use goat2_contracts::MemoryFileKind;
use serde::{Deserialize, Serialize};

use crate::io::{parse_frontmatter, sha256_hex};
use crate::paths::{episodic_date_from_path, path_to_slug};

/// Schema version for deterministic chunk IDs and vector index compatibility.
pub const CHUNKER_VERSION: u32 = 1;
/// Maximum number of Unicode scalar values (`char`s) per emitted chunk body.
pub const MAX_CHUNK_CHARS: usize = 1_200;
/// Number of overlapping Unicode scalar values (`char`s) carried between adjacent split parts.
pub const CHUNK_OVERLAP_CHARS: usize = 60;

/// Semantic section classification used for ranking weights and temporal recall gating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChunkSectionKind {
    Current,
    History,
    Episodic,
    L1,
    Bot,
}

impl ChunkSectionKind {
    /// Section relevance multiplier applied during hybrid RRF scoring.
    ///
    /// Consolidated knowledge (`Current`, L1, bot notes) outranks the raw episodic log it was
    /// distilled from, which outranks superseded `History`.
    pub fn weight(self) -> f32 {
        match self {
            Self::Current | Self::L1 | Self::Bot => 1.0,
            Self::Episodic => 0.70,
            Self::History => 0.50,
        }
    }
}

/// One deterministic, embeddable section chunk extracted from a Markdown memory document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryChunk {
    pub chunk_id: String,
    pub page_id: String,
    pub path: String,
    pub kind: MemoryFileKind,
    pub section_title: String,
    pub section_kind: ChunkSectionKind,
    pub breadcrumb: String,
    pub text: String,
    pub body: String,
    pub start_line: u32,
    pub end_line: u32,
    pub observed_at: Option<String>,
    pub superseded_at: Option<String>,
    pub content_sha256: String,
}

#[derive(Debug)]
struct RawSection<'a> {
    title: String,
    is_history: bool,
    lines: Vec<(u32, &'a str)>,
}

/// Splits a Markdown memory document into deterministic, metadata-enriched chunks.
///
/// YAML frontmatter is parsed for metadata (`id`, `observed`, `updated`) and is NEVER
/// embedded into chunk `body` or `text`.
pub fn chunk_markdown_doc(path: &str, kind: MemoryFileKind, content: &str) -> Vec<MemoryChunk> {
    if content.is_empty() {
        return Vec::new();
    }

    let normalized: Cow<'_, str> = if content.contains('\r') {
        Cow::Owned(content.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(content)
    };

    let fm = parse_frontmatter(&normalized);
    let page_id = fm
        .fields
        .get("id")
        .map(|s| s.trim())
        .filter(|id| is_safe_page_id(id))
        .map(str::to_owned)
        .unwrap_or_else(|| path_to_slug(path));

    let fm_observed = fm
        .fields
        .get("observed")
        .and_then(|v| extract_iso_date_prefix(v))
        .or_else(|| {
            fm.fields
                .get("updated")
                .and_then(|v| extract_iso_date_prefix(v))
        })
        .or_else(|| episodic_date_from_path(path).and_then(extract_iso_date_prefix));

    let mut body_offset = fm.body_start_offset.min(normalized.len());
    while body_offset > 0 && !normalized.is_char_boundary(body_offset) {
        body_offset -= 1;
    }
    let body_slice = &normalized[body_offset..];
    if body_slice.is_empty() {
        return Vec::new();
    }

    let body_start_line = normalized[..body_offset]
        .bytes()
        .filter(|&b| b == b'\n')
        .count() as u32
        + 1;

    let raw_sections = split_into_sections(body_slice, body_start_line);
    let mut chunks = Vec::new();
    let mut emitted_section_idx: usize = 0;

    for section in raw_sections {
        let trimmed_lines = trim_blank_edges(&section.lines);
        if trimmed_lines.is_empty() {
            continue;
        }
        let joined_section = trimmed_lines
            .iter()
            .map(|(_, l)| *l)
            .collect::<Vec<_>>()
            .join("\n");
        if !has_substantive_text(&joined_section) {
            continue;
        }

        let section_kind = classify_section_kind(kind, section.is_history);
        let (sec_observed, sec_superseded) = extract_section_dates(&joined_section);
        let section_observed = sec_observed.or_else(|| fm_observed.clone());

        let breadcrumb = format!("{path} › {}", section.title);
        let parts = split_section_lines(trimmed_lines);

        let mut emitted_part_idx: usize = 0;
        for (part_body, start_line, end_line) in parts {
            let trimmed_part = part_body.trim_matches('\n');
            if trimmed_part.trim().is_empty() || !has_substantive_text(trimmed_part) {
                continue;
            }
            let (part_obs, part_sup) = extract_section_dates(trimmed_part);
            let observed_at = part_obs.or_else(|| section_observed.clone());
            let superseded_at = part_sup.or_else(|| sec_superseded.clone());

            let text = format!("{breadcrumb}\n{trimmed_part}");
            let content_sha256 = sha256_hex(text.as_bytes());
            let chunk_id = format!(
                "{page_id}:{emitted_section_idx}:{emitted_part_idx}:{}",
                &content_sha256[..12]
            );

            chunks.push(MemoryChunk {
                chunk_id,
                page_id: page_id.clone(),
                path: path.to_owned(),
                kind,
                section_title: section.title.clone(),
                section_kind,
                breadcrumb: breadcrumb.clone(),
                text,
                body: trimmed_part.to_owned(),
                start_line,
                end_line,
                observed_at,
                superseded_at,
                content_sha256,
            });
            emitted_part_idx += 1;
        }

        if emitted_part_idx > 0 {
            emitted_section_idx += 1;
        }
    }

    chunks
}

fn is_safe_page_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn classify_section_kind(kind: MemoryFileKind, is_history: bool) -> ChunkSectionKind {
    if is_history {
        ChunkSectionKind::History
    } else if kind == MemoryFileKind::Episodic {
        ChunkSectionKind::Episodic
    } else if matches!(kind, MemoryFileKind::Bot | MemoryFileKind::Routine) {
        ChunkSectionKind::Bot
    } else if kind == MemoryFileKind::L1 {
        ChunkSectionKind::L1
    } else {
        ChunkSectionKind::Current
    }
}

fn is_history_heading(title: &str) -> bool {
    let trimmed = title.trim();
    if trimmed == "이전 기록" || trimmed == "기록" {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower == "history" || lower.starts_with("history ") || lower.starts_with("history:")
}

fn parse_section_heading(line: &str) -> Option<(u8, String)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let trimmed = &line[leading_spaces..];
    if let Some(rest) = trimmed.strip_prefix("## ") {
        let title = rest.trim().trim_end_matches('#').trim();
        let title = if title.is_empty() { "Current" } else { title };
        return Some((2, title.to_owned()));
    }
    if let Some(rest) = trimmed.strip_prefix("### ") {
        let title = rest.trim().trim_end_matches('#').trim();
        let title = if title.is_empty() { "Current" } else { title };
        return Some((3, title.to_owned()));
    }
    None
}

fn split_into_sections<'a>(body: &'a str, start_line: u32) -> Vec<RawSection<'a>> {
    let mut sections: Vec<RawSection<'a>> = Vec::new();
    let mut current = RawSection {
        title: "Overview".to_owned(),
        is_history: false,
        lines: Vec::new(),
    };
    let mut in_code_fence = false;
    let mut h2_is_history = false;

    for (idx, line) in body.split('\n').enumerate() {
        let line_no = start_line.saturating_add(idx as u32);
        let trimmed_start = line.trim_start();
        if trimmed_start.starts_with("```") || trimmed_start.starts_with("~~~") {
            in_code_fence = !in_code_fence;
            current.lines.push((line_no, line));
            continue;
        }

        if !in_code_fence && let Some((level, title)) = parse_section_heading(line) {
            if !current.lines.is_empty() {
                sections.push(current);
            }
            let title_is_history = is_history_heading(&title);
            let is_history = if level == 2 {
                h2_is_history = title_is_history;
                title_is_history
            } else {
                h2_is_history || title_is_history
            };
            current = RawSection {
                title,
                is_history,
                lines: Vec::new(),
            };
            continue;
        }

        current.lines.push((line_no, line));
    }

    if !current.lines.is_empty() {
        sections.push(current);
    }

    sections
}

fn trim_blank_edges<'a>(lines: &'a [(u32, &'a str)]) -> &'a [(u32, &'a str)] {
    let Some(first) = lines.iter().position(|(_, l)| !l.trim().is_empty()) else {
        return &[];
    };
    let Some(last) = lines.iter().rposition(|(_, l)| !l.trim().is_empty()) else {
        return &[];
    };
    &lines[first..=last]
}

fn has_substantive_text(body: &str) -> bool {
    let mut rest = body;
    while !rest.is_empty() {
        if let Some(start) = rest.find("<!--") {
            if rest[..start].chars().any(|c| !c.is_whitespace()) {
                return true;
            }
            let after_start = &rest[start + 4..];
            if let Some(end) = after_start.find("-->") {
                rest = &after_start[end + 3..];
            } else {
                // Unterminated HTML comment: nothing substantive after it.
                return false;
            }
        } else {
            return rest.chars().any(|c| !c.is_whitespace());
        }
    }
    false
}

fn extract_section_dates(body: &str) -> (Option<String>, Option<String>) {
    let mut observed: Option<String> = None;
    let mut superseded: Option<String> = None;

    // 1. Parse `observed:YYYY-MM-DD` and `superseded:YYYY-MM-DD` from HTML comments.
    let mut rest = body;
    while let Some(start) = rest.find("<!--") {
        let after_start = &rest[start + 4..];
        let Some(end) = after_start.find("-->") else {
            break;
        };
        let comment = &after_start[..end];
        parse_comment_dates(comment, &mut observed, &mut superseded);
        rest = &after_start[end + 3..];
    }

    // 2. Fall back to leading `- [YYYY-MM-DD]` bullet dates if no comment `observed:` was present.
    if observed.is_none() {
        for line in body.lines() {
            if let Some(date) = extract_bullet_bracket_date(line) {
                update_max_date(&mut observed, date);
            }
        }
    }

    (observed, superseded)
}

fn parse_comment_dates(
    comment: &str,
    observed: &mut Option<String>,
    superseded: &mut Option<String>,
) {
    let tokens: Vec<&str> = comment.split_whitespace().collect();
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].trim_matches(|c: char| matches!(c, ',' | ';' | '|'));
        if let Some((key, val)) = tok.split_once(':') {
            let key_lower = key.trim().to_ascii_lowercase();
            let candidate = if val.is_empty() && i + 1 < tokens.len() {
                i += 1;
                tokens[i]
            } else {
                val
            };
            if let Some(date) = extract_iso_date_prefix(candidate) {
                match key_lower.as_str() {
                    "observed" | "observed_at" => update_max_date(observed, date),
                    "superseded" | "superseded_at" => update_max_date(superseded, date),
                    _ => {}
                }
            }
        }
        i += 1;
    }
}

fn extract_bullet_bracket_date(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let after_bullet = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
        .unwrap_or(trimmed)
        .trim_start();
    let after_open = after_bullet.strip_prefix('[')?;
    let date = after_open.get(..10)?;
    if after_open.as_bytes().get(10) != Some(&b']') {
        return None;
    }
    extract_iso_date_prefix(date)
}

fn update_max_date(slot: &mut Option<String>, candidate: String) {
    match slot {
        Some(existing) if existing.as_str() >= candidate.as_str() => {}
        _ => *slot = Some(candidate),
    }
}

fn extract_iso_date_prefix(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';'));
    let prefix = trimmed.get(..10)?;
    if is_valid_iso_date(prefix) {
        Some(prefix.to_owned())
    } else {
        None
    }
}

fn is_valid_iso_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 10
        || !bytes[0..4].iter().all(u8::is_ascii_digit)
        || bytes[4] != b'-'
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || bytes[7] != b'-'
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn split_section_lines(lines: &[(u32, &str)]) -> Vec<(String, u32, u32)> {
    if lines.is_empty() {
        return Vec::new();
    }
    let total_chars: usize =
        lines.iter().map(|(_, l)| l.chars().count()).sum::<usize>() + lines.len().saturating_sub(1);
    if total_chars <= MAX_CHUNK_CHARS {
        let body = lines.iter().map(|(_, l)| *l).collect::<Vec<_>>().join("\n");
        return vec![(body, lines[0].0, lines[lines.len() - 1].0)];
    }

    let mut parts: Vec<(String, u32, u32)> = Vec::new();
    let mut overlap: Option<(u32, String)> = None;
    let mut idx = 0usize;

    while idx < lines.len() {
        let (line_no, line_text) = lines[idx];
        let line_chars = line_text.chars().count();
        let overlap_chars = overlap
            .as_ref()
            .filter(|(_, s)| !s.is_empty())
            .map_or(0, |(_, s)| s.chars().count() + 1);

        if overlap_chars + line_chars > MAX_CHUNK_CHARS {
            let (combined, first_start_line) = match overlap.take() {
                Some((ov_line, ov_text)) if !ov_text.is_empty() => {
                    (format!("{ov_text}\n{line_text}"), ov_line)
                }
                _ => (line_text.to_owned(), line_no),
            };
            let subparts = split_by_char_windows(
                &combined,
                first_start_line,
                line_no,
                MAX_CHUNK_CHARS,
                CHUNK_OVERLAP_CHARS,
            );
            if let Some((last_text, _, last_end)) = subparts.last() {
                overlap = Some((
                    *last_end,
                    tail_n_chars(last_text, CHUNK_OVERLAP_CHARS).to_owned(),
                ));
            }
            parts.extend(subparts);
            idx += 1;
            continue;
        }

        let mut chunk_lines: Vec<(u32, String)> = Vec::new();
        let mut cur_chars = 0usize;
        let mut start_line = line_no;
        let mut end_line = line_no;

        if let Some((ov_line, ov_text)) = overlap.take()
            && !ov_text.is_empty()
        {
            start_line = ov_line;
            cur_chars = ov_text.chars().count();
            chunk_lines.push((ov_line, ov_text));
        }

        while idx < lines.len() {
            let (ln, text) = lines[idx];
            let t_chars = text.chars().count();
            let added = if chunk_lines.is_empty() {
                t_chars
            } else {
                1 + t_chars
            };
            if !chunk_lines.is_empty() && cur_chars + added > MAX_CHUNK_CHARS {
                break;
            }
            if chunk_lines.is_empty() {
                start_line = ln;
            }
            end_line = ln;
            cur_chars += added;
            chunk_lines.push((ln, text.to_owned()));
            idx += 1;
        }

        let body = chunk_lines
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        parts.push((body, start_line, end_line));

        if idx < lines.len() {
            overlap = Some(compute_line_overlap(&chunk_lines, CHUNK_OVERLAP_CHARS));
        }
    }

    parts
}

fn compute_line_overlap(chunk_lines: &[(u32, String)], max_chars: usize) -> (u32, String) {
    let non_empty_end = chunk_lines
        .iter()
        .rposition(|(_, s)| !s.trim().is_empty())
        .map_or(0, |i| i + 1);
    let active = &chunk_lines[..non_empty_end];
    let Some((last_ln, last_text)) = active.last() else {
        return (chunk_lines[0].0, String::new());
    };

    let mut selected_start = active.len();
    let mut acc_chars = 0usize;
    for i in (0..active.len()).rev() {
        let len = active[i].1.chars().count();
        let added = if selected_start == active.len() {
            len
        } else {
            1 + len
        };
        if acc_chars + added > max_chars {
            break;
        }
        acc_chars += added;
        selected_start = i;
    }

    if selected_start < active.len() {
        let start_ln = active[selected_start].0;
        let text = active[selected_start..]
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        (start_ln, text)
    } else {
        (*last_ln, tail_n_chars(last_text, max_chars).to_owned())
    }
}

fn split_by_char_windows(
    text: &str,
    first_start_line: u32,
    body_line: u32,
    max_chars: usize,
    overlap_chars: usize,
) -> Vec<(String, u32, u32)> {
    let offsets: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let total_chars = offsets.len();
    if total_chars == 0 {
        return Vec::new();
    }
    let max_chars = max_chars.max(1);
    let overlap = overlap_chars.min(max_chars.saturating_sub(1));
    let step = (max_chars - overlap).max(1);

    let mut parts = Vec::new();
    let mut char_start = 0usize;
    let mut part_idx = 0usize;
    while char_start < total_chars {
        let char_end = (char_start + max_chars).min(total_chars);
        let byte_start = offsets[char_start];
        let byte_end = if char_end < total_chars {
            offsets[char_end]
        } else {
            text.len()
        };
        let slice = &text[byte_start..byte_end];
        let start_line = if part_idx == 0 {
            first_start_line
        } else {
            body_line
        };
        parts.push((slice.to_owned(), start_line, body_line));
        if char_end >= total_chars {
            break;
        }
        char_start += step;
        part_idx += 1;
    }
    parts
}

fn tail_n_chars(s: &str, max_chars: usize) -> &str {
    if max_chars == 0 || s.is_empty() {
        return "";
    }
    let mut iter = s.char_indices().rev();
    let mut start = s.len();
    for _ in 0..max_chars {
        if let Some((idx, _)) = iter.next() {
            start = idx;
        } else {
            return s;
        }
    }
    &s[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_extracted_as_metadata_and_never_embedded() {
        let doc = "\
---
id: 01JE9X2K8M4P7Q9R1S3T5V7W9Y
kind: project
title: GOAT 2
updated: 2026-12-02T08:00:00Z
provenance: user
---

## Current
<!-- fact:goat2.memory.storage observed:2026-12-01 src:user -->
- Storage source of truth is folder-first Markdown under memory/.

## Empty Section
<!-- only comment, no substantive text -->

## History
<!-- fact:goat2.memory.storage observed:2026-11-28 superseded:2026-12-01 src:user -->
- [2026-11-28] Evaluated SQLite hybrid before committing to pure folder-first Markdown.
";

        let chunks = chunk_markdown_doc("projects/goat2.md", MemoryFileKind::Project, doc);
        assert_eq!(
            chunks.len(),
            2,
            "empty comment-only section should be skipped"
        );

        let cur = &chunks[0];
        assert_eq!(cur.page_id, "01JE9X2K8M4P7Q9R1S3T5V7W9Y");
        assert_eq!(cur.section_title, "Current");
        assert_eq!(cur.section_kind, ChunkSectionKind::Current);
        assert!((cur.section_kind.weight() - 1.0).abs() < f32::EPSILON);
        assert_eq!(cur.breadcrumb, "projects/goat2.md › Current");
        assert!(cur.text.starts_with("projects/goat2.md › Current\n"));
        assert!(!cur.body.contains("provenance: user"));
        assert!(!cur.text.contains("01JE9X2K8M4P7Q9R1S3T5V7W9Y"));
        assert_eq!(cur.observed_at.as_deref(), Some("2026-12-01"));
        assert_eq!(cur.superseded_at, None);
        assert_eq!(cur.start_line, 10);
        assert_eq!(cur.end_line, 11);
        assert!(cur.chunk_id.starts_with("01JE9X2K8M4P7Q9R1S3T5V7W9Y:0:0:"));

        let hist = &chunks[1];
        assert_eq!(hist.section_title, "History");
        assert_eq!(hist.section_kind, ChunkSectionKind::History);
        assert!((hist.section_kind.weight() - 0.50).abs() < f32::EPSILON);
        assert_eq!(hist.breadcrumb, "projects/goat2.md › History");
        assert_eq!(hist.observed_at.as_deref(), Some("2026-11-28"));
        assert_eq!(hist.superseded_at.as_deref(), Some("2026-12-01"));
        assert_eq!(hist.start_line, 17);
        assert_eq!(hist.end_line, 18);
        assert!(hist.chunk_id.starts_with("01JE9X2K8M4P7Q9R1S3T5V7W9Y:1:0:"));
    }

    #[test]
    fn classifies_korean_history_and_file_kinds_and_bullet_dates() {
        let doc = "\
---
updated: 2026-12-02T00:00:00Z
---

## 요약
- 기본 날짜는 frontmatter에서 가져온다.

## 이전 기록
- [2026-10-15] 예전에는 다른 설정을 사용했다.
";
        let chunks = chunk_markdown_doc("people/jun.md", MemoryFileKind::People, doc);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].page_id, path_to_slug("people/jun.md"));
        assert_eq!(chunks[0].section_kind, ChunkSectionKind::Current);
        assert_eq!(chunks[0].observed_at.as_deref(), Some("2026-12-02"));

        assert_eq!(chunks[1].section_kind, ChunkSectionKind::History);
        assert!((chunks[1].section_kind.weight() - 0.50).abs() < f32::EPSILON);
        assert_eq!(chunks[1].observed_at.as_deref(), Some("2026-10-15"));

        let bot_chunks = chunk_markdown_doc(
            "bots/ops-bot/MEMORY.md",
            MemoryFileKind::Bot,
            "## Standing Rules\n- Always verify canary.\n",
        );
        assert_eq!(bot_chunks.len(), 1);
        assert_eq!(bot_chunks[0].section_kind, ChunkSectionKind::Bot);
        assert!((bot_chunks[0].section_kind.weight() - 1.0).abs() < f32::EPSILON);

        let ep_chunks = chunk_markdown_doc(
            "episodic/2026-12-02/home-mac.md",
            MemoryFileKind::Episodic,
            "## 14:22 UTC\n- Chose bekko-a8m.\n",
        );
        assert_eq!(ep_chunks.len(), 1);
        assert_eq!(ep_chunks[0].section_kind, ChunkSectionKind::Episodic);
        assert!((ep_chunks[0].section_kind.weight() - 0.70).abs() < f32::EPSILON);
        assert_eq!(ep_chunks[0].observed_at.as_deref(), Some("2026-12-02"));
    }

    #[test]
    fn splits_long_korean_section_with_60_char_overlap_safely() {
        // 30 Korean bullet lines (~72 chars each -> ~2,190 Unicode chars > MAX_CHUNK_CHARS).
        let mut doc = String::from("## Current\n");
        for i in 0..30 {
            doc.push_str(&format!(
                "- [{i:02}] 병준은 폴더 기반 마크다운 메모리 구조와 로컬 시맨틱 검색 백엔드 설계를 선호한다 항목번호{i:02} 끝부분확인용텍스트입니다.\n"
            ));
        }

        let chunks = chunk_markdown_doc("concepts/korean-long.md", MemoryFileKind::Concept, &doc);
        assert!(
            chunks.len() >= 2,
            "expected >1200-char Korean section to split into multiple chunks, got {}",
            chunks.len()
        );

        for chunk in &chunks {
            assert!(
                chunk.body.chars().count() <= MAX_CHUNK_CHARS,
                "chunk body exceeded MAX_CHUNK_CHARS: {}",
                chunk.body.chars().count()
            );
            assert_eq!(chunk.breadcrumb, "concepts/korean-long.md › Current");
            assert!(chunk.start_line >= 2);
            assert!(chunk.end_line >= chunk.start_line);
        }

        // Verify 60-char overlap between adjacent parts.
        let tail0 = tail_n_chars(&chunks[0].body, CHUNK_OVERLAP_CHARS);
        assert_eq!(tail0.chars().count(), CHUNK_OVERLAP_CHARS);
        assert!(
            chunks[1].body.starts_with(tail0),
            "expected part 1 to start with 60-char overlap tail from part 0"
        );
    }

    #[test]
    fn splits_single_huge_korean_line_without_panicking() {
        let huge_line: String = "가나다라마바사아자차카타파하".repeat(200); // 2,800 Korean chars
        let doc = format!("## Current\n{huge_line}\n");
        let chunks = chunk_markdown_doc("concepts/huge-line.md", MemoryFileKind::Concept, &doc);
        assert_eq!(chunks.len(), 3);
        for chunk in &chunks {
            assert!(chunk.body.chars().count() <= MAX_CHUNK_CHARS);
            assert_eq!(chunk.start_line, 2);
            assert_eq!(chunk.end_line, 2);
        }
        let tail0 = tail_n_chars(&chunks[0].body, CHUNK_OVERLAP_CHARS);
        assert_eq!(tail0.chars().count(), CHUNK_OVERLAP_CHARS);
        assert!(chunks[1].body.starts_with(tail0));
    }

    #[test]
    fn issue_7394_bracket_tags_in_hangul_and_cjk_never_panic() {
        // All 7 lines from GitHub issue #7394's repro table.
        let cases: &[(&str, Option<&str>)] = &[
            ("- [2026-12-26] 회의 기록", Some("2026-12-26")),
            ("- [메모] 오늘 회의", None),
            ("[메모] 오늘 회의", None),
            ("- [회의] 내일 일정", None),
            ("- [全体] 会議の記録", None),
            ("- [memo] 오늘 회의", None),
            ("- [todo] buy milk today", None),
        ];

        for &(line, expected_date) in cases {
            let chunks = chunk_markdown_doc("concepts/notes.md", MemoryFileKind::Concept, line);
            assert_eq!(chunks.len(), 1, "expected 1 chunk for line `{line}`");
            assert_eq!(
                chunks[0].observed_at.as_deref(),
                expected_date,
                "unexpected observed_at for line `{line}`"
            );
            assert_eq!(chunks[0].body, line);
        }
    }

    #[test]
    fn issue_7394_memory_store_search_succeeds_with_korean_bracket_tag_file() {
        use crate::{EditRequest, MemoryStore, SearchRequest};

        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = MemoryStore::open(dir.path(), "test-device").expect("open store");
        store
            .write_file(EditRequest {
                path: "concepts/deploy.md".to_owned(),
                content: "# Deploy\n- nightly deploy runs at 3am\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "test".to_owned(),
                source: None,
            })
            .expect("write deploy.md");
        store
            .write_file(EditRequest {
                path: "concepts/notes.md".to_owned(),
                content: "# Notes\n- [메모] 오늘 회의\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "test".to_owned(),
                source: None,
            })
            .expect("write notes.md");

        let found = store
            .search(SearchRequest {
                query: "nightly deploy".to_owned(),
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(10),
                time_budget_ms: None,
                byte_budget: None,
            })
            .expect("search must succeed with Korean bracket tags in another file");
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].path, "concepts/deploy.md");

        let found_v2 = store
            .search_v2(
                crate::search::HybridSearchV2Request {
                    query: "nightly deploy".to_owned(),
                    limit: Some(10),
                    ..Default::default()
                },
                None,
            )
            .expect("search_v2 must succeed with Korean bracket tags in another file");
        assert_eq!(found_v2.hits.len(), 1);
        assert_eq!(found_v2.hits[0].path, "concepts/deploy.md");
    }

    #[test]
    fn multibyte_cjk_emoji_and_combining_fuzz_never_panics_in_chunker() {
        let prefixes = ["", "- ", "* ", "+ ", "   - ", "  [", "["];
        let tags = [
            "가",
            "메모",
            "회의록",
            "전체회의",
            "全体",
            "日本語テスト",
            "🚀",
            "🚀🎉",
            "🚀🎉🔥",
            "a🚀b한글",
            "e\u{0301}메모",
            "2026-12-한",
            "2026-12-26",
            "2026-12-26🚀",
        ];
        let tails = [
            "",
            " ",
            " 오",
            " 오늘",
            " 오늘 회의",
            " 🚀 테스트",
            "a",
            "ab",
        ];

        let mut doc = String::from("---\ntitle: \"한글 🚀 제목\"\n---\n\n## 요약 🚀\n");
        for prefix in prefixes {
            for tag in tags {
                for tail in tails {
                    let bracketed = if prefix.ends_with('[') {
                        format!("{prefix}{tag}]{tail}")
                    } else {
                        format!("{prefix}[{tag}]{tail}")
                    };
                    doc.push_str(&bracketed);
                    doc.push('\n');
                }
            }
        }
        doc.push_str("\n## 이전 기록\n<!-- observed:한글🚀 superseded:2026-12-26 -->\n- [메모] 🇰🇷 가족 모임\n");

        let chunks = chunk_markdown_doc("concepts/fuzz-utf8.md", MemoryFileKind::Concept, &doc);
        assert!(!chunks.is_empty());
        for chunk in &chunks {
            assert!(chunk.body.chars().count() <= MAX_CHUNK_CHARS);
        }
    }
}
