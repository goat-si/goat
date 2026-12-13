//! Enriches shared search hits from their memory pages: section lines, history and observed dates,
//! term matching.

use std::path::Path;
use unicode_normalization::UnicodeNormalization;

use chrono::NaiveDate;
use goat2_contracts::limits::MEMORY_PAGE_MAX_BYTES;
use goat2_contracts::{MemoryFileKind, MemoryMatchKind};
use goat2_memory::io::{parse_frontmatter, safe_read_to_string};
use goat2_memory::paths::resolve_no_symlinks;

use super::render::{
    chunk_section_hash, extract_attr, extract_inline_iso_date, is_hangul_syllable,
};
use super::terms::is_generic_common_term;
use super::{RecallScopeTag, RecallSearchHit, RecalledChunk};

/// Returns true if `query` contains any English or Korean temporal cue unlocking `## History`.
pub(super) fn resolve_project_hint(project_key: Option<&str>, cwd: Option<&str>) -> Option<String> {
    if let Some(pk) = project_key.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(pk.to_owned());
    }
    let cwd = cwd.map(str::trim).filter(|s| !s.is_empty())?;
    let base = Path::new(cwd).file_name()?.to_str()?;
    let clean = base.trim();
    if clean.is_empty() || matches!(clean, "/" | "tmp" | "Users" | "home" | "var") {
        None
    } else {
        Some(clean.to_owned())
    }
}

/// Excludes L1 files (already frozen in `<goat_memory>` — and `TAXONOMY.md` must NEVER be
/// injected), `conflicts/`, `forgotten.jsonl`, internal sidecars, and other bots' private files.
pub(super) fn is_excluded_shared_path(
    path: &str,
    kind: MemoryFileKind,
    active_bot_id: Option<&str>,
) -> bool {
    if matches!(
        kind,
        MemoryFileKind::L1 | MemoryFileKind::Conflict | MemoryFileKind::Tombstone
    ) {
        return true;
    }
    if matches!(
        path,
        "USER.md" | "MEMORY.md" | "TAXONOMY.md" | "forgotten.jsonl"
    ) || path.starts_with("conflicts/")
        || path.starts_with(".history/")
        || path.starts_with(".index/")
        || path.starts_with(".dream/")
        || path.starts_with(".sync/")
        || path.starts_with(".sessions/")
        || path.starts_with(".receipts/")
    {
        return true;
    }
    if let Some(rest) = path.strip_prefix("bots/") {
        let owner = rest.split('/').next().unwrap_or("");
        return active_bot_id != Some(owner);
    }
    false
}

/// Safely reads a memory file up to `MEMORY_PAGE_MAX_BYTES` (refusing symlinks and oversized files).
fn safe_read_bounded_page(root: &Path, rel: &Path) -> Option<String> {
    let abs = resolve_no_symlinks(root, rel).ok()?;
    let meta = std::fs::symlink_metadata(&abs).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MEMORY_PAGE_MAX_BYTES as u64
    {
        return None;
    }
    safe_read_to_string(root, rel).ok().flatten()
}

pub(super) fn in_session(path: &str, project: Option<&str>, thread: &str) -> bool {
    if path.starts_with("projects/") {
        return project.is_some_and(|key| {
            goat2_memory::parts::page_family_root(path) == format!("projects/{key}.md")
        });
    }
    if path.starts_with("threads/") {
        return path == format!("threads/{thread}.md");
    }
    true
}

// A daily shard is shared across threads. Its path and an index excerpt cannot establish
// ownership. Both exact and semantic matches carry the heading of the actual line read.
fn visible_entry(section: Option<&str>, project: Option<&str>, thread: Option<&str>) -> bool {
    let Some(section) = section else {
        return false;
    };
    let mut project_tags = section
        .split_whitespace()
        .filter_map(|s| s.strip_prefix("project:"));
    if let Some(owner) = project_tags.next() {
        return project_tags.next().is_none() && !owner.is_empty() && project == Some(owner);
    }
    let mut threads = section
        .split_whitespace()
        .filter_map(|s| s.strip_prefix("thread:"));
    threads
        .next()
        .is_some_and(|id| !id.is_empty() && thread == Some(id))
        && threads.next().is_none()
}

