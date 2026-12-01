//! Canonical logical path validation, classification, size caps, and symlink-safe resolution.

use std::fs;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::MemoryFileKind;
use goat2_contracts::limits::{
    MEMORY_EPISODIC_SHARD_MAX_BYTES, MEMORY_L1_FILE_MAX_BYTES, MEMORY_PAGE_MAX_BYTES,
};

use crate::MemoryError;

pub const L1_FILES: &[&str] = &["MEMORY.md", "USER.md", "TAXONOMY.md"];
pub const FORGOTTEN_PATH: &str = "forgotten.jsonl";
pub const HISTORY_DIR: &str = ".history";
pub const INDEX_DIR: &str = ".index";
pub const SYNC_DIR: &str = ".sync";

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

    if L1_FILES.contains(&raw) {
        return Ok(MemoryPathInfo {
            path: raw.to_owned(),
            kind: MemoryFileKind::L1,
            synced: true,
            virtual_merged: false,
            writable_by_edit: true,
            max_bytes: MEMORY_L1_FILE_MAX_BYTES,
        });
    }

    if raw == FORGOTTEN_PATH {
        return Ok(MemoryPathInfo {
            path: raw.to_owned(),
            kind: MemoryFileKind::Tombstone,
            synced: true,
            virtual_merged: false,
            writable_by_edit: false,
            max_bytes: usize::MAX,
        });
    }

    let parts: Vec<&str> = raw.split('/').collect();
    match parts.as_slice() {
        ["projects", file] => {
            let stem = require_md_slug(file, raw)?;
            Ok(MemoryPathInfo {
                path: raw.to_owned(),
                kind: MemoryFileKind::Project,
                synced: !stem.starts_with("local-"),
                virtual_merged: false,
                writable_by_edit: true,
                max_bytes: MEMORY_PAGE_MAX_BYTES,
            })
        }
        ["concepts", file] => {
            require_md_slug(file, raw)?;
            Ok(MemoryPathInfo {
                path: raw.to_owned(),
                kind: MemoryFileKind::Concept,
                synced: true,
                virtual_merged: false,
                writable_by_edit: true,
                max_bytes: MEMORY_PAGE_MAX_BYTES,
            })
        }
        ["agent", file] => {
            require_md_slug(file, raw)?;
            Ok(MemoryPathInfo {
                path: raw.to_owned(),
                kind: MemoryFileKind::Agent,
                synced: true,
                virtual_merged: false,
                writable_by_edit: true,
                max_bytes: MEMORY_PAGE_MAX_BYTES,
            })
        }
        ["people", file] => {
            require_md_slug(file, raw)?;
            Ok(MemoryPathInfo {
                path: raw.to_owned(),
                kind: MemoryFileKind::People,
                synced: true,
                virtual_merged: false,
                writable_by_edit: true,
                max_bytes: MEMORY_PAGE_MAX_BYTES,
            })
        }
        ["sites", file] => {
            require_md_slug(file, raw)?;
            Ok(MemoryPathInfo {
                path: raw.to_owned(),
                kind: MemoryFileKind::Site,
                synced: true,
                virtual_merged: false,
                writable_by_edit: true,
                max_bytes: MEMORY_PAGE_MAX_BYTES,
            })
        }
        ["threads", file] => {
            require_md_slug(file, raw)?;
            Ok(MemoryPathInfo {
                path: raw.to_owned(),
                kind: MemoryFileKind::Thread,
                synced: false,
                virtual_merged: false,
                writable_by_edit: true,
                max_bytes: MEMORY_PAGE_MAX_BYTES,
            })
        }
        ["episodic", file] => {
            let date = file
                .strip_suffix(".md")
                .ok_or_else(|| MemoryError::InvalidPath {
                    path: raw.to_owned(),
                    reason: "episodic virtual path must be episodic/YYYY-MM-DD.md".to_owned(),
                })?;
            validate_iso_date(date, raw)?;
            Ok(MemoryPathInfo {
                path: raw.to_owned(),
                kind: MemoryFileKind::Episodic,
                synced: true,
                virtual_merged: true,
                writable_by_edit: false,
                max_bytes: MEMORY_EPISODIC_SHARD_MAX_BYTES,
            })
        }
        ["episodic", date, shard_file] => {
            validate_iso_date(date, raw)?;
            let device =
                shard_file
                    .strip_suffix(".jsonl")
                    .ok_or_else(|| MemoryError::InvalidPath {
                        path: raw.to_owned(),
                        reason: "episodic shard must end with .jsonl".to_owned(),
                    })?;
            validate_slug(device, raw)?;
            Ok(MemoryPathInfo {
                path: raw.to_owned(),
                kind: MemoryFileKind::Episodic,
                synced: true,
                virtual_merged: false,
                writable_by_edit: false,
                max_bytes: MEMORY_EPISODIC_SHARD_MAX_BYTES,
            })
        }
        ["conflicts", path_slug, file] => {
            validate_slug(path_slug, raw)?;
            let stem = file
                .strip_suffix(".md")
                .ok_or_else(|| MemoryError::InvalidPath {
                    path: raw.to_owned(),
                    reason: "conflict file must end with .md".to_owned(),
                })?;
            validate_slug(stem, raw)?;
            Ok(MemoryPathInfo {
                path: raw.to_owned(),
                kind: MemoryFileKind::Conflict,
                synced: true,
                virtual_merged: false,
                writable_by_edit: true,
                max_bytes: MEMORY_PAGE_MAX_BYTES,
            })
        }
        _ => Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "path is outside allowed memory layout".to_owned(),
        }),
    }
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

