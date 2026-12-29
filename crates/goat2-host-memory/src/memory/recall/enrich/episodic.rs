use std::path::Path;

use chrono::NaiveDate;
use goat2_contracts::MemoryMatchKind;
use goat2_contracts::limits::MEMORY_EPISODIC_SHARD_MAX_BYTES;
use goat2_memory::io::parse_frontmatter;
use goat2_memory::paths::resolve_no_symlinks;
use unicode_normalization::UnicodeNormalization;

use super::super::RecalledChunk;
use super::scan::{BodyLineState, LineStep, SectionLineMatch, evaluate_term_matches};
use super::scope::{safe_read_bounded_file, visible_entry, visible_jsonl_record};
use super::{
    EnrichCtx, SharedChunkParams, apply_section_multiplier, build_shared_chunk,
    enrich_single_markdown_doc,
};

/// Maximum number of per-device episodic shards read when resolving a virtual `episodic/YYYY-MM-DD.md` hit.
const MAX_VIRTUAL_EPISODIC_SHARDS: usize = 16;
/// Maximum total bytes read across all shards for a single virtual episodic date.
const MAX_VIRTUAL_EPISODIC_TOTAL_BYTES: usize = MEMORY_EPISODIC_SHARD_MAX_BYTES * 4;

/// Extracts `YYYY-MM-DD` when `path` is a virtual merged episodic path `episodic/YYYY-MM-DD.md`.
pub(super) fn virtual_episodic_date(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("episodic/")?.strip_suffix(".md")?;
    if rest.len() == 10
        && !rest.contains('/')
        && NaiveDate::parse_from_str(rest, "%Y-%m-%d").is_ok()
    {
        Some(rest)
    } else {
        None
    }
}

/// Extracts `YYYY-MM-DD` from either `episodic/YYYY-MM-DD.md` or `episodic/YYYY-MM-DD/<dev>.md`.
pub(super) fn episodic_path_date(path: &str) -> Option<String> {
    let rest = path.strip_prefix("episodic/")?;
    let date = rest
        .strip_suffix(".md")
        .filter(|d| !d.contains('/'))
        .or_else(|| rest.split('/').next())?;
    (date.len() == 10 && NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok())
        .then(|| date.to_owned())
}

/// Resolves virtual `episodic/YYYY-MM-DD.md` to its on-disk non-symlink per-device shard files
/// (`episodic/YYYY-MM-DD/*.md` and legacy `*.jsonl`), bounded by count and total byte budget.
fn read_virtual_episodic_shards(root: &Path, date: &str) -> Vec<(String, String)> {
    let dir_rel = Path::new("episodic").join(date);
    let Ok(dir_abs) = resolve_no_symlinks(root, &dir_rel) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir_abs) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !name.starts_with('.') && (name.ends_with(".md") || name.ends_with(".jsonl")) {
            names.push(name);
        }
    }
    names.sort();
    let mut out = Vec::new();
    let mut total_bytes = 0usize;
    for name in names.into_iter().take(MAX_VIRTUAL_EPISODIC_SHARDS) {
        let rel_path = format!("episodic/{date}/{name}");
        let Some(raw) =
            safe_read_bounded_file(root, Path::new(&rel_path), MEMORY_EPISODIC_SHARD_MAX_BYTES)
        else {
            continue;
        };
        if goat2_memory::episodic::is_pruned_stub(&raw) {
            continue;
        }
        total_bytes = total_bytes.saturating_add(raw.len());
        if total_bytes > MAX_VIRTUAL_EPISODIC_TOTAL_BYTES {
            break;
        }
        out.push((rel_path, raw));
    }
    out
}

/// Extracts `<!-- mem:<entry_id>` from a virtual merged episodic excerpt, if present.
fn extract_mem_id_from_excerpt(excerpt: &str) -> Option<String> {
    let start = excerpt.find("<!-- mem:")?;
    let rest = &excerpt[start + "<!-- mem:".len()..];
    let id = rest.split_whitespace().next()?.trim_end_matches("-->");
    (!id.is_empty()).then(|| id.to_owned())
}

