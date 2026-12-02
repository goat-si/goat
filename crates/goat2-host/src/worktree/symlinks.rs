//! Safe `symlinkDirectories` and `buildOutputs` handling from `goat.json` for worktrees.
//!
//! - `symlinkDirectories`: validates repo-relative directory paths strictly (zero path traversal,
//!   zero escapes outside the project root, never overwrites existing worktree paths) and creates
//!   directory symlinks from `<worktree>/<rel>` to `<project_root>/<rel>`.
//! - `buildOutputs`: validates, normalizes, and deduplicates repo-relative build output paths,
//!   integrates with `.worktreeinclude` and worktree hygiene/cleanup accounting so configured
//!   build outputs are never copied across worktrees and are recognized as regenerable artifacts.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use super::include::REFUSED_FOLDERS;
use crate::projects::load_goat_project_file;

/// Upper bound on filesystem entries traversed when measuring build-output directory sizes.
const MAX_ACCOUNTING_ENTRIES: usize = 100_000;

/// Result of applying configured `symlinkDirectories` to a newly created worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SymlinkDirectoriesReport {
    pub linked: Vec<String>,
    /// `(configured path, reason skipped)`.
    pub skipped: Vec<(String, String)>,
}

/// Validated, normalized `buildOutputs` resolved from project configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildOutputsConfig {
    /// Deduplicated, normalized repo-relative paths.
    pub paths: Vec<String>,
    /// `(raw configured entry, rejection reason)`.
    pub invalid: Vec<(String, String)>,
}

/// Disk-accounting entry for one configured build output path in a worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildOutputEntry {
    pub path: String,
    pub exists: bool,
    pub is_symlink: bool,
    pub bytes: u64,
}

/// Disk-accounting summary for configured `buildOutputs` in a worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildOutputsReport {
    pub entries: Vec<BuildOutputEntry>,
    pub total_bytes: u64,
    /// `(raw configured entry, rejection reason)`.
    pub invalid: Vec<(String, String)>,
}

/// Validates and normalizes a repository-relative path configured in `goat.json`.
///
/// Rejects empty strings, NUL bytes, backslashes, home-directory prefixes, Windows drive
/// prefixes, absolute paths, `..` traversal segments, and `.git` segments.
pub fn validate_relative_path(raw: &str) -> Result<(String, PathBuf), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("path must not be empty".to_owned());
    }
    if trimmed.contains('\0') {
        return Err("path must not contain NUL bytes".to_owned());
    }
    if trimmed.contains('\\') {
        return Err("path must use forward slashes ('/')".to_owned());
    }
    if trimmed.starts_with('~') {
        return Err("home-relative paths are not allowed".to_owned());
    }
    if trimmed.starts_with('/') || Path::new(trimmed).is_absolute() {
        return Err("absolute paths are not allowed".to_owned());
    }
    if trimmed.as_bytes().get(1) == Some(&b':') && trimmed.as_bytes()[0].is_ascii_alphabetic() {
        return Err("drive-prefixed paths are not allowed".to_owned());
    }

    let mut normalized_parts: Vec<String> = Vec::new();
    let mut rel_path = PathBuf::new();

    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err("path traversal ('..') is not allowed".to_owned());
        }
        let cleaned = segment
            .split(':')
            .next()
            .unwrap_or("")
            .trim_end_matches(['.', ' '])
            .to_ascii_uppercase();
        if cleaned == ".GIT" || cleaned == "GIT~1" {
            return Err(".git paths are not allowed".to_owned());
        }
        normalized_parts.push(segment.to_owned());
        rel_path.push(segment);
    }

    if normalized_parts.is_empty() {
        return Err("path must name a subdirectory or file inside the repository".to_owned());
    }

    // Double-check parsed components contain only Normal segments.
    for comp in rel_path.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err("path must contain only normal relative segments".to_owned());
        }
    }

    Ok((normalized_parts.join("/"), rel_path))
}

fn contains_git_segment(path: &Path) -> bool {
    path.components().any(|comp| match comp {
        Component::Normal(seg) => {
            let s = seg.to_string_lossy();
            let cleaned = s
                .split(':')
                .next()
                .unwrap_or("")
                .trim_end_matches(['.', ' '])
                .to_ascii_uppercase();
            cleaned == ".GIT" || cleaned == "GIT~1"
        }
        _ => false,
    })
}

