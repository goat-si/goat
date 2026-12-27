//! Enriches shared search hits from their memory pages: section lines, history and observed dates,
//! term matching.

use std::path::Path;
use unicode_normalization::UnicodeNormalization;

use chrono::NaiveDate;
use goat2_contracts::limits::{MEMORY_EPISODIC_SHARD_MAX_BYTES, MEMORY_PAGE_MAX_BYTES};
use goat2_contracts::{MemoryFileKind, MemoryMatchKind};
use goat2_memory::io::{parse_frontmatter, safe_read_to_string};
use goat2_memory::paths::resolve_no_symlinks;

use super::render::{
    chunk_section_hash, extract_attr, extract_inline_iso_date, is_hangul_syllable,
};
use super::terms::is_generic_common_term;
use super::{RecallScopeTag, RecallSearchHit, RecalledChunk};

/// Maximum number of per-device episodic shards read when resolving a virtual `episodic/YYYY-MM-DD.md` hit.
const MAX_VIRTUAL_EPISODIC_SHARDS: usize = 16;
/// Maximum total bytes read across all shards for a single virtual episodic date.
const MAX_VIRTUAL_EPISODIC_TOTAL_BYTES: usize = MEMORY_EPISODIC_SHARD_MAX_BYTES * 4;

/// Derives an optional project hint from `project_key` or the `cwd` basename for search ranking
/// metadata ONLY. Callers MUST NEVER pass a `cwd`-derived hint into `in_session`,
/// `enrich_shared_hit`, or episodic visibility checks (use authoritative `req.project_key` only).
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

/// Safely reads a memory file up to `max_bytes` (refusing symlinks and oversized files).
fn safe_read_bounded_file(root: &Path, rel: &Path, max_bytes: usize) -> Option<String> {
    let abs = resolve_no_symlinks(root, rel).ok()?;
    let meta = std::fs::symlink_metadata(&abs).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > max_bytes as u64 {
        return None;
    }
    safe_read_to_string(root, rel).ok().flatten()
}

fn safe_read_bounded_page(root: &Path, rel: &Path) -> Option<String> {
    safe_read_bounded_file(root, rel, MEMORY_PAGE_MAX_BYTES)
}

