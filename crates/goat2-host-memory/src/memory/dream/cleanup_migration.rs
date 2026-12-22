//! One-time idempotent existing-user store cleanup migration (`cleanupMigrationVersion: 0 -> 1`).
//!
//! Users who ran pre-20261212.2 Tier 0 Dreaming may have polluted memory stores (`USER.md` with
//! `"2."` / assistant status snippets, `playbooks/할-수-있.md`, duplicate `<!-- fact:--------- -->`
//! bullets in `projects/*.md`, or permanent rules misfiled in `tasks/open.md`) while their
//! `.dream/cursor.json` already shows `completedSessionsSinceDream == 0`.
//!
//! This module provides:
//! 1. Detection of legacy pollution and one-time trigger gating (`cleanupMigrationVersion < 1`).
//! 2. Safe deterministic pre-cleanup (re-keying broken dash-only `fact:---` markers + collapsing
//!    ONLY exact duplicate bullets + removing provably broken dream-owned `USER.md` fragments)
//!    that runs for every user including offline/Tier 0.
//! 3. Strict predicates (`is_obviously_broken_dream_fragment`) shared with the Claim Gate so
//!    cleanup/relocation passes without ever weakening protection of genuine user facts.

use super::*;

/// Current one-time store cleanup migration version persisted in `.dream/cursor.json`.
pub const DREAM_CLEANUP_MIGRATION_VERSION: u32 = 1;

/// Returns `true` when an HTML comment line is a broken dash-only fact marker emitted by older
/// ASCII-only slugifiers on non-ASCII (e.g. Korean) facts: `<!-- fact:--------- ... -->`.
pub fn is_broken_dash_fact_marker(line: &str) -> bool {
    let trimmed = line.trim();
    let Some(rest) = trimmed.strip_prefix("<!-- fact:") else {
        return false;
    };
    let key = rest
        .split(|c: char| c.is_whitespace() || c == '>')
        .next()
        .unwrap_or("")
        .trim_end_matches("--");
    !key.is_empty() && key.bytes().all(|b| b == b'-')
}

/// Returns `true` strictly for obviously broken dream-owned fragments (e.g. `"2."`, `"1)"`, empty
/// colon stubs, lone headings, or assistant status narration) that never constitute a durable user
/// fact. Genuine user facts always return `false`.
pub fn is_obviously_broken_dream_fragment(raw_bullet: &str) -> bool {
    let body = strip_leading_date_tag(strip_bullet_prefix(raw_bullet.trim())).trim();
    if body.is_empty() {
        return true;
    }
    let char_count = body.chars().count();
    let has_letter = body.chars().any(char::is_alphabetic);
    if !has_letter && char_count <= 4 {
        return true;
    }
    // Lone numbered-list prefix like "2." or "3)" or empty markdown heading/colon stub.
    if body.starts_with('#') && char_count <= 24 {
        return true;
    }
    if body.ends_with(':') && char_count <= 14 {
        return true;
    }
    let lower = body.to_ascii_lowercase();
    const ASSISTANT_STATUS_PREFIXES: &[&str] = &[
        "i'll ",
        "i will ",
        "let me ",
        "checking ",
        "looking at ",
        "now i'll ",
        "sure, i",
        "확인하겠습니다",
        "확인해 보겠습니다",
        "진행하겠습니다",
        "살펴보겠습니다",
        "읽어보겠습니다",
        "수정하겠습니다",
        "완료했습니다",
        "알겠습니다",
    ];
    ASSISTANT_STATUS_PREFIXES
        .iter()
        .any(|p| lower.starts_with(p))
}

/// Computes a stable Unicode/hash fact key to replace broken dash-only `fact:---------` markers.
fn rekey_broken_fact_comment(comment_line: &str, bullet_line: &str) -> String {
    let body = strip_leading_date_tag(strip_bullet_prefix(bullet_line.trim())).trim();
    let digest = sha256_str_hex(&normalize_for_dedup(body));
    let short_hash = &digest[..12];
    let slug: String = body
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-')
        .take(24)
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .collect();
    let cleaned_slug = slug.trim_matches('-');
    let new_key = if cleaned_slug.is_empty() {
        format!("u-{short_hash}")
    } else {
        format!("{cleaned_slug}-{short_hash}")
    };

    let trimmed = comment_line.trim();
    if let Some(rest) = trimmed.strip_prefix("<!-- fact:") {
        let after_key = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .map_or(" -->", |idx| &rest[idx..]);
        if after_key.starts_with('>') {
            format!("<!-- fact:{new_key} -->")
        } else {
            format!("<!-- fact:{new_key}{after_key}")
        }
    } else {
        format!("<!-- fact:{new_key} -->")
    }
}

