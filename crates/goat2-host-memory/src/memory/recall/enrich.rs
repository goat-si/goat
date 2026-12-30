//! Enriches shared search hits from their memory pages: section lines, history and observed dates,
//! term matching.

mod episodic;
mod scan;
mod scope;

use std::path::Path;

use chrono::NaiveDate;
use goat2_contracts::limits::MEMORY_EPISODIC_SHARD_MAX_BYTES;
use goat2_contracts::{MemoryFileKind, MemoryMatchKind};
use goat2_memory::io::parse_frontmatter;

use super::render::{chunk_section_hash, extract_attr, extract_inline_iso_date};
use super::{RecallScopeTag, RecallSearchHit, RecalledChunk};

use self::episodic::{enrich_virtual_episodic_hit, episodic_path_date, virtual_episodic_date};
use self::scan::{enrich_line_at, find_matching_section_lines};
use self::scope::{safe_read_bounded_file, safe_read_bounded_page, visible_entry};

pub(super) use self::scan::evaluate_term_matches;
pub(super) use self::scope::{in_session, is_excluded_shared_path, resolve_project_hint};

struct EnrichCtx<'a> {
    hit: &'a goat2_contracts::MemorySearchHit,
    semantic_cosine_bps: Option<u32>,
    substantive_terms: &'a [String],
    temporal_cue: bool,
    /// Authoritative project slug derived strictly from `req.project_key` (never `cwd` basename).
    authoritative_project: Option<&'a str>,
    thread: Option<&'a str>,
}

struct SharedChunkParams {
    page_key: String,
    path: String,
    line: u32,
    section: Option<String>,
    is_history: bool,
    observed_date: Option<String>,
    superseded_date: Option<String>,
    snippet: String,
    score: i64,
    exact_match: bool,
    entity_kind: Option<String>,
}