/// Extracts `YYYY-MM-DD` when `path` is a virtual merged episodic path `episodic/YYYY-MM-DD.md`.
fn virtual_episodic_date(path: &str) -> Option<&str> {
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
fn episodic_path_date(path: &str) -> Option<String> {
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

fn clean_meta_token(tok: &str) -> &str {
    tok.trim_matches(|c: char| c == '·' || c == ',' || c == ';')
}

fn project_owner_from_path(path: &str) -> Option<String> {
    let trimmed = path.trim();
    if !trimmed.starts_with("projects/") {
        return None;
    }
    let root = goat2_memory::parts::page_family_root(trimmed);
    let slug = root.strip_prefix("projects/")?.strip_suffix(".md")?;
    (!slug.is_empty() && !slug.contains('/')).then(|| slug.to_owned())
}

fn thread_owner_from_path(path: &str) -> Option<String> {
    let trimmed = path.trim();
    let slug = trimmed.strip_prefix("threads/")?.strip_suffix(".md")?;
    (!slug.is_empty() && !slug.contains('/')).then(|| slug.to_owned())
}

#[derive(Debug, Default, Clone)]
struct EpisodicEntryMeta {
    entry_id: Option<String>,
    scope: Option<String>,
    path: Option<String>,
    observed: Option<String>,
}

fn parse_episodic_comment_meta(comment: &str) -> Option<EpisodicEntryMeta> {
    let inner = comment
        .trim()
        .strip_prefix("<!--")?
        .strip_suffix("-->")?
        .trim();
    let mut meta = EpisodicEntryMeta::default();
    let mut saw_episodic_marker = false;
    for tok in inner.split_whitespace() {
        let tok = clean_meta_token(tok);
        if let Some(v) = tok.strip_prefix("e:") {
            if !v.is_empty() {
                meta.entry_id = Some(v.to_owned());
                saw_episodic_marker = true;
            }
        } else if let Some(v) = tok.strip_prefix("scope:") {
            if !v.is_empty() {
                meta.scope = Some(v.to_owned());
                saw_episodic_marker = true;
            }
        } else if let Some(v) = tok.strip_prefix("path:") {
            if !v.is_empty() {
                meta.path = Some(v.to_owned());
                saw_episodic_marker = true;
            }
        } else if let Some(day) = tok.strip_prefix("observed:").and_then(|v| v.get(..10))
            && NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok()
        {
            meta.observed = Some(day.to_owned());
        }
    }
    saw_episodic_marker.then_some(meta)
}

// A daily shard is shared across threads. Its path and an index excerpt cannot establish
// ownership. Enforce fail-closed scope isolation from the real on-disk heading + entry metadata:
// 1. Bot-scoped or `bots/` paths are never visible in shared recall.
// 2. Any `project:<owner>` or `path:projects/<owner>[/...]` restricts visibility strictly to that
//    project (never falling through to `scope:shared`).
// 3. Any `path:threads/<id>.md` restricts visibility strictly to that thread.
// 4. `scope:shared` / `scope:user` (with no project/thread/bot restriction) is visible across
//    threads; `scope:thread` or absent scope requires a single matching `thread:<id>`.
fn visible_entry(
    section: Option<&str>,
    entry_meta: Option<&EpisodicEntryMeta>,
    project: Option<&str>,
    thread: Option<&str>,
) -> bool {
    let mut heading_projects: Vec<String> = Vec::new();
    let mut heading_threads: Vec<String> = Vec::new();
    let mut heading_scope: Option<String> = None;
    let mut path_tokens: Vec<String> = Vec::new();

    if let Some(sec) = section {
        for raw_tok in sec.split_whitespace() {
            let tok = clean_meta_token(raw_tok);
            if let Some(p) = tok.strip_prefix("project:") {
                if p.is_empty() {
                    return false;
                }
                heading_projects.push(p.to_owned());
            } else if let Some(t) = tok.strip_prefix("thread:") {
                if t.is_empty() {
                    return false;
                }
                heading_threads.push(t.to_owned());
            } else if let Some(s) = tok.strip_prefix("scope:") {
                if !s.is_empty() {
                    heading_scope = Some(s.to_owned());
                }
            } else if let Some(p) = tok.strip_prefix("path:") {
                if !p.is_empty() {
                    path_tokens.push(p.to_owned());
                }
            } else if tok.starts_with("bot:") {
                return false;
            }
        }
    }
    if let Some(p) = entry_meta.and_then(|m| m.path.as_deref()) {
        path_tokens.push(p.to_owned());
    }

    let effective_scope = entry_meta
        .and_then(|m| m.scope.as_deref())
        .or(heading_scope.as_deref());

    // 1. Deny any bot-private scope or path in shared recall (either heading OR comment).
    let is_bot_scope = |s: &str| s == "bot" || s.starts_with("bot:");
    if heading_scope.as_deref().is_some_and(is_bot_scope)
        || entry_meta
            .and_then(|m| m.scope.as_deref())
            .is_some_and(is_bot_scope)
        || path_tokens.iter().any(|p| p.starts_with("bots/"))
    {
        return false;
    }

    // 2. Project tags or `path:projects/...` always lock visibility strictly to that project.
    let mut project_owners = heading_projects;
    for p in &path_tokens {
        if p.starts_with("projects/") {
            let Some(owner) = project_owner_from_path(p) else {
                return false;
            };
            project_owners.push(owner);
        }
    }
    if !project_owners.is_empty() {
        let first = &project_owners[0];
        if project_owners.iter().any(|o| o != first) || project != Some(first.as_str()) {
            return false;
        }
    } else if heading_scope.as_deref() == Some("project")
        || entry_meta.and_then(|m| m.scope.as_deref()) == Some("project")
    {
        return false;
    }

    // 3. `path:threads/<tid>.md` locks visibility strictly to that thread.
    for p in &path_tokens {
        if p.starts_with("threads/") {
            let Some(owner_tid) = thread_owner_from_path(p) else {
                return false;
            };
            if thread != Some(owner_tid.as_str()) {
                return false;
            }
        }
    }

    // 4. Monotonic scope resolution: an entry comment can narrow a heading scope, never loosen a
    //    stricter heading scope (e.g. `scope:thread` or unknown heading scope cannot be widened to
    //    `shared`). In its own project an entry is visible unless a scope narrows it to a thread.
    let in_project = !project_owners.is_empty();
    let in_thread = heading_threads.len() == 1 && thread == Some(heading_threads[0].as_str());
    let allows = |scope: Option<&str>| match scope {
        Some("shared" | "user") => true,
        Some("project") => in_project,
        Some("thread") => in_thread,
        Some(_) => false,
        None => in_project || in_thread,
    };
    heading_scope.as_deref().is_none_or(|s| allows(Some(s))) && allows(effective_scope)
}

/// Checks visibility of a legacy `.jsonl` `EpisodicRecord` using the same fail-closed scope rules.
fn visible_jsonl_record(
    rec: &goat2_memory::episodic::EpisodicRecord,
    project: Option<&str>,
    thread: Option<&str>,
) -> bool {
    let scope = rec.scope.trim();
    if scope == "bot" || scope.starts_with("bot:") {
        return false;
    }
    let mut in_project = false;
    if let Some(ref p) = rec.path {
        if p.starts_with("bots/") {
            return false;
        }
        if p.starts_with("projects/") {
            if project_owner_from_path(p).is_none_or(|owner| project != Some(owner.as_str())) {
                return false;
            }
            in_project = true;
        }
        if p.starts_with("threads/")
            && thread_owner_from_path(p).is_none_or(|tid| thread != Some(tid.as_str()))
        {
            return false;
        }
    }
    match scope {
        "shared" | "user" => true,
        "project" => in_project,
        "thread" => rec
            .source_id
            .as_deref()
            .is_some_and(|tid| !tid.is_empty() && thread == Some(tid)),
        _ => false,
    }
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

struct EnrichCtx<'a> {
    hit: &'a goat2_contracts::MemorySearchHit,
    semantic_cosine_bps: Option<u32>,
    substantive_terms: &'a [String],
    temporal_cue: bool,
    /// Authoritative project slug derived strictly from `req.project_key` (never `cwd` basename).
    authoritative_project: Option<&'a str>,
    thread: Option<&'a str>,
}

fn enrich_single_markdown_doc(
    doc_path: &str,
    raw: &str,
    ctx: &EnrichCtx<'_>,
    shard: bool,
    allow_direct_line_fallback: bool,
) -> Vec<RecalledChunk> {
    let hit = ctx.hit;
    let semantic_cosine_bps = ctx.semantic_cosine_bps;
    let substantive_terms = ctx.substantive_terms;
    let temporal_cue = ctx.temporal_cue;
    let authoritative_project = ctx.authoritative_project;
    let thread = ctx.thread;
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
        substantive_terms,
        shard,
        |heading, meta| !shard || visible_entry(heading, meta, authoritative_project, thread),
    );
    if !section_matches.is_empty() {
        let mut out = Vec::new();
        for m in section_matches {
            if m.is_history && !temporal_cue {
                continue;
            }
            let mut score = hit.score;
            if let Some(pk) = authoritative_project
                && doc_path == format!("projects/{pk}.md")
            {
                score += 500;
            }
            score = apply_section_multiplier(score, hit.kind, m.is_history);
            let sec_hash = chunk_section_hash(m.section.as_deref(), &m.text);
            out.push(RecalledChunk {
                chunk_key: (page_key.clone(), sec_hash),
                scope: RecallScopeTag::Shared,
                scope_label: "shared".to_owned(),
                path: doc_path.to_owned(),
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

    // Pure semantic Bekko hits have zero lexical token overlap with `substantive_terms`.
    if allow_direct_line_fallback
        && let Some(m) = enrich_line_at(raw, fm.body_start_offset, hit.line, shard)
    {
        if shard
            && !visible_entry(
                m.section.as_deref(),
                m.entry_meta.as_ref(),
                authoritative_project,
                thread,
            )
        {
            return Vec::new();
        }
        if m.is_history && !temporal_cue {
            return Vec::new();
        }
        let mut score = hit.score;
        if let Some(pk) = authoritative_project
            && doc_path == format!("projects/{pk}.md")
        {
            score += 500;
        }
        score = apply_section_multiplier(score, hit.kind, m.is_history);
        let sec_hash = chunk_section_hash(m.section.as_deref(), &m.text);
        return vec![RecalledChunk {
            chunk_key: (page_key, sec_hash),
            scope: RecallScopeTag::Shared,
            scope_label: "shared".to_owned(),
            path: doc_path.to_owned(),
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

    Vec::new()
}

/// Resolves a pure-semantic hit on virtual `episodic/YYYY-MM-DD.md` by locating the referenced
/// entry (`<!-- mem:<entry_id>` or excerpt body) in the on-disk shard while enforcing
/// `visible_entry` on its real disk heading + entry metadata.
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
    let mut current_section: Option<String> = None;
    let mut current_meta: Option<EpisodicEntryMeta> = None;
    let mut in_history = false;
    let mut skip_unverified = false;
    let mut body_fallback: Option<SectionLineMatch> = None;

    for (idx, line) in raw.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        if (line.as_ptr() as usize).saturating_sub(raw.as_ptr() as usize) < fm.body_start_offset {
            continue;
        }
        let unindented = !line.starts_with(char::is_whitespace);
        let trimmed = line.trim();
        let lower_trimmed = trimmed.to_ascii_lowercase();
        if unindented
            && (lower_trimmed.contains("provenance: unverified")
                || lower_trimmed.contains("provenance=unverified"))
        {
            skip_unverified = true;
            continue;
        }
        if skip_unverified {
            if trimmed.is_empty()
                || (unindented
                    && (trimmed.starts_with("<!-- e:")
                        || trimmed.starts_with("<!-- mem:")
                        || trimmed.starts_with("<!-- fact:")
                        || trimmed.starts_with('#')))
            {
                skip_unverified = false;
            } else {
                continue;
            }
        }
        if trimmed.is_empty() || (unindented && trimmed == "---") {
            continue;
        }
        if unindented && let Some(heading) = trimmed.strip_prefix("## ") {
            let name = heading.trim().to_owned();
            in_history = name.eq_ignore_ascii_case("history");
            current_section = Some(name);
            current_meta = None;
            continue;
        }
        if unindented && trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
            if let Some(meta) = parse_episodic_comment_meta(trimmed) {
                current_meta = Some(meta);
            }
            continue;
        }
        if unindented && trimmed.starts_with('#') {
            continue;
        }
        if !visible_entry(
            current_section.as_deref(),
            current_meta.as_ref(),
            authoritative_project,
            thread,
        ) {
            continue;
        }
        let obs = current_meta
            .as_ref()
            .and_then(|m| m.observed.clone())
            .or_else(|| extract_inline_iso_date(trimmed));
        if let Some(tid) = target_entry_id
            && current_meta.as_ref().and_then(|m| m.entry_id.as_deref()) == Some(tid)
        {
            return Some(SectionLineMatch {
                line: line_no,
                section: current_section.clone(),
                entry_meta: current_meta.clone(),
                is_history: in_history,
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
                    section: current_section.clone(),
                    entry_meta: current_meta.clone(),
                    is_history: in_history,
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
    let hit = ctx.hit;
    let semantic_cosine_bps = ctx.semantic_cosine_bps;
    let substantive_terms = ctx.substantive_terms;
    let authoritative_project = ctx.authoritative_project;
    let thread = ctx.thread;
    let allow_semantic =
        hit.match_kind == MemoryMatchKind::Semantic || semantic_cosine_bps.is_some();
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
        if !visible_jsonl_record(&rec, authoritative_project, thread) {
            continue;
        }
        let obs = rec
            .at
            .get(..10)
            .filter(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
            .map(str::to_owned)
            .or_else(|| Some(date.to_owned()));
        let stats = evaluate_term_matches(&rec.text, substantive_terms);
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

    if let Some((_, line_no, exact_match, text, obs)) = best_lexical {
        let score = apply_section_multiplier(hit.score, hit.kind, false);
        let sec_hash = chunk_section_hash(None, &text);
        return vec![RecalledChunk {
            chunk_key: (doc_path.to_owned(), sec_hash),
            scope: RecallScopeTag::Shared,
            scope_label: "shared".to_owned(),
            path: doc_path.to_owned(),
            line: line_no,
            section: None,
            is_history: false,
            observed_date: obs,
            superseded_date: None,
            snippet: text,
            revision: hit.revision.clone(),
            score,
            exact_match: hit.match_kind == MemoryMatchKind::Exact && exact_match,
            match_kind: hit.match_kind,
            semantic_cosine_bps,
            source_label: None,
            entity_kind: None,
        }];
    }
    if let Some((line_no, text, obs)) = semantic_match {
        let score = apply_section_multiplier(hit.score, hit.kind, false);
        let sec_hash = chunk_section_hash(None, &text);
        return vec![RecalledChunk {
            chunk_key: (doc_path.to_owned(), sec_hash),
            scope: RecallScopeTag::Shared,
            scope_label: "shared".to_owned(),
            path: doc_path.to_owned(),
            line: line_no,
            section: None,
            is_history: false,
            observed_date: obs,
            superseded_date: None,
            snippet: text,
            revision: hit.revision.clone(),
            score,
            exact_match: false,
            match_kind: hit.match_kind,
            semantic_cosine_bps,
            source_label: None,
            entity_kind: None,
        }];
    }
    Vec::new()
}

/// Inspects the matched file (on a blocking thread, bounded to 64 KiB for regular pages and
/// 256 KiB per shard for episodic shards) to classify `## Current` vs `## History`, extract
/// frontmatter `id` and explicit `observed:` dates (NEVER file mtime!).
///
/// Virtual merged episodic paths (`episodic/YYYY-MM-DD.md`) are resolved against their on-disk
/// per-device shards (`episodic/YYYY-MM-DD/*.md` and legacy `*.jsonl`) with fail-closed scope
/// isolation. `authoritative_project` MUST come strictly from `req.project_key` (never from a
/// `cwd` basename hint).
pub(super) fn enrich_shared_hit(
    memory_root: Option<&Path>,
    recall_hit: &RecallSearchHit,
    substantive_terms: &[String],
    temporal_cue: bool,
    authoritative_project: Option<&str>,
    thread: Option<&str>,
) -> Vec<RecalledChunk> {
    let hit = &recall_hit.hit;
    let semantic_cosine_bps = recall_hit.semantic_cosine_bps;
    let ctx = EnrichCtx {
        hit,
        semantic_cosine_bps,
        substantive_terms,
        temporal_cue,
        authoritative_project,
        thread,
    };
    let shard = hit.path.starts_with("episodic/");

    // Virtual episodic path `episodic/YYYY-MM-DD.md` -> resolve on-disk shards `episodic/YYYY-MM-DD/*.md`.
    if let Some(date) = virtual_episodic_date(&hit.path) {
        let Some(root) = memory_root else {
            return Vec::new();
        };
        let shards = read_virtual_episodic_shards(root, date);
        if shards.is_empty() {
            return Vec::new();
        }
        let target_entry_id = extract_mem_id_from_excerpt(&hit.excerpt);
        let excerpt_body = strip_virtual_episodic_prefix(&hit.excerpt);
        let mut lexical_chunks = Vec::new();
        for (shard_path, raw) in &shards {
            if shard_path.ends_with(".jsonl") {
                lexical_chunks.extend(enrich_legacy_jsonl_shard(
                    shard_path,
                    raw,
                    date,
                    &ctx,
                    target_entry_id.as_deref(),
                    excerpt_body,
                ));
            } else {
                lexical_chunks.extend(enrich_single_markdown_doc(
                    shard_path, raw, &ctx, true, false,
                ));
            }
        }
        if !lexical_chunks.is_empty() {
            return lexical_chunks;
        }
        // Pure semantic hit on virtual episodic path: locate the exact entry on disk and verify
        // visibility. Never run this fallback for lexical/FTS hits whose visible entries had no match.
        if hit.match_kind != MemoryMatchKind::Semantic && semantic_cosine_bps.is_none() {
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
                authoritative_project,
                thread,
            ) {
                if m.is_history && !temporal_cue {
                    continue;
                }
                let score = apply_section_multiplier(hit.score, hit.kind, m.is_history);
                let sec_hash = chunk_section_hash(m.section.as_deref(), &m.text);
                return vec![RecalledChunk {
                    chunk_key: (shard_path.clone(), sec_hash),
                    scope: RecallScopeTag::Shared,
                    scope_label: "shared".to_owned(),
                    path: shard_path.clone(),
                    line: m.line,
                    section: m.section,
                    is_history: m.is_history,
                    observed_date: m.observed.or_else(|| Some(date.to_owned())),
                    superseded_date: m.superseded,
                    snippet: m.text,
                    revision: hit.revision.clone(),
                    score,
                    exact_match: false,
                    match_kind: hit.match_kind,
                    semantic_cosine_bps,
                    source_label: None,
                    entity_kind: None,
                }];
            }
        }
        return Vec::new();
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
    let page_key = hit.path.clone();
    let lower_excerpt = hit.excerpt.to_ascii_lowercase();
    let is_history = lower_excerpt.contains("superseded:") || lower_excerpt.contains("[history");
    if is_history && !temporal_cue {
        return Vec::new();
    }
    let observed_date =
        extract_attr(&hit.excerpt, "observed:").or_else(|| extract_inline_iso_date(&hit.excerpt));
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
    is_shard: bool,
) -> Option<SectionLineMatch> {
    let target = target_line.max(1);
    let mut current_section: Option<String> = None;
    let mut current_meta: Option<EpisodicEntryMeta> = None;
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
        let structural_ok = !is_shard || !line.starts_with(char::is_whitespace);
        let trimmed = line.trim();
        let lower_trimmed = trimmed.to_ascii_lowercase();
        if structural_ok
            && (lower_trimmed.contains("provenance: unverified")
                || lower_trimmed.contains("provenance=unverified"))
        {
            skip_unverified = true;
            continue;
        }
        if skip_unverified {
            if trimmed.is_empty()
                || (structural_ok
                    && (trimmed.starts_with("<!-- e:")
                        || trimmed.starts_with("<!-- mem:")
                        || trimmed.starts_with("<!-- fact:")
                        || trimmed.starts_with('#')))
            {
                skip_unverified = false;
            } else {
                if line_no == target {
                    return None;
                }
                continue;
            }
        }
        if trimmed.is_empty() || (structural_ok && trimmed == "---") {
            continue;
        }
        if structural_ok && let Some(heading) = trimmed.strip_prefix("## ") {
            let name = heading.trim().to_owned();
            in_history = name.eq_ignore_ascii_case("history");
            current_section = Some(name);
            current_meta = None;
            pending_observed = None;
            pending_superseded = None;
            continue;
        }
        if structural_ok && trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
            if let Some(meta) = parse_episodic_comment_meta(trimmed) {
                current_meta = Some(meta);
            }
            if let Some(obs) = extract_attr(trimmed, "observed:") {
                pending_observed = Some(obs);
            }
            if let Some(sup) = extract_attr(trimmed, "superseded:") {
                pending_superseded = Some(sup);
            }
            continue;
        }
        if structural_ok && trimmed.starts_with('#') {
            continue;
        }

        let obs = pending_observed
            .take()
            .or_else(|| current_meta.as_ref().and_then(|m| m.observed.clone()))
            .or_else(|| extract_inline_iso_date(trimmed));
        let sup = pending_superseded.take();
        let cand = SectionLineMatch {
            line: line_no,
            section: current_section.clone(),
            entry_meta: current_meta.clone(),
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
    entry_meta: Option<EpisodicEntryMeta>,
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
    is_shard: bool,
    visible: impl Fn(Option<&str>, Option<&EpisodicEntryMeta>) -> bool,
) -> Vec<SectionLineMatch> {
    let mut current_section: Option<String> = None;
    let mut current_meta: Option<EpisodicEntryMeta> = None;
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
        let structural_ok = !is_shard || !line.starts_with(char::is_whitespace);
        let trimmed = line.trim();
        let lower_trimmed = trimmed.to_ascii_lowercase();
        if structural_ok
            && (lower_trimmed.contains("provenance: unverified")
                || lower_trimmed.contains("provenance=unverified"))
        {
            skip_unverified = true;
            continue;
        }
        if skip_unverified {
            if trimmed.is_empty()
                || (structural_ok
                    && (trimmed.starts_with("<!-- e:")
                        || trimmed.starts_with("<!-- mem:")
                        || trimmed.starts_with("<!-- fact:")
                        || trimmed.starts_with('#')))
            {
                skip_unverified = false;
            } else {
                continue;
            }
        }
        if trimmed.is_empty() || (structural_ok && trimmed == "---") {
            continue;
        }
        if structural_ok && let Some(heading) = trimmed.strip_prefix("## ") {
            let name = heading.trim().to_owned();
            in_history = name.eq_ignore_ascii_case("history");
            current_section = Some(name);
            current_meta = None;
            pending_observed = None;
            pending_superseded = None;
            continue;
        }
        if structural_ok && trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
            if let Some(meta) = parse_episodic_comment_meta(trimmed) {
                current_meta = Some(meta);
            }
            if let Some(obs) = extract_attr(trimmed, "observed:") {
                pending_observed = Some(obs);
            }
            if let Some(sup) = extract_attr(trimmed, "superseded:") {
                pending_superseded = Some(sup);
            }
            continue;
        }
        if structural_ok && trimmed.starts_with('#') {
            continue;
        }

        if !visible(current_section.as_deref(), current_meta.as_ref()) {
            continue;
        }
        let stats = evaluate_term_matches(trimmed, substantive_terms);
        let obs = pending_observed
            .take()
            .or_else(|| current_meta.as_ref().and_then(|m| m.observed.clone()))
            .or_else(|| extract_inline_iso_date(trimmed));
        let sup = pending_superseded.take();
        if stats.matched_total == 0 {
            continue;
        }
        let cand = SectionLineMatch {
            line: line_no,
            section: current_section.clone(),
            entry_meta: current_meta.clone(),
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