/// Inspects the matched file (on a blocking thread, bounded to 64 KiB) to classify `## Current`
/// vs `## History`, extract frontmatter `id` and explicit `observed:` dates (NEVER file mtime!).
pub(super) fn enrich_shared_hit(
    memory_root: Option<&Path>,
    recall_hit: &RecallSearchHit,
    substantive_terms: &[String],
    temporal_cue: bool,
    project_hint: Option<&str>,
    thread: Option<&str>,
) -> Vec<RecalledChunk> {
    let hit = &recall_hit.hit;
    let semantic_cosine_bps = recall_hit.semantic_cosine_bps;
    let shard = hit.path.starts_with("episodic/");
    let raw_doc = memory_root.and_then(|root| safe_read_bounded_page(root, Path::new(&hit.path)));

    let mut page_key = hit.path.clone();
    // NEVER fall back to `hit.updated_at` (which is file mtime, forbidden by §2 #6).
    let mut frontmatter_observed: Option<String> = None;

    if let Some(raw) = raw_doc.as_deref() {
        let fm = parse_frontmatter(raw);
        if fm.is_unverified() {
            return Vec::new();
        }
        if let Some(id) = fm
            .fields
            .get("id")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            page_key = id.to_owned();
        }
        // Only honor explicit frontmatter `observed:` date (never file mtime).
        if let Some(obs) = fm
            .fields
            .get("observed")
            .and_then(|s| s.trim().get(..10))
            .filter(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
        {
            frontmatter_observed = Some(obs.to_owned());
        }

        let entity_kind = (goat2_memory::taxonomy::TaxonomyCategory::from_path(&hit.path)
            == Some(goat2_memory::taxonomy::TaxonomyCategory::Entity))
        .then(|| fm.kind().map(str::to_owned))
        .flatten()
        .filter(|k| k != "entity");
        let section_matches =
            find_matching_section_lines(raw, fm.body_start_offset, substantive_terms, |heading| {
                !shard || visible_entry(heading, project_hint, thread)
            });
        if !section_matches.is_empty() {
            let mut out = Vec::new();
            for m in section_matches {
                if m.is_history && !temporal_cue {
                    continue;
                }
                let mut score = hit.score;
                if let Some(pk) = project_hint
                    && hit.path == format!("projects/{pk}.md")
                {
                    score += 500;
                }
                score = apply_section_multiplier(score, hit.kind, m.is_history);
                let sec_hash = chunk_section_hash(m.section.as_deref(), &m.text);
                out.push(RecalledChunk {
                    chunk_key: (page_key.clone(), sec_hash),
                    scope: RecallScopeTag::Shared,
                    scope_label: "shared".to_owned(),
                    path: hit.path.clone(),
                    line: m.line,
                    section: m.section,
                    is_history: m.is_history,
                    observed_date: m.observed.or_else(|| frontmatter_observed.clone()),
                    superseded_date: m.superseded,
                    snippet: m.text,
                    revision: hit.revision.clone(),
                    score,
                    exact_match: hit.match_kind == MemoryMatchKind::Exact && m.exact_match,
                    match_kind: hit.match_kind,
                    semantic_cosine_bps,
                    source_label: None,
                    entity_kind: entity_kind.clone(),
                });
            }
            return out;
        }

        // Pure semantic Bekko hits have zero lexical token overlap with `substantive_terms`:
        // inspect the matched file around `hit.line` so `## History` temporal gating, `unverified`
        // suppression, section titles, and explicit `observed:` dates still work accurately!
        if let Some(m) = enrich_line_at(raw, fm.body_start_offset, hit.line) {
            if shard && !visible_entry(m.section.as_deref(), project_hint, thread) {
                return Vec::new();
            }
            if m.is_history && !temporal_cue {
                return Vec::new();
            }
            let mut score = hit.score;
            if let Some(pk) = project_hint
                && hit.path == format!("projects/{pk}.md")
            {
                score += 500;
            }
            score = apply_section_multiplier(score, hit.kind, m.is_history);
            let sec_hash = chunk_section_hash(m.section.as_deref(), &m.text);
            return vec![RecalledChunk {
                chunk_key: (page_key, sec_hash),
                scope: RecallScopeTag::Shared,
                scope_label: "shared".to_owned(),
                path: hit.path.clone(),
                line: m.line,
                section: m.section,
                is_history: m.is_history,
                observed_date: m.observed.or(frontmatter_observed),
                superseded_date: m.superseded,
                snippet: m.text,
                revision: hit.revision.clone(),
                score,
                exact_match: false,
                match_kind: hit.match_kind,
                semantic_cosine_bps,
                source_label: None,
                entity_kind,
            }];
        }
        // File was readable on disk, but the matched line was skipped (e.g. `provenance: unverified`).
        return Vec::new();
    }

    if shard {
        return Vec::new();
    }
    // Fallback when file isn't readable on disk (e.g. mock `TurnRecallBackend` in tests).
    // Still NEVER uses file mtime — only explicit `observed:` or inline ISO date in excerpt.
    let lower_excerpt = hit.excerpt.to_ascii_lowercase();
    let is_history = lower_excerpt.contains("superseded:") || lower_excerpt.contains("[history");
    if is_history && !temporal_cue {
        return Vec::new();
    }
    let observed_date = extract_attr(&hit.excerpt, "observed:")
        .or_else(|| extract_inline_iso_date(&hit.excerpt))
        .or(frontmatter_observed);
    let superseded_date = extract_attr(&hit.excerpt, "superseded:");
    let score = apply_section_multiplier(hit.score, hit.kind, is_history);
    let sec_hash = chunk_section_hash(None, &hit.excerpt);

    vec![RecalledChunk {
        chunk_key: (page_key, sec_hash),
        scope: RecallScopeTag::Shared,
        scope_label: "shared".to_owned(),
        path: hit.path.clone(),
        line: hit.line.max(1),
        section: None,
        is_history,
        observed_date,
        superseded_date,
        snippet: hit.excerpt.clone(),
        revision: hit.revision.clone(),
        score,
        exact_match: hit.match_kind == MemoryMatchKind::Exact,
        match_kind: hit.match_kind,
        semantic_cosine_bps,
        source_label: None,
        entity_kind: None,
    }]
}

