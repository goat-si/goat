//! Absolute relevance gate, snippet neutralization and `<recalled_memories>` block rendering.

use std::path::Path;
use unicode_normalization::UnicodeNormalization;

use chrono::NaiveDate;
use goat2_contracts::MemoryMatchKind;
use goat2_contracts::limits::{MEMORY_RECALL_MAX_CHARS, MEMORY_RECALL_MAX_HITS};
use goat2_memory::io::sha256_hex;

use super::enrich::evaluate_term_matches;
use super::terms::FORBIDDEN_ROLE_PREFIXES;
use super::{
    ABSOLUTE_COSINE_GATE_BPS, ABSOLUTE_EPISODIC_COSINE_GATE_BPS, MEMORY_RECALL_SNIPPET_MAX_CHARS,
    RECALL_COMMENT, RecallScopeTag, RecalledChunk, SEMANTIC_RECALL_MIN_SCORE,
};

/// Absolute relevance gate (Invariant #7 & §2 #5 — zero-noise recall):
/// Rejects unrelated hits (even when sharing common vocabulary like "build", "test", "file",
/// "rules", "check") while passing:
/// - Exact query phrase hits (when query contains >= 1 specific non-generic term)
/// - High-signal entity / code-identifier / Hangul noun (`>= 2` syllables) exact hits
/// - Hits matching `>= 2` substantive terms (at least 1 non-generic) or `>= 50%` coverage of all
///   substantive terms (at least 1 non-generic) with sufficient score confidence.
pub fn passes_absolute_relevance_gate(
    chunk: &RecalledChunk,
    substantive_terms: &[String],
    raw_query: &str,
) -> bool {
    if substantive_terms.is_empty() {
        return false;
    }
    let clean_snippet = chunk.snippet.trim();
    if clean_snippet.is_empty() {
        return false;
    }

    // Pure semantic Bekko hits (or hybrid hits with strong standalone Bekko cosine >= 0.42 on
    // topic/L1/bot pages, or >= 0.50 on episodic logs) intentionally match synonyms, paraphrases,
    // and cross-lingual queries with zero lexical token overlap.
    let is_episodic_path = chunk.path.starts_with("episodic/") || chunk.path.contains("/episodic/");
    let semantic_floor_bps = if is_episodic_path {
        ABSOLUTE_EPISODIC_COSINE_GATE_BPS
    } else {
        ABSOLUTE_COSINE_GATE_BPS
    };
    let passes_semantic_gate = match chunk.semantic_cosine_bps {
        Some(bps) => bps >= semantic_floor_bps,
        None => {
            chunk.match_kind == MemoryMatchKind::Semantic
                && chunk.score >= SEMANTIC_RECALL_MIN_SCORE
        }
    };
    if passes_semantic_gate {
        return true;
    }

    let path_stem = Path::new(&chunk.path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let combined = format!("{clean_snippet} {path_stem}");
    let stats = evaluate_term_matches(&combined, substantive_terms);

    // Must match at least ONE non-generic specific substantive term (never just "build"/"test").
    if stats.matched_specific == 0 {
        return false;
    }

    // Direct exact phrase match in snippet clears the gate immediately.
    let norm_query: String = raw_query.trim().nfc().collect::<String>().to_lowercase();
    let norm_snippet: String = clean_snippet.nfc().collect::<String>().to_lowercase();
    if norm_query.chars().count() >= 4 && norm_snippet.contains(&norm_query) {
        return true;
    }

    // Score confidence check (FTS5/exact or bot BM25 floor).
    let score_confident = chunk.exact_match
        || chunk.score >= 5_550
        || (chunk.scope == RecallScopeTag::Bot && chunk.score >= 1_000);
    if !score_confident {
        return false;
    }

    // High-signal entity (2+ char Hangul noun or code/path identifier) clears with exact match.
    if stats.matched_high_signal_entity {
        return true;
    }

    // Multi-term agreement: >= 2 distinct substantive terms matched OR >= 50% term coverage.
    stats.matched_total >= 2 || stats.matched_total * 2 >= substantive_terms.len()
}

/// Sanitizes an untrusted recalled snippet against XML tag breakout and role-header spoofing
/// (§2 #3, §4.2):
/// - Strips lines starting with role prefixes (`System:`, `Assistant:`, `Human:`, `User:`,
///   `Developer:`, `Tool:`, `Model:`, `<|`)
/// - Escapes ALL `<` and `>` as `&lt;` / `&gt;`
/// - Collapses multiline output to a single line and clamps to `MEMORY_RECALL_SNIPPET_MAX_CHARS`.
pub fn neutralize_recall_snippet(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut safe_lines: Vec<String> = Vec::new();

    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let role_probe = trimmed
            .trim_start_matches(['>', '-', '*', ' '])
            .to_ascii_lowercase();
        if FORBIDDEN_ROLE_PREFIXES
            .iter()
            .any(|prefix| role_probe.starts_with(prefix))
        {
            continue;
        }
        let without_ctrl = strip_control_token_spans(trimmed);
        let escaped = without_ctrl.replace('<', "&lt;").replace('>', "&gt;");
        let cleaned = escaped.trim();
        if !cleaned.is_empty() {
            safe_lines.push(cleaned.to_owned());
        }
    }

    let joined = safe_lines.join(" ");
    let collapsed = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    clamp_chars(&collapsed, MEMORY_RECALL_SNIPPET_MAX_CHARS)
}