/// Reads `goat.json` from `worktree` if a project file exists there, otherwise falls back to
/// `project_root`. An invalid `goat.json` in `worktree` is not silently bypassed.
fn load_effective_project_file(
    project_root: &Path,
    worktree: &Path,
) -> Option<goat2_contracts::GoatProjectFile> {
    if worktree
        .join(goat2_contracts::GOAT_PROJECT_FILE_NAME)
        .exists()
        || worktree
            .join(crate::projects::goat_file::LEGACY_PROJECT_FILE_NAME)
            .exists()
    {
        load_goat_project_file(worktree)
    } else {
        load_goat_project_file(project_root)
    }
}

/// Applies configured `symlinkDirectories` from `<project_root>/<rel>` into `<worktree>/<rel>`.
///
/// Guarantees:
/// - Rejects any non-relative or traversing path.
/// - Verifies the canonical source resides strictly inside `project_root` and is an existing
///   directory (and never inside `.git`).
/// - Never overwrites an existing file, directory, or symlink in `worktree`.
/// - Never traverses pre-existing symlinks in parent directories of `worktree`.
pub fn apply_symlink_directories(
    project_root: &Path,
    worktree: &Path,
    configured: &[String],
) -> SymlinkDirectoriesReport {
    let mut report = SymlinkDirectoriesReport::default();
    if configured.is_empty() {
        return report;
    }

    let canonical_project = match std::fs::canonicalize(project_root) {
        Ok(p) => p,
        Err(err) => {
            for entry in configured {
                report.skipped.push((
                    entry.clone(),
                    format!("project root could not be resolved: {err}"),
                ));
            }
            return report;
        }
    };
    let canonical_worktree = match std::fs::canonicalize(worktree) {
        Ok(p) => p,
        Err(err) => {
            for entry in configured {
                report.skipped.push((
                    entry.clone(),
                    format!("worktree path could not be resolved: {err}"),
                ));
            }
            return report;
        }
    };

    if canonical_project == canonical_worktree {
        for entry in configured {
            report.skipped.push((
                entry.clone(),
                "worktree is the same directory as project root".to_owned(),
            ));
        }
        return report;
    }

    let mut seen: HashSet<String> = HashSet::new();

    for raw in configured {
        let (normalized, rel_path) = match validate_relative_path(raw) {
            Ok(v) => v,
            Err(reason) => {
                report.skipped.push((raw.clone(), reason));
                continue;
            }
        };

        let dedup_key = normalized.to_ascii_lowercase();
        if !seen.insert(dedup_key) {
            report
                .skipped
                .push((normalized, "duplicate symlink directory entry".to_owned()));
            continue;
        }

        let source_candidate = canonical_project.join(&rel_path);
        match std::fs::symlink_metadata(&source_candidate) {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                report.skipped.push((
                    normalized,
                    "source directory does not exist in project root".to_owned(),
                ));
                continue;
            }
            Err(err) => {
                report.skipped.push((
                    normalized,
                    format!("source directory could not be inspected: {err}"),
                ));
                continue;
            }
        }

        let canonical_source = match std::fs::canonicalize(&source_candidate) {
            Ok(p) => p,
            Err(err) => {
                report.skipped.push((
                    normalized,
                    format!("source directory could not be canonicalized: {err}"),
                ));
                continue;
            }
        };

        if !canonical_source.starts_with(&canonical_project)
            || canonical_source == canonical_project
        {
            report.skipped.push((
                normalized,
                "source path resolves outside project root".to_owned(),
            ));
            continue;
        }

        if let Ok(rel_real) = canonical_source.strip_prefix(&canonical_project)
            && contains_git_segment(rel_real)
        {
            report
                .skipped
                .push((normalized, "source path resolves inside .git".to_owned()));
            continue;
        }

        if !canonical_source.is_dir() {
            report
                .skipped
                .push((normalized, "source path is not a directory".to_owned()));
            continue;
        }

        // Verify no existing ancestor in the worktree is a symlink or non-directory.
        let components: Vec<&std::ffi::OsStr> = rel_path
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s),
                _ => None,
            })
            .collect();
        let parent_components = &components[..components.len().saturating_sub(1)];

        let mut cur = canonical_worktree.clone();
        let mut parent_invalid: Option<String> = None;
        let mut dirs_to_create: Vec<PathBuf> = Vec::new();
        for seg in parent_components {
            cur.push(seg);
            match std::fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        parent_invalid = Some("target parent path is a symlink".to_owned());
                        break;
                    }
                    if !meta.file_type().is_dir() {
                        parent_invalid = Some("target parent path is not a directory".to_owned());
                        break;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    dirs_to_create.push(cur.clone());
                }
                Err(err) => {
                    parent_invalid =
                        Some(format!("target parent path could not be inspected: {err}"));
                    break;
                }
            }
        }
        if let Some(reason) = parent_invalid {
            report.skipped.push((normalized, reason));
            continue;
        }

        let target_path = canonical_worktree.join(&rel_path);
        match std::fs::symlink_metadata(&target_path) {
            Ok(_) => {
                report.skipped.push((
                    normalized,
                    "target path already exists in worktree".to_owned(),
                ));
                continue;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                report.skipped.push((
                    normalized,
                    format!("target path could not be inspected: {err}"),
                ));
                continue;
            }
        }

        // Create missing parent directories safely inside the worktree.
        let mut mkdir_error: Option<String> = None;
        for dir in &dirs_to_create {
            if let Err(err) = std::fs::create_dir(dir)
                && err.kind() != std::io::ErrorKind::AlreadyExists
            {
                mkdir_error = Some(format!("could not create parent directory: {err}"));
                break;
            }
            match std::fs::symlink_metadata(dir) {
                Ok(meta) if !meta.file_type().is_symlink() && meta.file_type().is_dir() => {}
                Ok(_) => {
                    mkdir_error =
                        Some("target parent path became a symlink or non-directory".to_owned());
                    break;
                }
                Err(err) => {
                    mkdir_error = Some(format!("could not verify created parent directory: {err}"));
                    break;
                }
            }
        }
        if let Some(reason) = mkdir_error {
            report.skipped.push((normalized, reason));
            continue;
        }

        // Verify the parent resolves inside canonical_worktree before creating the symlink.
        if let Some(parent) = target_path.parent() {
            match std::fs::canonicalize(parent) {
                Ok(real_parent) if real_parent.starts_with(&canonical_worktree) => {}
                Ok(_) => {
                    report.skipped.push((
                        normalized,
                        "target parent resolves outside worktree".to_owned(),
                    ));
                    continue;
                }
                Err(err) => {
                    report.skipped.push((
                        normalized,
                        format!("target parent could not be verified: {err}"),
                    ));
                    continue;
                }
            }
        }

        match create_dir_symlink(&canonical_source, &target_path) {
            Ok(()) => report.linked.push(normalized),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                report.skipped.push((
                    normalized,
                    "target path already exists in worktree".to_owned(),
                ));
            }
            Err(err) => {
                report.skipped.push((
                    normalized,
                    format!("failed to create directory symlink: {err}"),
                ));
            }
        }
    }

    report
}

