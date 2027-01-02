//! Path allowlist, anti-junk taxonomy slug rules, and garbage-in episodic hygiene
//! helpers for Agentic Dreaming.

use goat2_memory::parts::{FamilyMember, parse_member_path};

use super::super::*;
use super::AgenticEpisodicDigest;

/// Allowed top-level taxonomy folders for Dreaming topic pages.
const ALLOWED_TAXONOMY_DIRS: &[&str] = &[
    "entities",
    "playbooks",
    "work",
    "projects",
    "concepts",
    "tasks",
    "people",
    "companies",
    "sites",
    "agent",
    "machines",
];

/// Junk / sentence-fragment slugs that deterministic or hasty models must never create.
const JUNK_SLUG_STOPWORDS: &[&str] = &[
    "할-수-있",
    "할수있",
    "있는",
    "하는",
    "합니다",
    "입니다",
    "했습니다",
    "확인",
    "완료",
    "진행",
    "수정",
    "테스트",
    "작업",
    "정리",
    "요약",
    "메모",
    "노트",
    "기타",
    "임시",
    "temp",
    "tmp",
    "misc",
    "other",
    "unknown",
    "untitled",
    "general",
    "notes",
    "note",
    "todo",
];

/// Returns `true` if `slug` is a clean, meaningful taxonomy file stem (rejects fragments,
/// Korean verb endings like `할-수-있`, whitespace/control chars, and overly short/long slugs).
pub fn is_clean_taxonomy_slug(slug: &str) -> bool {
    let trimmed = slug.trim();
    let chars = trimmed.chars().count();
    if !(2..=64).contains(&chars) {
        return false;
    }
    if trimmed.starts_with('.')
        || trimmed.starts_with('-')
        || trimmed.ends_with('-')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if JUNK_SLUG_STOPWORDS.contains(&lower.as_str()) {
        return false;
    }
    // Reject dangling Korean sentence fragments / verb stems (e.g. `할-수-있`, `볼-수-있`).
    const BAD_KO_ENDINGS: &[&str] = &[
        "-있",
        "-없",
        "-하",
        "-되",
        "-했",
        "-할",
        "-한",
        "-하는",
        "-있는",
        "-없는",
        "-합니다",
        "-입니다",
        "-습니다",
        "-세요",
        "-까요",
        "-네요",
        "-군요",
    ];
    if BAD_KO_ENDINGS.iter().any(|suffix| lower.ends_with(suffix)) {
        return false;
    }
    // Must contain at least two alphanumeric characters (ASCII or Unicode letter/digit).
    let alnum_count = trimmed.chars().filter(|c| c.is_alphanumeric()).count();
    alnum_count >= 2
}

/// Validates that `path` is an allowed memory consolidation target (never hidden/system/traversal,
/// never episodic/bots/threads/conflicts/forgotten.jsonl/TAXONOMY.md, clean taxonomy slug).
pub fn validate_dream_target_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > 180 {
        return Err("path must be 1..=180 bytes".to_owned());
    }
    if path.starts_with('/')
        || path.starts_with('.')
        || path.contains("..")
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return Err(format!("disallowed path syntax: {path}"));
    }
    if path == "USER.md" || path == "MEMORY.md" {
        return Ok(());
    }
    if matches!(path, "TAXONOMY.md" | "forgotten.jsonl") {
        return Err(format!("path is read-only for dreaming: {path}"));
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return Err(format!(
            "target path must be USER.md, MEMORY.md, <category>/<slug>.md, or <category>/<slug>/<part>.md: {path}"
        ));
    }
    let dir = parts[0];
    if !ALLOWED_TAXONOMY_DIRS.contains(&dir) {
        return Err(format!(
            "top-level directory '{dir}' is not in the allowed taxonomy ({})",
            ALLOWED_TAXONOMY_DIRS.join(", ")
        ));
    }
    let Some(&file_name) = parts.last() else {
        return Err(format!("invalid memory page path: {path}"));
    };
    let Some(stem) = file_name.strip_suffix(".md") else {
        return Err(format!("memory page must end in .md: {path}"));
    };
    if !is_clean_taxonomy_slug(stem) {
        return Err(format!(
            "slug '{stem}' is rejected as a fragment, stopword, or invalid identifier; choose a concrete canonical noun slug"
        ));
    }
    if goat2_memory::paths::validate_slug(stem, path).is_err() {
        return Err(format!(
            "slug '{stem}' contains forbidden or OS-reserved filename characters"
        ));
    }
    if parts.len() == 3 {
        if !is_clean_taxonomy_slug(parts[1]) {
            return Err(format!(
                "parent slug '{}' is rejected as invalid; choose a concrete canonical noun slug",
                parts[1]
            ));
        }
        if goat2_memory::paths::validate_slug(parts[1], path).is_err() {
            return Err(format!(
                "parent slug '{}' contains forbidden or OS-reserved filename characters",
                parts[1]
            ));
        }
    }
    if dir == "sites" {
        let site_host = if parts.len() == 3 { parts[1] } else { stem };
        if !is_allowed_site_host(site_host) {
            return Err(format!(
                "sites/ target '{site_host}' must be a real public domain (no localhost, relay/IP-DNS hosts like sslip.io/nip.io, or prose titles); file non-site facts under concepts/, entities/, or work/"
            ));
        }
    }
    Ok(())
}