fn strip_control_token_spans(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<|") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("|>") {
            rest = &after[end + 2..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Formats an observed ISO date (`YYYY-MM-DD`) in dual format: `2026-11-30 (2d ago)` (§2 #6).
pub fn format_observed_date(observed_date: Option<&str>, today: NaiveDate) -> Option<String> {
    let raw = observed_date?.trim();
    let date_part = raw.get(..10)?;
    let parsed = NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok()?;
    let days = (today - parsed).num_days();
    let rel = if days <= 0 {
        "today".to_owned()
    } else {
        format!("{days}d ago")
    };
    Some(format!("{date_part} ({rel})"))
}

/// Whitespace-insensitive text of a recalled snippet, without a leading bullet marker. Case stays
/// significant so case-distinct paths and identifiers never merge.
pub(super) fn recall_text_key(snippet: &str) -> String {
    let trimmed = snippet.trim();
    let content = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .unwrap_or(trimmed);
    content.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn render_recalled_memories_block(
    nonce: &str,
    candidates: &[RecalledChunk],
    today: NaiveDate,
) -> Option<(String, Vec<RecalledChunk>)> {
    let open_tag = format!("<recalled_memories id=\"{nonce}\">");
    let close_tag = "</recalled_memories>";
    let header = format!("{open_tag}\n{RECALL_COMMENT}\n");
    let overhead = header.chars().count() + close_tag.chars().count();
    let body_budget = MEMORY_RECALL_MAX_CHARS.saturating_sub(overhead);

    let mut lines: Vec<String> = Vec::new();
    let mut selected: Vec<RecalledChunk> = Vec::new();
    let mut used_chars = 0usize;

    for chunk in candidates {
        if selected.len() >= MEMORY_RECALL_MAX_HITS {
            break;
        }
        let safe_snippet = neutralize_recall_snippet(&chunk.snippet);
        if safe_snippet.is_empty() {
            continue;
        }

        let mut tag_parts = match chunk.scope {
            RecallScopeTag::Shared => vec!["Shared".to_owned()],
            RecallScopeTag::Bot => vec!["Bot".to_owned()],
            RecallScopeTag::External => Vec::new(),
        };
        if let Some(tag) = super::proactive::category_tag(chunk, today) {
            tag_parts.push(tag);
        }
        if let Some(obs) = format_observed_date(chunk.observed_date.as_deref(), today) {
            tag_parts.push(obs);
        }
        if chunk.is_history {
            let hist_tag = match chunk.superseded_date.as_deref() {
                Some(sup) => format!("History, superseded {sup} by Current"),
                None => "History".to_owned(),
            };
            tag_parts.push(hist_tag);
        }

        let safe_path = if chunk.scope == RecallScopeTag::External {
            super::proactive::neutralize_meta(&chunk.path, 200)
        } else {
            chunk.path.replace('<', "&lt;").replace('>', "&gt;")
        };
        let location = match chunk
            .section
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(sec) => {
                let safe_sec = sec.replace('<', "&lt;").replace('>', "&gt;");
                format!("{safe_path}#L{} › {safe_sec}", chunk.line.max(1))
            }
            None => format!("{safe_path}#L{}", chunk.line.max(1)),
        };

        let line = format!("- [{}] {location}: {safe_snippet}", tag_parts.join(" · "));
        let line_chars = line.chars().count() + 1;
        if used_chars + line_chars > body_budget {
            continue;
        }
        used_chars += line_chars;
        lines.push(line);
        let mut chosen = chunk.clone();
        chosen.snippet = safe_snippet;
        selected.push(chosen);
    }

    if selected.is_empty() {
        return None;
    }

    let rendered = format!("{header}{}\n{close_tag}", lines.join("\n"));
    Some((rendered, selected))
}

/// Derive a stable nonce from the turn key and selected section hashes in order.
pub fn deterministic_recall_nonce(turn_key: &str, chunk_hashes: &[&str]) -> String {
    let mut input = b"goat2-recalled-memories-v1\0".to_vec();
    input.extend_from_slice(turn_key.as_bytes());
    input.push(0);
    input.extend_from_slice(&(chunk_hashes.len() as u32).to_be_bytes());
    for hash in chunk_hashes {
        input.extend_from_slice(hash.as_bytes());
        input.push(0);
    }
    sha256_hex(&input)[..8].to_owned()
}

pub(super) fn generate_turn_nonce() -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string();
    hex[..8].to_owned()
}

pub(super) fn chunk_section_hash(section: Option<&str>, text: &str) -> String {
    let normalized = text
        .nfc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let input = format!("{}\0{normalized}", section.unwrap_or(""));
    let digest = sha256_hex(input.as_bytes());
    digest[..16].to_owned()
}

fn clamp_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.is_empty() {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let keep = max_chars - 1;
    let byte_end = text
        .char_indices()
        .nth(keep)
        .map_or(text.len(), |(idx, _)| idx);
    let mut out = text[..byte_end].trim_end().to_owned();
    out.push('…');
    out
}

#[inline]
pub(super) fn is_hangul_syllable(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

pub(super) fn extract_attr(text: &str, key: &str) -> Option<String> {
    let start = text.find(key)? + key.len();
    let rest = &text[start..];
    let val: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '>' && *c != ']')
        .collect();
    // The value is free text: byte 10 can be inside a character, and then it is no date.
    let candidate = val.trim_end_matches('-').get(..10)?;
    NaiveDate::parse_from_str(candidate, "%Y-%m-%d")
        .is_ok()
        .then(|| candidate.to_owned())
}

pub(super) fn extract_inline_iso_date(line: &str) -> Option<String> {
    let bytes = line.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    for i in 0..=bytes.len() - 10 {
        let slice = &bytes[i..i + 10];
        if slice[0..4].iter().all(u8::is_ascii_digit)
            && slice[4] == b'-'
            && slice[5..7].iter().all(u8::is_ascii_digit)
            && slice[7] == b'-'
            && slice[8..10].iter().all(u8::is_ascii_digit)
            && let Ok(s) = std::str::from_utf8(slice)
            && NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
        {
            return Some(s.to_owned());
        }
    }
    None
}