/// Enriches a single line match (for pure semantic hits with zero lexical overlap) by locating
/// `target_line` (or the nearest following verified content line) and capturing its section,
/// `## History` classification, and explicit `observed:`/`superseded:` dates.
fn enrich_line_at(
    raw: &str,
    body_start_offset: usize,
    target_line: u32,
) -> Option<SectionLineMatch> {
    let target = target_line.max(1);
    let mut current_section: Option<String> = None;
    let mut in_history = false;
    let mut pending_observed: Option<String> = None;
    let mut pending_superseded: Option<String> = None;
    let mut skip_unverified = false;
    let mut fallback_before: Option<SectionLineMatch> = None;

    for (idx, line) in raw.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        if (line.as_ptr() as usize).saturating_sub(raw.as_ptr() as usize) < body_start_offset {
            continue;
        }
        let trimmed = line.trim();
        let lower_trimmed = trimmed.to_ascii_lowercase();
        if lower_trimmed.contains("provenance: unverified")
            || lower_trimmed.contains("provenance=unverified")
        {
            skip_unverified = true;
            continue;
        }
        if skip_unverified {
            if trimmed.is_empty()
                || trimmed.starts_with("<!-- mem:")
                || trimmed.starts_with("<!-- fact:")
                || trimmed.starts_with('#')
            {
                skip_unverified = false;
            } else {
                if line_no == target {
                    return None;
                }
                continue;
            }
        }
        if trimmed.is_empty() || trimmed == "---" {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let name = heading.trim().to_owned();
            in_history = name.eq_ignore_ascii_case("history");
            current_section = Some(name);
            pending_observed = None;
            pending_superseded = None;
            continue;
        }
        if trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
            if let Some(obs) = extract_attr(trimmed, "observed:") {
                pending_observed = Some(obs);
            }
            if let Some(sup) = extract_attr(trimmed, "superseded:") {
                pending_superseded = Some(sup);
            }
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }

        let obs = pending_observed
            .take()
            .or_else(|| extract_inline_iso_date(trimmed));
        let sup = pending_superseded.take();
        let cand = SectionLineMatch {
            line: line_no,
            section: current_section.clone(),
            is_history: in_history,
            observed: obs,
            superseded: sup,
            text: trimmed.to_owned(),
            exact_match: false,
            overlap: 0,
        };
        if line_no >= target {
            return Some(cand);
        }
        fallback_before = Some(cand);
    }

    fallback_before
}

struct SectionLineMatch {
    line: u32,
    section: Option<String>,
    is_history: bool,
    observed: Option<String>,
    superseded: Option<String>,
    text: String,
    exact_match: bool,
    overlap: usize,
}

