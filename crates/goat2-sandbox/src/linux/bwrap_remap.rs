//! Mapping a target to the paths where a bind makes it visible.

use std::path::{Path, PathBuf};

use super::{is_same_or_ancestor_bytes, os_bytes, path_from_unix_bytes};

pub(super) fn remap_under_bind_os(
    bind_lexical: &Path,
    bind_canon: &Path,
    target_canon: &Path,
) -> Option<PathBuf> {
    let bind_lex_b = os_bytes(bind_lexical);
    let bind_can_b = os_bytes(bind_canon);
    let target_can_b = os_bytes(target_canon);
    if !is_same_or_ancestor_bytes(bind_can_b, target_can_b) {
        return None;
    }
    let mut suffix = target_can_b.strip_prefix(bind_can_b).unwrap_or(b"");
    while let Some(rest) = suffix.strip_prefix(b"/") {
        suffix = rest;
    }
    if suffix.is_empty() {
        return Some(bind_lexical.to_path_buf());
    }
    let mut out = Vec::with_capacity(bind_lex_b.len() + 1 + suffix.len());
    if bind_lex_b == b"/" {
        out.push(b'/');
        out.extend_from_slice(suffix);
    } else {
        let mut trimmed = bind_lex_b;
        while let Some(rest) = trimmed.strip_suffix(b"/") {
            trimmed = rest;
        }
        out.extend_from_slice(trimmed);
        out.push(b'/');
        out.extend_from_slice(suffix);
    }
    path_from_unix_bytes(out).ok()
}

#[cfg(target_os = "linux")]
pub(super) fn remap_mount_alias(lex: &Path, source: &Path, target: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    if target.starts_with(source) {
        return None;
    }
    let root = std::fs::metadata(source).ok()?;
    for parent in target.ancestors() {
        if let Ok(meta) = std::fs::metadata(parent)
            && (meta.dev(), meta.ino()) == (root.dev(), root.ino())
        {
            return remap_under_bind_os(lex, parent, target);
        }
    }
    None
}