/// Strips the virtual merged prefix `- [ts] (device) <!-- mem:... --> ` to recover raw bullet text.
fn strip_virtual_episodic_prefix(excerpt: &str) -> &str {
    if let Some(end) = excerpt.find("-->") {
        excerpt[end + 3..].trim()
    } else {
        excerpt.trim()
    }
}

pub(super) fn enrich_virtual_episodic_hit(
    memory_root: Option<&Path>,
    date: &str,
    ctx: &EnrichCtx<'_>,
) -> Vec<RecalledChunk> {
    let Some(root) = memory_root else {
        return Vec::new();
    };
    let shards = read_virtual_episodic_shards(root, date);
    if shards.is_empty() {
        return Vec::new();
    }
    let target_entry_id = extract_mem_id_from_excerpt(&ctx.hit.excerpt);
    let excerpt_body = strip_virtual_episodic_prefix(&ctx.hit.excerpt);
    let mut lexical_chunks = Vec::new();
    for (shard_path, raw) in &shards {
        if shard_path.ends_with(".jsonl") {
            lexical_chunks.extend(enrich_legacy_jsonl_shard(
                shard_path,
                raw,
                date,
                ctx,
                target_entry_id.as_deref(),
                excerpt_body,
            ));
        } else {
            lexical_chunks.extend(enrich_single_markdown_doc(
                shard_path, raw, ctx, true, false,
            ));
        }
    }
    if !lexical_chunks.is_empty() {
        return lexical_chunks;
    }
    // Pure semantic hit on virtual episodic path: locate the exact entry on disk and verify
    // visibility. Never run this fallback for lexical/FTS hits whose visible entries had no match.
    if ctx.hit.match_kind != MemoryMatchKind::Semantic && ctx.semantic_cosine_bps.is_none() {
        return Vec::new();
    }
    for (shard_path, raw) in &shards {
        if shard_path.ends_with(".jsonl") {
            continue;
        }
        if let Some(m) = find_virtual_semantic_match_in_shard(
            raw,
            target_entry_id.as_deref(),
            excerpt_body,
            ctx.authoritative_project,
            ctx.thread,
        ) {
            if m.is_history && !ctx.temporal_cue {
                continue;
            }
            let score = apply_section_multiplier(ctx.hit.score, ctx.hit.kind, m.is_history);
            return vec![build_shared_chunk(
                ctx,
                SharedChunkParams {
                    page_key: shard_path.clone(),
                    path: shard_path.clone(),
                    line: m.line,
                    section: m.section,
                    is_history: m.is_history,
                    observed_date: m.observed.or_else(|| Some(date.to_owned())),
                    superseded_date: m.superseded,
                    snippet: m.text,
                    score,
                    exact_match: false,
                    entity_kind: None,
                },
            )];
        }
    }
    Vec::new()
}

/// Locate a virtual semantic hit by entry ID or body in the real shard and apply
/// `visible_entry` to its heading and entry metadata.
fn find_virtual_semantic_match_in_shard(
    raw: &str,
    target_entry_id: Option<&str>,
    excerpt_body: &str,
    authoritative_project: Option<&str>,
    thread: Option<&str>,
) -> Option<SectionLineMatch> {
    let fm = parse_frontmatter(raw);
    if fm.is_unverified() {
        return None;
    }
    let norm_body: String = excerpt_body.nfc().collect::<String>().to_lowercase();
    let needle = norm_body.trim();
    let mut state = BodyLineState::new(true, false);
    let mut body_fallback: Option<SectionLineMatch> = None;

    for (idx, line) in raw.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        if (line.as_ptr() as usize).saturating_sub(raw.as_ptr() as usize) < fm.body_start_offset {
            continue;
        }
        if state.step(line) != LineStep::Content {
            continue;
        }
        if !visible_entry(
            state.current_section.as_deref(),
            state.current_meta.as_ref(),
            authoritative_project,
            thread,
        ) {
            continue;
        }
        let trimmed = line.trim();
        let obs = state.take_observed(trimmed);
        if let Some(tid) = target_entry_id
            && state
                .current_meta
                .as_ref()
                .and_then(|m| m.entry_id.as_deref())
                == Some(tid)
        {
            return Some(SectionLineMatch {
                line: line_no,
                section: state.current_section.clone(),
                entry_meta: state.current_meta.clone(),
                is_history: state.in_history,
                observed: obs,
                superseded: None,
                text: trimmed.to_owned(),
                exact_match: false,
                overlap: 0,
            });
        }
        if body_fallback.is_none() && needle.chars().count() >= 8 {
            let line_norm: String = trimmed
                .trim_start_matches("- ")
                .trim()
                .nfc()
                .collect::<String>()
                .to_lowercase();
            if line_norm.chars().count() >= 8
                && (line_norm.contains(needle) || needle.contains(line_norm.as_str()))
            {
                body_fallback = Some(SectionLineMatch {
                    line: line_no,
                    section: state.current_section.clone(),
                    entry_meta: state.current_meta.clone(),
                    is_history: state.in_history,
                    observed: obs,
                    superseded: None,
                    text: trimmed.to_owned(),
                    exact_match: false,
                    overlap: 0,
                });
            }
        }
    }
    body_fallback
}