fn find_matching_section_lines(
    raw: &str,
    body_start_offset: usize,
    substantive_terms: &[String],
    visible: impl Fn(Option<&str>) -> bool,
) -> Vec<SectionLineMatch> {
    let mut current_section: Option<String> = None;
    let mut in_history = false;
    let mut pending_observed: Option<String> = None;
    let mut pending_superseded: Option<String> = None;
    let mut skip_unverified = false;

    let mut best_current: Option<SectionLineMatch> = None;
    let mut best_history: Option<SectionLineMatch> = None;

    for (idx, line) in raw.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        if (line.as_ptr() as usize).saturating_sub(raw.as_ptr() as usize) < body_start_offset {
            continue;
        }
        let trimmed = line.trim();
        let lower_trimmed = trimmed.to_ascii_lowercase();
        if lower_trimmed.contains("provenance: unverified")
            || lower_trimmed.contains("provenance=unverified")
        {
            skip_unverified = true;
            continue;
        }
        if skip_unverified {
            if trimmed.is_empty()
                || trimmed.starts_with("<!-- mem:")
                || trimmed.starts_with("<!-- fact:")
                || trimmed.starts_with('#')
            {
                skip_unverified = false;
            } else {
                continue;
            }
        }
        if trimmed.is_empty() || trimmed == "---" {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let name = heading.trim().to_owned();
            in_history = name.eq_ignore_ascii_case("history");
            current_section = Some(name);
            pending_observed = None;
            pending_superseded = None;
            continue;
        }
        if trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
            if let Some(obs) = extract_attr(trimmed, "observed:") {
                pending_observed = Some(obs);
            }
            if let Some(sup) = extract_attr(trimmed, "superseded:") {
                pending_superseded = Some(sup);
            }
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }

        if !visible(current_section.as_deref()) {
            continue;
        }
        let stats = evaluate_term_matches(trimmed, substantive_terms);
        let obs = pending_observed
            .take()
            .or_else(|| extract_inline_iso_date(trimmed));
        let sup = pending_superseded.take();
        if stats.matched_total == 0 {
            continue;
        }
        let cand = SectionLineMatch {
            line: line_no,
            section: current_section.clone(),
            is_history: in_history,
            observed: obs,
            superseded: sup,
            text: trimmed.to_owned(),
            exact_match: stats.matched_specific > 0,
            overlap: stats.matched_specific * 3 + stats.matched_total,
        };
        let slot = if in_history {
            &mut best_history
        } else {
            &mut best_current
        };
        if slot.as_ref().is_none_or(|prev| {
            cand.overlap > prev.overlap || (cand.overlap == prev.overlap && cand.line > prev.line)
        }) {
            *slot = Some(cand);
        }
    }

    let mut out = Vec::new();
    if let Some(cur) = best_current {
        out.push(cur);
    }
    if let Some(hist) = best_history {
        out.push(hist);
    }
    out
}

fn apply_section_multiplier(score: i64, kind: MemoryFileKind, is_history: bool) -> i64 {
    if is_history {
        score / 2
    } else if kind == MemoryFileKind::Episodic {
        (score * 85) / 100
    } else {
        score
    }
}

pub(super) struct TermMatchStats {
    pub(super) matched_total: usize,
    pub(super) matched_specific: usize,
    pub(super) matched_high_signal_entity: bool,
}

pub(super) fn evaluate_term_matches(text: &str, substantive_terms: &[String]) -> TermMatchStats {
    let text_terms = crate::bot::notes::recall_terms(text);
    let norm_text: String = text.nfc().collect::<String>().to_lowercase();
    let mut matched_total = 0usize;
    let mut matched_specific = 0usize;
    let mut matched_high_signal_entity = false;

    for q in substantive_terms {
        let is_ko = q.chars().any(is_hangul_syllable);
        let q_len = q.chars().count();
        // Exact stem equality (no loose 4-char prefix matching across unrelated words!).
        let exact_token = text_terms.iter().any(|t| t == q);
        let exact_ko_substr = is_ko && q_len >= 2 && norm_text.contains(q.as_str());
        if exact_token || exact_ko_substr {
            matched_total += 1;
            if !is_generic_common_term(q) {
                matched_specific += 1;
                let is_identifier = q.contains('_')
                    || q.contains('-')
                    || q.contains('/')
                    || q.contains('.')
                    || q.contains(':');
                if is_ko || is_identifier {
                    matched_high_signal_entity = true;
                }
            }
        }
    }
    TermMatchStats {
        matched_total,
        matched_specific,
        matched_high_signal_entity,
    }
}
