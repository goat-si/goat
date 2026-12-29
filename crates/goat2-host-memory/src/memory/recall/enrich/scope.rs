use std::path::Path;

use chrono::NaiveDate;
use goat2_contracts::MemoryFileKind;
use goat2_contracts::limits::MEMORY_PAGE_MAX_BYTES;
use goat2_memory::io::safe_read_to_string;
use goat2_memory::paths::resolve_no_symlinks;

/// A `cwd` basename may rank hits. Only `req.project_key` can establish project membership for
/// session, enrichment or episodic visibility checks.
pub(in super::super) fn resolve_project_hint(
    project_key: Option<&str>,
    cwd: Option<&str>,
) -> Option<String> {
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
pub(in super::super) fn is_excluded_shared_path(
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
pub(super) fn safe_read_bounded_file(root: &Path, rel: &Path, max_bytes: usize) -> Option<String> {
    let abs = resolve_no_symlinks(root, rel).ok()?;
    let meta = std::fs::symlink_metadata(&abs).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > max_bytes as u64 {
        return None;
    }
    safe_read_to_string(root, rel).ok().flatten()
}

pub(super) fn safe_read_bounded_page(root: &Path, rel: &Path) -> Option<String> {
    safe_read_bounded_file(root, rel, MEMORY_PAGE_MAX_BYTES)
}

pub(in super::super) fn in_session(path: &str, project: Option<&str>, thread: &str) -> bool {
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
pub(super) struct EpisodicEntryMeta {
    pub(super) entry_id: Option<String>,
    pub(super) scope: Option<String>,
    pub(super) path: Option<String>,
    pub(super) observed: Option<String>,
}

pub(super) fn parse_episodic_comment_meta(comment: &str) -> Option<EpisodicEntryMeta> {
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

// Daily shards span threads. Authorize from on-disk heading and entry metadata, never the shard
// path or index excerpt. Exclude bot scopes and paths. Project tags and project or thread paths
// restrict ownership even under shared scope. Without restrictions, shared/user entries cross
// threads. Thread or absent scope requires one matching thread ID.
pub(super) fn visible_entry(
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

    // Entry metadata can narrow but never widen a heading scope. Even matching projects must
    // honor thread restrictions.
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
pub(super) fn visible_jsonl_record(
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