fn enrich_legacy_jsonl_shard(
    doc_path: &str,
    raw: &str,
    date: &str,
    ctx: &EnrichCtx<'_>,
    target_entry_id: Option<&str>,
    excerpt_body: &str,
) -> Vec<RecalledChunk> {
    let allow_semantic =
        ctx.hit.match_kind == MemoryMatchKind::Semantic || ctx.semantic_cosine_bps.is_some();
    let norm_body: String = excerpt_body.nfc().collect::<String>().to_lowercase();
    let needle = norm_body.trim();
    let mut best_lexical: Option<(usize, u32, bool, String, Option<String>)> = None;
    let mut semantic_match: Option<(u32, String, Option<String>)> = None;

    for (idx, line) in raw.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let Ok(rec) = serde_json::from_str::<goat2_memory::episodic::EpisodicRecord>(line.trim())
        else {
            continue;
        };
        if !visible_jsonl_record(&rec, ctx.authoritative_project, ctx.thread) {
            continue;
        }
        let obs = rec
            .at
            .get(..10)
            .filter(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
            .map(str::to_owned)
            .or_else(|| Some(date.to_owned()));
        let stats = evaluate_term_matches(&rec.text, ctx.substantive_terms);
        if stats.matched_total > 0 {
            let overlap = stats.matched_specific * 3 + stats.matched_total;
            if best_lexical
                .as_ref()
                .is_none_or(|prev| overlap > prev.0 || (overlap == prev.0 && line_no > prev.1))
            {
                best_lexical = Some((overlap, line_no, stats.matched_specific > 0, rec.text, obs));
            }
        } else if allow_semantic && semantic_match.is_none() {
            let id_match = target_entry_id.is_some_and(|tid| rec.id == tid);
            let text_match = needle.chars().count() >= 8 && {
                let norm: String = rec.text.trim().nfc().collect::<String>().to_lowercase();
                norm.chars().count() >= 8
                    && (norm.contains(needle) || needle.contains(norm.as_str()))
            };
            if id_match || text_match {
                semantic_match = Some((line_no, rec.text, obs));
            }
        }
    }

    let matched = best_lexical
        .map(|(_, line_no, exact_match, text, obs)| {
            (
                line_no,
                ctx.hit.match_kind == MemoryMatchKind::Exact && exact_match,
                text,
                obs,
            )
        })
        .or_else(|| semantic_match.map(|(line_no, text, obs)| (line_no, false, text, obs)));

    let Some((line_no, exact_match, text, obs)) = matched else {
        return Vec::new();
    };
    let score = apply_section_multiplier(ctx.hit.score, ctx.hit.kind, false);
    vec![build_shared_chunk(
        ctx,
        SharedChunkParams {
            page_key: doc_path.to_owned(),
            path: doc_path.to_owned(),
            line: line_no,
            section: None,
            is_history: false,
            observed_date: obs,
            superseded_date: None,
            snippet: text,
            score,
            exact_match,
            entity_kind: None,
        },
    )]
}