#[cfg(unix)]
fn create_dir_symlink(source: &Path, target: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, target)
}

#[cfg(windows)]
fn create_dir_symlink(source: &Path, target: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(source, target)
}

/// Reads `symlinkDirectories` from the effective project `goat.json` and applies them to
/// `worktree`. Returns `None` when no `symlinkDirectories` are configured.
pub fn apply_project_symlink_directories(
    project_root: &Path,
    worktree: &Path,
) -> Option<SymlinkDirectoriesReport> {
    let file = load_effective_project_file(project_root, worktree)?;
    let configured = file.symlink_directories?;
    if configured.is_empty() {
        return None;
    }
    let raw: Vec<String> = configured
        .into_iter()
        .map(|p| p.as_str().to_owned())
        .collect();
    Some(apply_symlink_directories(project_root, worktree, &raw))
}

/// Validates, normalizes, and deduplicates configured `buildOutputs` entries.
pub fn resolve_build_outputs(configured: &[String]) -> BuildOutputsConfig {
    let mut config = BuildOutputsConfig::default();
    let mut seen: HashSet<String> = HashSet::new();

    for raw in configured {
        match validate_relative_path(raw) {
            Ok((normalized, _)) => {
                let key = normalized.to_ascii_lowercase();
                if seen.insert(key) {
                    config.paths.push(normalized);
                }
            }
            Err(reason) => {
                config.invalid.push((raw.clone(), reason));
            }
        }
    }

    config
}