/// Validates a path allowing reads/cleanup of already-existing legacy junk-slug pages ONLY
/// inside an allowed taxonomy folder during one-time cleanup migration (still blocking all
/// traversal, hidden files, and creating brand-new junk slugs).
pub(super) fn is_safe_existing_legacy_path(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains("..")
        || path.starts_with('.')
        || !path.ends_with(".md")
    {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    (parts.len() == 2 || parts.len() == 3) && ALLOWED_TAXONOMY_DIRS.contains(&parts[0])
}

/// Filters out assistant status chatter, boilerplate, ultra-short noise, and secret-bearing bullets
/// before episodic evidence enters the Dreaming agent prompt (Garbage-In prevention).
pub fn filter_episodic_bullet_for_agent(raw: &str, is_user: bool) -> Option<String> {
    let cleaned = neutralize_memory_tags(&strip_orchestration_boilerplate(raw));
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.starts_with("Touched:") {
        return None;
    }
    if trimmed.chars().count() < 6 {
        return None;
    }
    if scan_for_secrets_and_pii(trimmed).is_err() {
        return None;
    }
    if MemoryTrustGate::check_episodic_bullet(trimmed).is_err() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Reject status narration & ephemeral chatter (especially from assistant turns).
    const CHATTER_PREFIXES: &[&str] = &[
        "i'll ",
        "i will ",
        "let me ",
        "checking ",
        "looking at ",
        "now i'll ",
        "sure,",
        "okay,",
        "ok,",
        "got it",
        "done!",
        "all set",
        "확인하겠습니다",
        "확인해 보겠습니다",
        "진행하겠습니다",
        "살펴보겠습니다",
        "읽어보겠습니다",
        "수정하겠습니다",
        "완료했습니다",
        "알겠습니다",
        "네,",
    ];
    if !is_user && CHATTER_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return None;
    }
    if is_ephemeral_session_imperative(trimmed) {
        return None;
    }
    // Cap individual episodic bullet size so a raw transcript dump never floods the dream context.
    let bounded: String = trimmed.chars().take(600).collect();
    Some(bounded)
}

/// Maximum bullets and total characters kept from a single episodic entry in an agentic prompt
/// so one oversized entry cannot bypass the 24,000-char prompt budget.
const DREAM_AGENTIC_MAX_BULLETS_PER_ENTRY: usize = 30;
const DREAM_AGENTIC_MAX_CHARS_PER_ENTRY: usize = 8_000;

/// Converts raw collected episodic entries into sanitized, garbage-filtered digests for the agent.
pub(in crate::memory::dream) fn build_agentic_episodic_digests(
    entries: &[CollectedEpisodicEntry],
    tombstones: &[ForgetTombstone],
) -> Vec<AgenticEpisodicDigest> {
    let mut out = Vec::new();
    for entry in entries {
        let is_user = entry.provenance.is_user();
        let mut bullets = Vec::new();
        let mut entry_chars = 0usize;
        for b in &entry.bullets {
            if bullets.len() >= DREAM_AGENTIC_MAX_BULLETS_PER_ENTRY {
                break;
            }
            let Some(clean) = filter_episodic_bullet_for_agent(b, is_user) else {
                continue;
            };
            if tombstones
                .iter()
                .any(|t| t.matches_item(None, None, None, &clean))
            {
                continue;
            }
            let b_chars = clean.chars().count();
            if !bullets.is_empty()
                && entry_chars.saturating_add(b_chars) > DREAM_AGENTIC_MAX_CHARS_PER_ENTRY
            {
                break;
            }
            entry_chars = entry_chars.saturating_add(b_chars);
            bullets.push(clean);
        }
        if bullets.is_empty() {
            continue;
        }
        out.push(AgenticEpisodicDigest {
            entry_id: entry.entry_id.clone(),
            observed_date: entry.observed_date.clone(),
            provenance: if is_user {
                "user".to_owned()
            } else {
                "assistant".to_owned()
            },
            is_user,
            scope: entry.scope.clone(),
            project_key: entry.project_key.clone(),
            thread_id: entry.thread_id.clone(),
            bullets,
        });
    }
    out
}

pub(in crate::memory::dream) fn project_target(key: &str, path: &str) -> bool {
    path.strip_prefix("projects/")
        .and_then(|s| s.strip_suffix(".md"))
        == Some(key)
        || parse_member_path(path).is_some_and(|p| {
            p.dir == "projects" && p.stem == key && matches!(p.member, FamilyMember::Part(_))
        })
}
