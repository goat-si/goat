//! Canonical logical path validation, classification, size caps, and symlink-safe resolution.

use std::fs;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::MemoryFileKind;
use goat2_contracts::limits::{
    MEMORY_EPISODIC_SHARD_MAX_BYTES, MEMORY_L1_FILE_MAX_BYTES, MEMORY_PAGE_MAX_BYTES,
};
use unicode_normalization::UnicodeNormalization;

use crate::MemoryError;

pub const L1_FILES: &[&str] = &["MEMORY.md", "USER.md", "TAXONOMY.md"];
pub const FORGOTTEN_PATH: &str = "forgotten.jsonl";
pub const HISTORY_DIR: &str = ".history";
pub const ARCHIVE_DIR: &str = ".archive";
pub const INDEX_DIR: &str = ".index";
pub const SYNC_DIR: &str = ".sync";
pub const DREAM_DIR: &str = ".dream";

/// Memory v3 personal-assistant folders (docs/design/memory-v3-personal-assistant.md). Each also
/// exists bot-private as `bots/<botId>/<folder>/<slug>.md`.
pub const TAXONOMY_DIRS: &[&str] = &["entities", "work", "playbooks", "tasks"];

/// Every top-level folder of `<folder>/<slug>.md` pages (and their family members), in listing order.
/// `threads` is listed separately because its pages are private to one thread.
pub const SCOPED_PAGE_DIRS: &[&str] = &[
    "projects",
    "machines",
    "companies",
    "concepts",
    "agent",
    "people",
    "sites",
    "entities",
    "work",
    "playbooks",
    "tasks",
];

/// File kind of a [TAXONOMY_DIRS] folder.
pub fn taxonomy_dir_kind(dir: &str) -> Option<MemoryFileKind> {
    match dir {
        "entities" => Some(MemoryFileKind::Entity),
        "work" => Some(MemoryFileKind::Work),
        "playbooks" => Some(MemoryFileKind::Playbook),
        "tasks" => Some(MemoryFileKind::Task),
        _ => None,
    }
}

/// Normalizes a logical memory path to Unicode NFC so equivalent representations
/// (e.g. macOS APFS NFD vs Linux NFC Hangul) map to one canonical byte sequence.
pub fn normalize_logical_path(raw: &str) -> String {
    raw.nfc().collect()
}

/// Parsed metadata for a validated logical memory path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryPathInfo {
    pub path: String,
    pub kind: MemoryFileKind,
    pub synced: bool,
    pub virtual_merged: bool,
    pub writable_by_edit: bool,
    pub max_bytes: usize,
}