/// Scans `memory_root` read-only to detect whether pre-20261212.2 Tier 0 pollution exists on disk.
pub fn has_legacy_dream_pollution(memory_root: &Path) -> bool {
    if !memory_root.exists() {
        return false;
    }
    let user_path = memory_root.join("USER.md");
    if let Ok(text) = fs::read_to_string(&user_path)
        && has_broken_dream_l1_fragment(&text)
    {
        return true;
    }
    for dir in [
        "playbooks",
        "projects",
        "entities",
        "tasks",
        "concepts",
        "work",
        "sites",
    ] {
        let full = memory_root.join(dir);
        let Ok(rd) = fs::read_dir(&full) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && !is_clean_taxonomy_slug(stem)
            {
                return true;
            }
            if let Ok(text) = fs::read_to_string(&path)
                && text.lines().any(is_broken_dash_fact_marker)
            {
                return true;
            }
        }
    }
    false
}

fn has_broken_dream_l1_fragment(content: &str) -> bool {
    let lines: Vec<&str> = content.lines().collect();
    for idx in 0..lines.len() {
        let trimmed = lines[idx].trim();
        if trimmed.starts_with("<!-- dream:l1")
            && let Some(next) = lines.get(idx + 1)
            && is_bullet_line(next)
            && is_obviously_broken_dream_fragment(next)
        {
            return true;
        }
    }
    false
}

/// Deterministically repairs broken `<!-- fact:--------- -->` markers and collapses ONLY exact
/// normalized duplicate bullets inside `## Current`, leaving unique facts and `## History` intact.
pub fn repair_broken_fact_markers_and_exact_dups(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut in_history = false;
    let mut seen_current_norms: BTreeSet<String> = BTreeSet::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.starts_with("## ") {
            in_history = trimmed == "## History";
            out.push(line.to_owned());
            i += 1;
            continue;
        }
        if !in_history
            && is_broken_dash_fact_marker(line)
            && let Some(next) = lines.get(i + 1)
            && is_bullet_line(next)
        {
            let norm =
                normalize_for_dedup(strip_leading_date_tag(strip_bullet_prefix(next.trim())));
            if !norm.is_empty() && !seen_current_norms.insert(norm) {
                // Exact duplicate of an earlier Current bullet -> drop duplicate marker + bullet.
                i += 2;
                continue;
            }
            out.push(rekey_broken_fact_comment(line, next));
            out.push((*next).to_owned());
            i += 2;
            continue;
        }
        if !in_history && is_bullet_line(line) {
            let norm =
                normalize_for_dedup(strip_leading_date_tag(strip_bullet_prefix(line.trim())));
            if !norm.is_empty() {
                seen_current_norms.insert(norm);
            }
        }
        out.push(line.to_owned());
        i += 1;
    }

    let mut rendered = out.join("\n");
    if content.ends_with('\n') && !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    rendered
}

/// Removes ONLY provably broken dream-owned (`<!-- dream:l1 ... -->`) fragments from `USER.md`.
/// Hand-written lines, pinned bullets, and genuine facts are never removed.
pub fn clean_broken_dream_l1_fragments(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.starts_with("<!-- dream:l1")
            && !trimmed.contains("dream:pin")
            && let Some(next) = lines.get(i + 1)
            && is_bullet_line(next)
            && is_obviously_broken_dream_fragment(next)
        {
            i += 2;
            continue;
        }
        out.push(lines[i].to_owned());
        i += 1;
    }
    let mut rendered = out.join("\n");
    if content.ends_with('\n') && !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    rendered
}

/// Outcome of the one-time deterministic pre-cleanup scan.
pub(super) struct LegacyCleanupScan {
    pub flagged_pages: Vec<String>,
    pub plans: Vec<CandidateFilePlan>,
    pub pending_l1: Vec<PendingL1Approval>,
}