fn build_shared_chunk(ctx: &EnrichCtx<'_>, params: SharedChunkParams) -> RecalledChunk {
    let sec_hash = chunk_section_hash(params.section.as_deref(), &params.snippet);
    RecalledChunk {
        chunk_key: (params.page_key, sec_hash),
        scope: RecallScopeTag::Shared,
        scope_label: "shared".to_owned(),
        path: params.path,
        line: params.line,
        section: params.section,
        is_history: params.is_history,
        observed_date: params.observed_date,
        superseded_date: params.superseded_date,
        snippet: params.snippet,
        revision: ctx.hit.revision.clone(),
        score: params.score,
        exact_match: params.exact_match,
        match_kind: ctx.hit.match_kind,
        semantic_cosine_bps: ctx.semantic_cosine_bps,
        source_label: None,
        entity_kind: params.entity_kind,
    }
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

fn score_doc_match(ctx: &EnrichCtx<'_>, doc_path: &str, is_history: bool) -> i64 {
    let mut score = ctx.hit.score;
    if let Some(pk) = ctx.authoritative_project
        && doc_path == format!("projects/{pk}.md")
    {
        score += 500;
    }
    apply_section_multiplier(score, ctx.hit.kind, is_history)
}

fn enrich_single_markdown_doc(
    doc_path: &str,
    raw: &str,
    ctx: &EnrichCtx<'_>,
    shard: bool,
    allow_direct_line_fallback: bool,
) -> Vec<RecalledChunk> {
    let fm = parse_frontmatter(raw);
    if fm.is_unverified() {
        return Vec::new();
    }
    let mut page_key = doc_path.to_owned();
    if let Some(id) = fm
        .fields
        .get("id")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        page_key = id.to_owned();
    }
    // Only honor explicit frontmatter `observed:` date (or explicit episodic YYYY-MM-DD path date,
    // NEVER file mtime!).
    let mut frontmatter_observed: Option<String> = fm
        .fields
        .get("observed")
        .and_then(|s| s.trim().get(..10))
        .filter(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
        .map(str::to_owned);
    if shard && frontmatter_observed.is_none() {
        frontmatter_observed = episodic_path_date(doc_path);
    }

    let entity_kind = (goat2_memory::taxonomy::TaxonomyCategory::from_path(doc_path)
        == Some(goat2_memory::taxonomy::TaxonomyCategory::Entity))
    .then(|| fm.kind().map(str::to_owned))
    .flatten()
    .filter(|k| k != "entity");

    let section_matches = find_matching_section_lines(
        raw,
        fm.body_start_offset,
        ctx.substantive_terms,
        shard,
        |heading, meta| {
            !shard || visible_entry(heading, meta, ctx.authoritative_project, ctx.thread)
        },
    );
    if !section_matches.is_empty() {
        let mut out = Vec::new();
        for m in section_matches {
            if m.is_history && !ctx.temporal_cue {
                continue;
            }
            let score = score_doc_match(ctx, doc_path, m.is_history);
            out.push(build_shared_chunk(
                ctx,
                SharedChunkParams {
                    page_key: page_key.clone(),
                    path: doc_path.to_owned(),
                    line: m.line,
                    section: m.section,
                    is_history: m.is_history,
                    observed_date: m.observed.or_else(|| frontmatter_observed.clone()),
                    superseded_date: m.superseded,
                    snippet: m.text,
                    score,
                    exact_match: ctx.hit.match_kind == MemoryMatchKind::Exact && m.exact_match,
                    entity_kind: entity_kind.clone(),
                },
            ));
        }
        return out;
    }

    // Pure semantic Bekko hits have zero lexical token overlap with `substantive_terms`.
    if allow_direct_line_fallback
        && let Some(m) = enrich_line_at(raw, fm.body_start_offset, ctx.hit.line, shard)
    {
        if shard
            && !visible_entry(
                m.section.as_deref(),
                m.entry_meta.as_ref(),
                ctx.authoritative_project,
                ctx.thread,
            )
        {
            return Vec::new();
        }
        if m.is_history && !ctx.temporal_cue {
            return Vec::new();
        }
        let score = score_doc_match(ctx, doc_path, m.is_history);
        return vec![build_shared_chunk(
            ctx,
            SharedChunkParams {
                page_key,
                path: doc_path.to_owned(),
                line: m.line,
                section: m.section,
                is_history: m.is_history,
                observed_date: m.observed.or(frontmatter_observed),
                superseded_date: m.superseded,
                snippet: m.text,
                score,
                exact_match: false,
                entity_kind,
            },
        )];
    }

    Vec::new()
}

/// Read up to 64 KiB per page or 256 KiB per episodic shard on a blocking thread. Classify
/// Current/History and extract page ID and explicit dates, never mtime. Resolve virtual daily
/// pages against device Markdown or legacy JSONL shards. Fail closed on scope and use only
/// `req.project_key` for `authoritative_project`.
pub(super) fn enrich_shared_hit(
    memory_root: Option<&Path>,
    recall_hit: &RecallSearchHit,
    substantive_terms: &[String],
    temporal_cue: bool,
    authoritative_project: Option<&str>,
    thread: Option<&str>,
) -> Vec<RecalledChunk> {
    let hit = &recall_hit.hit;
    let ctx = EnrichCtx {
        hit,
        semantic_cosine_bps: recall_hit.semantic_cosine_bps,
        substantive_terms,
        temporal_cue,
        authoritative_project,
        thread,
    };
    let shard = hit.path.starts_with("episodic/");

    // Virtual episodic path `episodic/YYYY-MM-DD.md` -> resolve on-disk shards `episodic/YYYY-MM-DD/*.md`.
    if let Some(date) = virtual_episodic_date(&hit.path) {
        return enrich_virtual_episodic_hit(memory_root, date, &ctx);
    }

    let raw_doc = memory_root.and_then(|root| {
        if shard {
            safe_read_bounded_file(root, Path::new(&hit.path), MEMORY_EPISODIC_SHARD_MAX_BYTES)
                .filter(|raw| !goat2_memory::episodic::is_pruned_stub(raw))
        } else {
            safe_read_bounded_page(root, Path::new(&hit.path))
        }
    });

    if let Some(raw) = raw_doc.as_deref() {
        return enrich_single_markdown_doc(&hit.path, raw, &ctx, shard, true);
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
    let observed_date =
        extract_attr(&hit.excerpt, "observed:").or_else(|| extract_inline_iso_date(&hit.excerpt));
    let superseded_date = extract_attr(&hit.excerpt, "superseded:");
    let score = apply_section_multiplier(hit.score, hit.kind, is_history);

    vec![build_shared_chunk(
        &ctx,
        SharedChunkParams {
            page_key: hit.path.clone(),
            path: hit.path.clone(),
            line: hit.line.max(1),
            section: None,
            is_history,
            observed_date,
            superseded_date,
            snippet: hit.excerpt.clone(),
            score,
            exact_match: hit.match_kind == MemoryMatchKind::Exact,
            entity_kind: None,
        },
    )]
}