/// Validates and classifies a logical memory path (e.g. `MEMORY.md`, `projects/foo.md`).
pub fn classify_path(raw: &str) -> Result<MemoryPathInfo, MemoryError> {
    validate_raw_path(raw)?;
    let norm = normalize_logical_path(raw);

    if L1_FILES.contains(&norm.as_str()) {
        return Ok(MemoryPathInfo {
            path: norm,
            kind: MemoryFileKind::L1,
            synced: true,
            virtual_merged: false,
            writable_by_edit: true,
            max_bytes: MEMORY_L1_FILE_MAX_BYTES,
        });
    }

    if norm == FORGOTTEN_PATH {
        return Ok(MemoryPathInfo {
            path: norm,
            kind: MemoryFileKind::Tombstone,
            synced: true,
            virtual_merged: false,
            writable_by_edit: false,
            max_bytes: usize::MAX,
        });
    }

    let (kind, synced, virtual_merged, writable_by_edit, max_bytes) = {
        let parts: Vec<&str> = norm.split('/').collect();
        match parts.as_slice() {
            ["projects", file] => {
                let stem = require_md_slug(file, &norm)?;
                (
                    MemoryFileKind::Project,
                    !stem.starts_with("local-"),
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            ["machines", file] => {
                require_md_slug(file, &norm)?;
                (
                    MemoryFileKind::Machine,
                    true,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            ["companies", file] => {
                require_md_slug(file, &norm)?;
                (
                    MemoryFileKind::Company,
                    true,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            ["concepts", file] => {
                require_md_slug(file, &norm)?;
                (
                    MemoryFileKind::Concept,
                    true,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            ["agent", file] => {
                require_md_slug(file, &norm)?;
                (
                    MemoryFileKind::Agent,
                    true,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            ["people", file] => {
                require_md_slug(file, &norm)?;
                (
                    MemoryFileKind::People,
                    true,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            ["sites", file] => {
                require_md_slug(file, &norm)?;
                (
                    MemoryFileKind::Site,
                    true,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            [dir, file] if TAXONOMY_DIRS.contains(dir) => {
                require_md_slug(file, &norm)?;
                let kind = taxonomy_dir_kind(dir).unwrap_or(MemoryFileKind::Concept);
                (kind, true, false, true, MEMORY_PAGE_MAX_BYTES)
            }
            // Bot-private taxonomy pages: single pages, no family members (A-gate round 1 P2).
            ["bots", bot_id, dir, file] if TAXONOMY_DIRS.contains(dir) => {
                validate_slug(bot_id, &norm)?;
                require_md_slug(file, &norm)?;
                let kind = taxonomy_dir_kind(dir).unwrap_or(MemoryFileKind::Concept);
                (kind, true, false, true, MEMORY_PAGE_MAX_BYTES)
            }
            ["threads", file] => {
                require_md_slug(file, &norm)?;
                (
                    MemoryFileKind::Thread,
                    false,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            ["bots", bot_id, "MEMORY.md"] => {
                validate_slug(bot_id, &norm)?;
                (
                    MemoryFileKind::Bot,
                    true,
                    false,
                    true,
                    MEMORY_L1_FILE_MAX_BYTES,
                )
            }
            ["bots", bot_id, "routines", file] => {
                validate_slug(bot_id, &norm)?;
                require_md_slug(file, &norm)?;
                (
                    MemoryFileKind::Routine,
                    true,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            ["bots", bot_id, "episodic", date, shard_file] => {
                validate_slug(bot_id, &norm)?;
                validate_iso_date(date, &norm)?;
                let device = shard_file
                    .strip_suffix(".md")
                    .or_else(|| shard_file.strip_suffix(".jsonl"))
                    .ok_or_else(|| MemoryError::InvalidPath {
                        path: norm.clone(),
                        reason: "bot episodic shard must end with .md or .jsonl".to_owned(),
                    })?;
                validate_slug(device, &norm)?;
                (
                    MemoryFileKind::Episodic,
                    true,
                    false,
                    false,
                    MEMORY_EPISODIC_SHARD_MAX_BYTES,
                )
            }
            ["episodic", file] => {
                let date = file
                    .strip_suffix(".md")
                    .ok_or_else(|| MemoryError::InvalidPath {
                        path: norm.clone(),
                        reason: "episodic virtual path must be episodic/YYYY-MM-DD.md".to_owned(),
                    })?;
                validate_iso_date(date, &norm)?;
                (
                    MemoryFileKind::Episodic,
                    true,
                    true,
                    false,
                    MEMORY_EPISODIC_SHARD_MAX_BYTES,
                )
            }
            ["episodic", date, shard_file] => {
                validate_iso_date(date, &norm)?;
                let device = shard_file
                    .strip_suffix(".md")
                    .or_else(|| shard_file.strip_suffix(".jsonl"))
                    .ok_or_else(|| MemoryError::InvalidPath {
                        path: norm.clone(),
                        reason: "episodic shard must end with .md or .jsonl".to_owned(),
                    })?;
                validate_slug(device, &norm)?;
                (
                    MemoryFileKind::Episodic,
                    true,
                    false,
                    false,
                    MEMORY_EPISODIC_SHARD_MAX_BYTES,
                )
            }
            ["conflicts", path_slug, file] => {
                validate_slug(path_slug, &norm)?;
                let stem = file
                    .strip_suffix(".md")
                    .ok_or_else(|| MemoryError::InvalidPath {
                        path: norm.clone(),
                        reason: "conflict file must end with .md".to_owned(),
                    })?;
                validate_slug(stem, &norm)?;
                (
                    MemoryFileKind::Conflict,
                    true,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            [dir, stem, file] if crate::parts::FAMILY_PAGE_DIRS.contains(dir) => {
                validate_slug(stem, &norm)?;
                if crate::parts::parse_member_file(file).is_none() {
                    return Err(MemoryError::InvalidPath {
                        path: norm.clone(),
                        reason: "page family member must be part-<n>.md (n >= 2) or history.md"
                            .to_owned(),
                    });
                }
                // A member inherits its parent page's kind and sync flag.
                let parent = classify_path(&format!("{dir}/{stem}.md"))?;
                (
                    parent.kind,
                    parent.synced,
                    false,
                    true,
                    MEMORY_PAGE_MAX_BYTES,
                )
            }
            _ => {
                return Err(MemoryError::InvalidPath {
                    path: norm.clone(),
                    reason: "path is outside allowed memory layout".to_owned(),
                });
            }
        }
    };

    Ok(MemoryPathInfo {
        path: norm,
        kind,
        synced,
        virtual_merged,
        writable_by_edit,
        max_bytes,
    })
}

/// Validates raw path syntax before classification.
pub fn validate_raw_path(raw: &str) -> Result<(), MemoryError> {
    if raw.is_empty() {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "path cannot be empty".to_owned(),
        });
    }
    if raw.starts_with('/') || raw.ends_with('/') {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "path must be relative without leading or trailing slash".to_owned(),
        });
    }
    if raw.contains('\\') || raw.contains('\0') {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "path contains forbidden separator or NUL byte".to_owned(),
        });
    }
    if raw.chars().any(|c| c.is_control()) {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "path contains control characters".to_owned(),
        });
    }
    // Reject Windows drive prefixes like `C:` or `C:/...`
    if raw.len() >= 2 && raw.as_bytes()[1] == b':' {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "drive prefix is not allowed".to_owned(),
        });
    }
    if raw.contains("//") {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "empty path segment".to_owned(),
        });
    }
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(MemoryError::InvalidPath {
                path: raw.to_owned(),
                reason: "path traversal segment is not allowed".to_owned(),
            });
        }
        if segment.starts_with('.') {
            return Err(MemoryError::InvalidPath {
                path: raw.to_owned(),
                reason: "internal dot-prefixed paths are not writable or directly addressable"
                    .to_owned(),
            });
        }
    }
    Ok(())
}

fn require_md_slug<'a>(file: &'a str, raw: &str) -> Result<&'a str, MemoryError> {
    let stem = file
        .strip_suffix(".md")
        .ok_or_else(|| MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "memory page must end with .md".to_owned(),
        })?;
    validate_slug(stem, raw)?;
    Ok(stem)
}

/// Returns `true` when `meta` is a symlink on any OS or an NTFS reparse point (junction/mount
/// point) on Windows.
pub fn is_symlink_or_reparse_point(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

pub fn is_windows_reserved_stem(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let mut chars = upper.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let rest: Vec<char> = chars.collect();
    (prefix == "COM" || prefix == "LPT")
        && rest.len() == 1
        && (rest[0].is_ascii_digit() || matches!(rest[0], '¹' | '²' | '³'))
}

pub fn validate_slug(slug: &str, raw: &str) -> Result<(), MemoryError> {
    let nfc = normalize_logical_path(slug);
    if nfc.is_empty() || nfc.chars().count() > 160 || nfc.len() > 240 {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "slug must be 1..=160 characters and <= 240 bytes".to_owned(),
        });
    }
    if nfc.starts_with('.') || nfc == "." || nfc == ".." {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "slug cannot start with '.'".to_owned(),
        });
    }
    if nfc.ends_with('.')
        || nfc.chars().next().is_some_and(char::is_whitespace)
        || nfc.chars().last().is_some_and(char::is_whitespace)
    {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "slug cannot end with '.' or contain leading/trailing whitespace".to_owned(),
        });
    }
    for c in nfc.chars() {
        if c.is_control()
            || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(MemoryError::InvalidPath {
                path: raw.to_owned(),
                reason: "slug contains invalid characters (allowed: Unicode letters/digits, '-', '_', '.')"
                    .to_owned(),
            });
        }
    }
    if is_windows_reserved_stem(&nfc) {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "slug uses a Windows-reserved device name".to_owned(),
        });
    }
    Ok(())
}

