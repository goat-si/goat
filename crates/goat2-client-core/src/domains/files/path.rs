//! Strict workspace-relative path normalization rejecting traversal, absolute paths, and unsafe separators.

use crate::domains::{DomainError, DomainKind};

use super::FilesDomainError;

/// Normalize a workspace-relative directory path (`""`, `"."`, or `"./"` maps to root `""`).
///
/// Rejects control bytes, backslashes, absolute paths, home prefixes, Windows drive prefixes
/// (both raw and after stripping leading `.` segments), and any `..` segment.
pub fn normalize_directory_path(raw: &str) -> Result<String, FilesDomainError> {
    validate_raw_safety(raw)?;
    if raw.is_empty() || raw == "." || raw == "./" {
        return Ok(String::new());
    }
    normalize_segments(raw, true)
}

/// Normalize a non-empty workspace-relative file or entry path.
///
/// Rejects empty/root paths, control bytes, backslashes, absolute paths, home prefixes, Windows
/// drive prefixes (including `./C:/x`), and any `..` segment.
pub fn normalize_workspace_path(raw: &str) -> Result<String, FilesDomainError> {
    validate_raw_safety(raw)?;
    let normalized = normalize_segments(raw, false)?;
    if normalized.is_empty() {
        return Err(FilesDomainError::Domain(DomainError::InvalidInput {
            domain: DomainKind::Files,
            field: "path".into(),
            reason: "workspace file path must not be empty".into(),
        }));
    }
    Ok(normalized)
}

/// Return the parent directory of a normalized workspace path (`""` for top-level entries).
pub fn parent_dir(normalized_path: &str) -> &str {
    match normalized_path.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

/// Return the basename of a normalized workspace path.
pub fn file_name(normalized_path: &str) -> &str {
    match normalized_path.rsplit_once('/') {
        Some((_, name)) => name,
        None => normalized_path,
    }
}

fn validate_raw_safety(raw: &str) -> Result<(), FilesDomainError> {
    if raw.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(FilesDomainError::PathOutsideWorkspace {
            path: raw.to_owned(),
        });
    }
    if raw.contains('\\') {
        return Err(FilesDomainError::PathOutsideWorkspace {
            path: raw.to_owned(),
        });
    }
    if raw.starts_with('/') || raw.starts_with('~') {
        return Err(FilesDomainError::PathOutsideWorkspace {
            path: raw.to_owned(),
        });
    }
    if has_windows_drive_prefix(raw) {
        return Err(FilesDomainError::PathOutsideWorkspace {
            path: raw.to_owned(),
        });
    }
    Ok(())
}

fn normalize_segments(raw: &str, allow_empty: bool) -> Result<String, FilesDomainError> {
    let mut segments: Vec<&str> = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(FilesDomainError::PathOutsideWorkspace {
                path: raw.to_owned(),
            });
        }
        segments.push(segment);
    }

    if let Some(&first) = segments.first()
        && (has_windows_drive_prefix(first) || first.starts_with('~'))
    {
        return Err(FilesDomainError::PathOutsideWorkspace {
            path: raw.to_owned(),
        });
    }

    if segments.is_empty() && !allow_empty {
        return Err(FilesDomainError::Domain(DomainError::InvalidInput {
            domain: DomainKind::Files,
            field: "path".into(),
            reason: "workspace file path must not be empty".into(),
        }));
    }

    Ok(segments.join("/"))
}

fn has_windows_drive_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}