/// Loads and validates `buildOutputs` from `goat.json` at `workspace_root`.
pub fn load_project_build_outputs(workspace_root: &Path) -> BuildOutputsConfig {
    let Some(file) = load_goat_project_file(workspace_root) else {
        return BuildOutputsConfig::default();
    };
    let Some(entries) = file.build_outputs else {
        return BuildOutputsConfig::default();
    };
    let raw: Vec<String> = entries.into_iter().map(|p| p.as_str().to_owned()).collect();
    resolve_build_outputs(&raw)
}

/// Loads `buildOutputs` from the effective project file (`worktree` first if present, else
/// `project_root`).
pub fn load_effective_build_outputs(project_root: &Path, worktree: &Path) -> BuildOutputsConfig {
    let Some(file) = load_effective_project_file(project_root, worktree) else {
        return BuildOutputsConfig::default();
    };
    let Some(entries) = file.build_outputs else {
        return BuildOutputsConfig::default();
    };
    let raw: Vec<String> = entries.into_iter().map(|p| p.as_str().to_owned()).collect();
    resolve_build_outputs(&raw)
}

/// Checks whether `relative_path` matches or lies beneath any configured `buildOutputs` entry
/// (ASCII case-insensitive on segments, matching cross-platform filesystem behavior).
pub fn matches_configured_build_output(
    relative_path: &str,
    configured_outputs: &[String],
) -> Option<String> {
    let candidate_parts: Vec<&str> = relative_path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if candidate_parts.is_empty() {
        return None;
    }

    for output in configured_outputs {
        let out_parts: Vec<&str> = output
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        if out_parts.is_empty() || candidate_parts.len() < out_parts.len() {
            continue;
        }
        if out_parts
            .iter()
            .zip(candidate_parts.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            return Some(output.clone());
        }
    }
    None
}

/// Returns the matching built-in or configured build-output root if `relative_path` is a build
/// output path.
pub fn matches_any_build_output(
    relative_path: &str,
    configured_outputs: &[String],
) -> Option<String> {
    let candidate_parts: Vec<&str> = relative_path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    for segment in &candidate_parts {
        if let Some(builtin) = REFUSED_FOLDERS
            .iter()
            .copied()
            .find(|r| segment.eq_ignore_ascii_case(r))
        {
            return Some(builtin.to_owned());
        }
    }
    matches_configured_build_output(relative_path, configured_outputs)
}

/// Inspects configured `buildOutputs` inside `worktree` for disk accounting and worktree hygiene.
/// Never follows symlinks when computing sizes.
pub fn inspect_build_outputs(worktree: &Path, configured: &[String]) -> BuildOutputsReport {
    let resolved = resolve_build_outputs(configured);
    let mut report = BuildOutputsReport {
        entries: Vec::with_capacity(resolved.paths.len()),
        total_bytes: 0,
        invalid: resolved.invalid,
    };

    let Ok(canonical_worktree) = std::fs::canonicalize(worktree) else {
        for path in resolved.paths {
            report.entries.push(BuildOutputEntry {
                path,
                exists: false,
                is_symlink: false,
                bytes: 0,
            });
        }
        return report;
    };

    for path in resolved.paths {
        let full = canonical_worktree.join(&path);
        match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.file_type().is_symlink() => {
                report.entries.push(BuildOutputEntry {
                    path,
                    exists: true,
                    is_symlink: true,
                    bytes: 0,
                });
            }
            Ok(meta) if meta.file_type().is_file() => {
                let bytes = meta.len();
                report.total_bytes = report.total_bytes.saturating_add(bytes);
                report.entries.push(BuildOutputEntry {
                    path,
                    exists: true,
                    is_symlink: false,
                    bytes,
                });
            }
            Ok(meta) if meta.file_type().is_dir() => {
                let bytes = dir_size_no_follow(&full);
                report.total_bytes = report.total_bytes.saturating_add(bytes);
                report.entries.push(BuildOutputEntry {
                    path,
                    exists: true,
                    is_symlink: false,
                    bytes,
                });
            }
            _ => {
                report.entries.push(BuildOutputEntry {
                    path,
                    exists: false,
                    is_symlink: false,
                    bytes: 0,
                });
            }
        }
    }

    report
}

fn dir_size_no_follow(root: &Path) -> u64 {
    let mut total: u64 = 0;
    let mut visited: usize = 0;
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_ACCOUNTING_ENTRIES {
                return total;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.file_type().is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.file_type().is_dir() {
                stack.push(path);
            }
        }
    }

    total
}