/// Inspects existing store pages for pre-20261212.2 Tier 0 pollution and prepares safe
/// deterministic repairs (re-keyed `fact:---`, exact-dup collapse, and broken `USER.md`
/// `dream:l1` fragment cleanup routed through L1 approval when enabled).
pub(super) async fn scan_legacy_cleanup(
    service: &MemoryService,
    run_id: &str,
    ts_str: &str,
    require_l1_approval: bool,
    local: bool,
) -> Result<LegacyCleanupScan, MemoryError> {
    let files = service.list_files(None, false).await?;
    let mut flagged_pages = Vec::new();
    let mut plans = Vec::new();
    let mut pending_l1 = Vec::new();

    for entry in files {
        let path = entry.path;
        if (!local && path.starts_with("projects/"))
            || path.starts_with('.')
            || path == "forgotten.jsonl"
            || path.starts_with("episodic/")
            || path.starts_with("bots/")
            || path.starts_with("threads/")
            || path.starts_with("conflicts/")
            || path.starts_with("external/")
        {
            continue;
        }
        let Ok(doc) = service.read_file(path.clone(), false).await else {
            continue;
        };
        let base_content = doc.content;
        let base_sha256 = sha256_str_hex(&base_content);
        let is_l1 = matches!(path.as_str(), "USER.md" | "MEMORY.md");

        let has_junk_slug = path
            .rsplit('/')
            .next()
            .and_then(|f| f.strip_suffix(".md"))
            .is_some_and(|stem| !is_l1 && path != "TAXONOMY.md" && !is_clean_taxonomy_slug(stem));
        let has_broken_fact = base_content.lines().any(is_broken_dash_fact_marker);
        let has_broken_l1 = path == "USER.md" && has_broken_dream_l1_fragment(&base_content);

        if (has_junk_slug || has_broken_fact || has_broken_l1 || is_l1 || path == "tasks/open.md")
            && flagged_pages.len() < 25
        {
            flagged_pages.push(path.clone());
        }

        // Agentic cleanup gets only a list of shared pages to inspect. It must
        // produce its own edits through the sandbox.
        if !local {
            continue;
        }
        let mut cleaned = base_content.clone();
        if has_broken_fact {
            cleaned = repair_broken_fact_markers_and_exact_dups(&cleaned);
        }
        if has_broken_l1 {
            cleaned = clean_broken_dream_l1_fragments(&cleaned);
        }

        if cleaned != base_content {
            if is_l1 && require_l1_approval {
                pending_l1.push(PendingL1Approval {
                    run_id: run_id.to_owned(),
                    at: ts_str.to_owned(),
                    base_sha256,
                    proposed_content: cleaned.clone(),
                    unified_diff: build_simple_unified_diff(&path, &base_content, &cleaned),
                    path: Some(path),
                });
            } else {
                plans.push(CandidateFilePlan {
                    path,
                    is_l1,
                    base_content,
                    base_revision: Some(doc.revision),
                    base_sha256,
                    new_content: cleaned,
                    facts_added: 0,
                    facts_moved_to_history: 0,
                    facts_removed: 0,
                    family: None,
                    family_order: 0,
                    gate: None,
                    allow_shrink: true,
                    archived_demoted_keys: BTreeSet::new(),
                    archive_deps: BTreeSet::new(),
                    archive_entries: Vec::new(),
                    retire: false,
                });
            }
        }
    }

    Ok(LegacyCleanupScan {
        flagged_pages,
        plans,
        pending_l1,
    })
}

/// Builds a normalized set of all claims present across staged agent edits so cross-file
/// relocations during cleanup migration (e.g. moving a misfiled rule out of `tasks/open.md` into
/// `concepts/workflow.md`) satisfy claim preservation without allowing silent drops.
pub fn collect_cross_file_preserved_claims(
    staged: &BTreeMap<String, StagedAgentEdit>,
    exclude_path: &str,
) -> BTreeSet<String> {
    let mut norms = BTreeSet::new();
    for (path, edit) in staged {
        // Never count unapproved L1 pages (`MEMORY.md`, `USER.md`) as cross-file preservation
        // targets: if L1 approval is later dismissed, the relocated fact would be lost.
        if path == exclude_path || edit.is_l1 || matches!(path.as_str(), "MEMORY.md" | "USER.md") {
            continue;
        }
        for line in edit.new_content.lines() {
            if is_bullet_line(line) {
                let norm = normalize_for_dedup(strip_bullet_metadata(line));
                if !norm.is_empty() {
                    norms.insert(norm);
                }
            }
        }
    }
    norms
}