pub fn validate_iso_date(date: &str, raw: &str) -> Result<(), MemoryError> {
    let bytes = date.as_bytes();
    let valid = bytes.len() == 10
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit);
    if !valid {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "date segment must match YYYY-MM-DD".to_owned(),
        });
    }
    let month: u32 = date[5..7].parse().unwrap_or(0);
    let day: u32 = date[8..10].parse().unwrap_or(0);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "invalid calendar date in episodic path".to_owned(),
        });
    }
    Ok(())
}

/// Deterministic, path-safe slug for a logical path (used for `.history/<slug>.jsonl` and `conflicts/<slug>/...`).
///
/// Pure ASCII safe paths preserve exact legacy output (`concepts/big-hist.md` -> `concepts__big-hist.md`).
/// Paths with any non-ASCII or replaced characters append `__h<16-char sha256 prefix of NFC path>`
/// so Unicode filenames (e.g. `people/김병준.md` vs `people/박철수.md`) never collide.
pub fn path_to_slug(rel_path: &str) -> String {
    let nfc = normalize_logical_path(rel_path);
    let mut out = String::with_capacity(nfc.len() + 24);
    let mut had_replacement = false;
    for ch in nfc.chars() {
        match ch {
            '/' => out.push_str("__"),
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' => out.push(ch),
            _ => {
                out.push('_');
                had_replacement = true;
            }
        }
    }
    if had_replacement {
        if out.len() > 140 {
            out.truncate(140);
        }
        let hash = crate::io::sha256_hex(nfc.as_bytes());
        out.push_str("__h");
        out.push_str(&hash[..16]);
    }
    if out.is_empty() || out.starts_with('.') {
        format!("_{out}")
    } else {
        out
    }
}