pub fn validate_slug(slug: &str, raw: &str) -> Result<(), MemoryError> {
    if slug.is_empty() || slug.len() > 160 {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "slug must be 1..=160 characters".to_owned(),
        });
    }
    if slug.starts_with('.') || slug == "." || slug == ".." {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "slug cannot start with '.'".to_owned(),
        });
    }
    if !slug
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(MemoryError::InvalidPath {
            path: raw.to_owned(),
            reason: "slug contains invalid characters (allowed: A-Z, a-z, 0-9, '-', '_', '.')"
                .to_owned(),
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
pub fn path_to_slug(rel_path: &str) -> String {
    let mut out = String::with_capacity(rel_path.len() + 8);
    for ch in rel_path.chars() {
        match ch {
            '/' => out.push_str("__"),
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' => out.push(ch),
            _ => out.push('_'),
        }
    }
    if out.is_empty() || out.starts_with('.') {
        format!("_{out}")
    } else {
        out
    }
}

/// Sanitizes an arbitrary identifier (e.g. device id, project key, thread id) into a safe path slug.
pub fn sanitize_slug(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    let trimmed = out.trim_start_matches('.').to_owned();
    if trimmed.is_empty() {
        "default".to_owned()
    } else if trimmed.len() > 128 {
        trimmed[..128].to_owned()
    } else {
        trimmed
    }
}

/// Checks that `root` and every component of `rel` inside `root` contains NO symlinks.
/// Returns the resolved `PathBuf` (`root.join(rel)`).
pub fn resolve_no_symlinks(root: &Path, rel: &Path) -> Result<PathBuf, MemoryError> {
    if let Ok(meta) = fs::symlink_metadata(root)
        && meta.file_type().is_symlink()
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
                        if meta.file_type().is_symlink() {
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

/// Extracts `YYYY-MM-DD` from `episodic/YYYY-MM-DD.md` or `episodic/YYYY-MM-DD/<device>.jsonl`.
pub fn episodic_date_from_path(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("episodic/")?;
    if let Some(date) = rest.strip_suffix(".md")
        && !date.contains('/')
    {
        return Some(date);
    }
    let (date, _) = rest.split_once('/')?;
    Some(date)
}