/// Checks each directory component along `normalize_logical_path(logical_path)` under `root` for
/// Unicode NFC/NFD duplicates or case-insensitive sibling collisions (e.g. `Foo.md` vs `foo.md`).
pub fn check_path_collision(root: &Path, logical_path: &str) -> Result<(), MemoryError> {
    let norm = normalize_logical_path(logical_path);
    let mut cur_dir = root.to_path_buf();

    for segment in norm.split('/') {
        if segment.is_empty() {
            continue;
        }
        match fs::symlink_metadata(&cur_dir) {
            Ok(meta) => {
                if is_symlink_or_reparse_point(&meta) {
                    return Err(MemoryError::SymlinkRefused {
                        path: cur_dir.display().to_string(),
                    });
                }
                if !meta.is_dir() {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(MemoryError::Io(e)),
        }

        let target_lower = segment.to_lowercase();
        let entries = match fs::read_dir(&cur_dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(MemoryError::Io(e)),
        };

        for entry in entries {
            let entry = entry?;
            let Some(existing_name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if existing_name == segment {
                continue;
            }
            let existing_nfc = normalize_logical_path(&existing_name);
            if existing_nfc == segment {
                return Err(MemoryError::InvalidPath {
                    path: norm.clone(),
                    reason: format!(
                        "Unicode NFC/NFD path collision with existing entry `{existing_name}`"
                    ),
                });
            }
            if existing_nfc.to_lowercase() == target_lower {
                return Err(MemoryError::InvalidPath {
                    path: norm.clone(),
                    reason: format!(
                        "case-insensitive path collision with existing entry `{existing_name}`"
                    ),
                });
            }
        }

        cur_dir.push(segment);
    }

    Ok(())
}

/// Sanitizes an arbitrary identifier (e.g. device id, project key, thread id) into a safe path slug.
///
/// Its output names existing files (device shards, `projects/<key>.md`, `threads/<id>.md`,
/// `bots/<id>/`), so it stays byte-for-byte stable: changing it would silently re-route existing
/// memory. Human text (fact keys, subject-derived page names) uses [sanitize_label_slug].
pub fn sanitize_slug(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    let mut trimmed = out.trim_matches('.').to_owned();
    if trimmed.len() > 128 {
        trimmed.truncate(128);
        while trimmed.ends_with('.') {
            trimmed.pop();
        }
    }
    if trimmed.is_empty() {
        "default".to_owned()
    } else if is_windows_reserved_stem(&trimmed) {
        format!("_{trimmed}")
    } else {
        trimmed
    }
}

/// Byte cap of a [sanitize_label_slug] result (`validate_slug` allows 240; leaves room for a page
/// path prefix and suffixes).
pub const LABEL_SLUG_MAX_BYTES: usize = 120;

/// Slug for human text (fact keys, subject-derived topic pages) that keeps Unicode letters and
/// digits, so Korean text no longer collapses to `------`.
///
/// NFC-normalizes, keeps `char::is_alphanumeric` plus `_` and `.`, turns every other run of
/// characters into one `-`, trims `-`/`.` at both ends and caps the result at
/// [LABEL_SLUG_MAX_BYTES] on a char boundary. The result always passes [validate_slug]; a candidate
/// that does not (a Windows device name such as `con`) becomes `h-<sha256 prefix>` of the input.
/// Empty or symbol-only input returns `default`, as [sanitize_slug] does.
pub fn sanitize_label_slug(input: &str) -> String {
    let nfc: String = input.trim().nfc().collect();
    let mut out = String::with_capacity(nfc.len().min(LABEL_SLUG_MAX_BYTES));
    let mut pending_dash = false;
    for ch in nfc.chars() {
        if ch.is_alphanumeric() || matches!(ch, '_' | '.') {
            let extra = ch.len_utf8() + usize::from(pending_dash && !out.is_empty());
            if out.len() + extra > LABEL_SLUG_MAX_BYTES {
                break;
            }
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(ch);
        } else {
            pending_dash = true;
        }
    }
    let trimmed = out.trim_matches(|c: char| c == '-' || c == '.');
    if trimmed.is_empty() {
        return if nfc.chars().any(char::is_alphanumeric) {
            label_slug_hash_fallback(&nfc)
        } else {
            "default".to_owned()
        };
    }
    if validate_slug(trimmed, trimmed).is_ok() {
        trimmed.to_owned()
    } else {
        label_slug_hash_fallback(&nfc)
    }
}

fn label_slug_hash_fallback(nfc: &str) -> String {
    let hash = crate::io::sha256_hex(nfc.as_bytes());
    format!("h-{}", &hash[..12])
}

/// Checks that `root` and every component of `rel` inside `root` contains NO symlinks.
/// Returns the resolved `PathBuf` (`root.join(rel)`).
pub fn resolve_no_symlinks(root: &Path, rel: &Path) -> Result<PathBuf, MemoryError> {
    if let Ok(meta) = fs::symlink_metadata(root)
        && is_symlink_or_reparse_point(&meta)
    {
        return Err(MemoryError::SymlinkRefused {
            path: root.display().to_string(),
        });
    }

    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                cur.push(part);
                match fs::symlink_metadata(&cur) {
                    Ok(meta) => {
                        if is_symlink_or_reparse_point(&meta) {
                            return Err(MemoryError::SymlinkRefused {
                                path: cur.display().to_string(),
                            });
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(MemoryError::Io(e)),
                }
            }
            _ => {
                return Err(MemoryError::InvalidPath {
                    path: rel.display().to_string(),
                    reason: "relative path must contain only normal components".to_owned(),
                });
            }
        }
    }
    Ok(cur)
}

/// Validates a logical path and resolves it under `root` while refusing any symlink component.
pub fn resolve_logical_path(
    root: &Path,
    logical: &str,
) -> Result<(MemoryPathInfo, PathBuf), MemoryError> {
    let info = classify_path(logical)?;
    let abs = resolve_no_symlinks(root, Path::new(&info.path))?;
    Ok((info, abs))
}

/// Extracts `pathSlug` from a conflict path `conflicts/<pathSlug>/<file>.md`.
pub fn conflict_target_slug(conflict_path: &str) -> Option<&str> {
    let mut parts = conflict_path.split('/');
    if parts.next()? != "conflicts" {
        return None;
    }
    parts.next()
}

/// Extracts `YYYY-MM-DD` from `episodic/YYYY-MM-DD.md`, `episodic/YYYY-MM-DD/<device>.{md,jsonl}`,
/// or `bots/<botId>/episodic/YYYY-MM-DD/<device>.{md,jsonl}`.
pub fn episodic_date_from_path(path: &str) -> Option<&str> {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["episodic", file] => {
            let date = file.strip_suffix(".md")?;
            validate_iso_date(date, path).ok()?;
            Some(date)
        }
        ["episodic", date, shard] => {
            if !shard.ends_with(".md") && !shard.ends_with(".jsonl") {
                return None;
            }
            validate_iso_date(date, path).ok()?;
            Some(date)
        }
        ["bots", _bot_id, "episodic", date, shard] => {
            if !shard.ends_with(".md") && !shard.ends_with(".jsonl") {
                return None;
            }
            validate_iso_date(date, path).ok()?;
            Some(date)
        }
        _ => None,
    }
}

/// Returns `true` if `path` is a shared episodic path (`episodic/YYYY-MM-DD.md` or
/// `episodic/YYYY-MM-DD/<device>.{md,jsonl}`).
pub fn is_shared_episodic_path(path: &str) -> bool {
    path.starts_with("episodic/") && episodic_date_from_path(path).is_some()
}

/// Returns `true` if `path` is a bot-scoped episodic shard
/// (`bots/<botId>/episodic/YYYY-MM-DD/<device>.{md,jsonl}`).
pub fn is_bot_episodic_path(path: &str) -> bool {
    path.starts_with("bots/") && episodic_date_from_path(path).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn v2_routes_and_nfc_classification() {
        let m = classify_path("machines/mac-studio.md").unwrap();
        assert_eq!(m.kind, MemoryFileKind::Machine);
        assert!(m.synced && m.writable_by_edit && !m.virtual_merged);

        let c = classify_path("companies/acme.md").unwrap();
        assert_eq!(c.kind, MemoryFileKind::Company);
        assert!(c.synced && c.writable_by_edit);

        let b = classify_path("bots/ops-bot/MEMORY.md").unwrap();
        assert_eq!(b.kind, MemoryFileKind::Bot);
        assert_eq!(b.max_bytes, MEMORY_L1_FILE_MAX_BYTES);
        assert!(b.synced && b.writable_by_edit);

        let r = classify_path("bots/ops-bot/routines/nightly.md").unwrap();
        assert_eq!(r.kind, MemoryFileKind::Routine);
        assert_eq!(r.max_bytes, MEMORY_PAGE_MAX_BYTES);
        assert!(r.synced && r.writable_by_edit);

        let be_md = classify_path("bots/ops-bot/episodic/2026-12-02/dev-a.md").unwrap();
        assert_eq!(be_md.kind, MemoryFileKind::Episodic);
        assert!(be_md.synced && !be_md.writable_by_edit && !be_md.virtual_merged);

        let be_jsonl = classify_path("bots/ops-bot/episodic/2026-12-02/dev-a.jsonl").unwrap();
        assert_eq!(be_jsonl.kind, MemoryFileKind::Episodic);

        let e_md = classify_path("episodic/2026-12-02/dev-a.md").unwrap();
        assert_eq!(e_md.kind, MemoryFileKind::Episodic);
        assert!(!e_md.virtual_merged && !e_md.writable_by_edit);

        let e_jsonl = classify_path("episodic/2026-12-02/dev-a.jsonl").unwrap();
        assert_eq!(e_jsonl.kind, MemoryFileKind::Episodic);

        // Hangul NFD normalizes to NFC
        let nfd: String = "people/김병준.md".nfd().collect();
        let nfc: String = "people/김병준.md".nfc().collect();
        assert_ne!(nfd, nfc);
        let classified = classify_path(&nfd).unwrap();
        assert_eq!(classified.path, nfc);
        assert_eq!(classified.kind, MemoryFileKind::People);
    }

    #[test]
    fn windows_reserved_and_invalid_slugs_rejected() {
        for bad in [
            "projects/CON.md",
            "projects/nul.md",
            "projects/com1.txt.md",
            "bots/AUX/MEMORY.md",
            "projects/lpt9.md",
            "projects/trailing..md",
            "projects/bad<name>.md",
            "projects/bad:name.md",
        ] {
            assert!(
                matches!(classify_path(bad), Err(MemoryError::InvalidPath { .. })),
                "expected InvalidPath for {bad}"
            );
        }
        assert!(validate_slug("김병준", "people/김병준.md").is_ok());
        assert!(validate_slug("CON", "CON").is_err());
        assert!(validate_slug("com1.txt", "com1.txt").is_err());
    }

    #[test]
    fn path_to_slug_preserves_ascii_and_disambiguates_unicode() {
        assert_eq!(
            path_to_slug("concepts/big-hist.md"),
            "concepts__big-hist.md"
        );
        let s1 = path_to_slug("people/김병준.md");
        let s2 = path_to_slug("people/박철수.md");
        let s1_nfd = path_to_slug(&"people/김병준.md".nfd().collect::<String>());
        assert_ne!(s1, s2);
        assert_eq!(s1, s1_nfd);
        assert!(s1.contains("__h"));
    }

    #[test]
    fn check_path_collision_detects_case_and_nfd_duplicates() {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("people")).unwrap();
        fs::write(dir.path().join("people/Foo.md"), "hi").unwrap();

        assert!(check_path_collision(dir.path(), "people/Foo.md").is_ok());
        assert!(matches!(
            check_path_collision(dir.path(), "people/foo.md"),
            Err(MemoryError::InvalidPath { .. })
        ));

        let nfd_name: String = "김병준.md".nfd().collect();
        let nfc_path: String = "people/김병준.md".nfc().collect();
        fs::write(dir.path().join("people").join(&nfd_name), "hi").unwrap();
        // On case/byte-preserving filesystems (Linux), NFD file on disk collides with NFC path.
        if fs::read_dir(dir.path().join("people"))
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_str() == Some(nfd_name.as_str()))
        {
            assert!(matches!(
                check_path_collision(dir.path(), &nfc_path),
                Err(MemoryError::InvalidPath { .. })
            ));
        }
    }

    #[test]
    fn episodic_date_extraction_supports_all_v2_forms() {
        assert_eq!(
            episodic_date_from_path("episodic/2026-12-01.md"),
            Some("2026-12-01")
        );
        assert_eq!(
            episodic_date_from_path("episodic/2026-12-01/dev-a.md"),
            Some("2026-12-01")
        );
        assert_eq!(
            episodic_date_from_path("episodic/2026-12-01/dev-a.jsonl"),
            Some("2026-12-01")
        );
        assert_eq!(
            episodic_date_from_path("bots/ops-bot/episodic/2026-12-01/dev-a.md"),
            Some("2026-12-01")
        );
        assert_eq!(
            episodic_date_from_path("bots/ops-bot/episodic/2026-12-01/dev-a.jsonl"),
            Some("2026-12-01")
        );
        assert_eq!(episodic_date_from_path("projects/foo.md"), None);
    }

    #[test]
    fn label_slug_keeps_korean_and_never_collapses_to_dashes() {
        // The old ASCII-only slug turned every Hangul syllable into '-' (fact:------).
        assert_eq!(sanitize_slug("배포 일정"), "-----");
        assert_eq!(sanitize_label_slug("배포 일정"), "배포-일정");
        assert_ne!(
            sanitize_label_slug("배포 일정"),
            sanitize_label_slug("회의 시간")
        );
        // NFD input (macOS file names) maps to the same NFC slug.
        let nfd: String = "한글 메모".nfd().collect();
        assert_eq!(sanitize_label_slug(&nfd), "한글-메모");
        assert_eq!(
            sanitize_label_slug("  --Hello,,  World!!--  "),
            "Hello-World"
        );
        assert_eq!(sanitize_label_slug("c++ version"), "c-version");
        assert_eq!(sanitize_label_slug(""), "default");
        assert_eq!(sanitize_label_slug("--- !!! ..."), "default");
    }

    #[test]
    fn label_slug_is_always_a_valid_page_slug() {
        let long_korean = "가".repeat(200);
        let long_four_byte = "𝟘".repeat(100);
        let cases = [
            "../../etc/passwd",
            "..\\..\\windows\\system32",
            "a/b\\c",
            "..",
            ".hidden",
            "trailing.",
            "nul\0byte",
            "rtl\u{202e}mark\u{200b}zero",
            "tab\tnew\nline",
            "CON",
            "con.txt",
            "Lpt1",
            "<script>:\"|?*",
            long_korean.as_str(),
            long_four_byte.as_str(),
        ];
        for case in cases {
            let slug = sanitize_label_slug(case);
            validate_slug(&slug, &slug).unwrap_or_else(|e| panic!("{case:?} -> {slug:?}: {e}"));
            assert!(slug.len() <= LABEL_SLUG_MAX_BYTES, "{case:?} -> {slug:?}");
            assert!(!slug.contains("--"), "{case:?} -> {slug:?}");
            for page in ["concepts", "sites"] {
                let path = format!("{page}/{slug}.md");
                classify_path(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
            }
        }
        assert_eq!(sanitize_label_slug("../../etc/passwd"), "etc-passwd");
        assert_eq!(sanitize_label_slug("trailing."), "trailing");
        let con = sanitize_label_slug("CON");
        assert!(con.starts_with("h-") && con.len() == 14, "{con}");
        assert_eq!(con, sanitize_label_slug("CON"), "fallback is deterministic");
        assert_ne!(con, sanitize_label_slug("PRN"));
        // A cut on a char boundary never ends in '.' or '-'.
        let edge = format!(
            "{}.{}",
            "a".repeat(LABEL_SLUG_MAX_BYTES - 1),
            "b".repeat(10)
        );
        let cut = sanitize_label_slug(&edge);
        assert_eq!(cut, "a".repeat(LABEL_SLUG_MAX_BYTES - 1));
        for raw in ["foo.", "CON", "nul.txt", &format!("{}.z", "a".repeat(127))] {
            let s = sanitize_slug(raw);
            validate_slug(&s, &s)
                .unwrap_or_else(|e| panic!("sanitize_slug({raw:?}) -> {s:?}: {e}"));
        }
    }
}
