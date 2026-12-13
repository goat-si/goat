//! Apply one patch to the index or the working tree (`git_apply_patch`: the Changes panel's hunk
//! Stage / Unstage / Revert / Reapply). `git apply --check` runs first, so a patch that no longer
//! applies changes nothing. Paths are checked before git runs: a binary patch, an absolute path, a
//! `..` segment, a path into any `.git` folder (nested, any case, with the trailing dots or spaces
//! Windows drops, or its `GIT~1` short name), a `:` (an NTFS stream) and a symlink or submodule
//! entry (mode `120000` / `160000`) are refused, and git runs at the repository top level so
//! repository-relative paths mean what the diff meant.

use std::collections::BTreeSet;
use std::path::Path;

use goat2_contracts::{GitApplyPatchAction, GitApplyPatchResult};

use super::{
    Git, GitActionError, GitOptions, QUICK_TIMEOUT, ensure_repo_root, map_git_error,
    non_interactive_env, partial_commit,
};

/// Granularity tier for diff stage / unstage / revert operations (Part 6-02 §2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffTier {
    File,
    Section,
    Hunk,
}

/// One parsed unified diff hunk inside a single-file patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDiffHunk {
    pub index: usize,
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub header: Option<String>,
    /// Exact hunk lines (` `, `-`, `+`, and `\ No newline at end of file`), without trailing `\n`.
    pub body_lines: Vec<String>,
}

/// Parsed single-file unified diff used to build File / Section / Hunk patches cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFileDiff {
    pub path: String,
    pub header_lines: Vec<String>,
    pub is_new_file: bool,
    pub is_deleted_file: bool,
    pub is_rename_or_copy: bool,
    pub is_mode_change: bool,
    pub hunks: Vec<ParsedDiffHunk>,
}

/// Why a patch was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyPatchError {
    /// The patch is empty, binary, or names a path outside the repository.
    InvalidRequest(String),
    /// `cwd` is not inside a Git work tree.
    NotRepository,
    /// `git apply --check` refused it (the file changed since the diff was read); nothing changed.
    DoesNotApply(String),
    /// Git itself failed.
    Git(GitActionError),
}

fn invalid(message: impl Into<String>) -> ApplyPatchError {
    ApplyPatchError::InvalidRequest(message.into())
}

/// A path segment that names a `.git` folder on some file system: `.git` in any case, with the
/// trailing dots and spaces Windows ignores, or its 8.3 short name (`GIT~1`, `GIT~2`, ...).
fn names_git_dir(segment: &str) -> bool {
    let trimmed = segment.trim_end_matches(['.', ' ']);
    if trimmed.eq_ignore_ascii_case(".git") {
        return true;
    }
    let bytes = trimmed.as_bytes();
    bytes.len() > 4
        && bytes[..4].eq_ignore_ascii_case(b"git~")
        && bytes[4..].iter().all(u8::is_ascii_digit)
}

/// An extended header line that gives a file mode: `new file mode`, `deleted file mode`,
/// `old mode`, `new mode`, or the mode an unchanged-mode `index` line carries.
fn header_mode(line: &str) -> Option<&str> {
    if let Some(rest) = [
        "new file mode ",
        "deleted file mode ",
        "old mode ",
        "new mode ",
    ]
    .iter()
    .find_map(|prefix| line.strip_prefix(prefix))
    {
        return Some(rest.trim());
    }
    let mut parts = line.strip_prefix("index ")?.split_whitespace();
    parts.next()?;
    parts.next()
}

/// A repository-relative path from a patch header, refused when it could leave the repository.
fn checked_path(raw: &str) -> Result<String, ApplyPatchError> {
    if raw.is_empty()
        || raw.starts_with('"')
        || raw.starts_with('/')
        || raw.contains('\\')
        || raw.contains(':')
        || raw.chars().any(char::is_control)
    {
        return Err(invalid(format!("Unsupported path in patch: {raw}")));
    }
    let segments: Vec<&str> = raw.split('/').collect();
    if segments
        .iter()
        .any(|s| *s == ".." || *s == "." || s.is_empty())
    {
        return Err(invalid(format!("Patch path leaves the repository: {raw}")));
    }
    if segments.iter().any(|segment| names_git_dir(segment)) {
        return Err(invalid("A patch cannot change files inside .git."));
    }
    Ok(raw.to_owned())
}

/// `--- a/x` / `+++ b/x`: the path, or None for `/dev/null`. A tab ends the name (timestamps).
fn side_path(rest: &str, prefix: &str) -> Result<Option<String>, ApplyPatchError> {
    let name = rest.split('\t').next().unwrap_or(rest);
    if name == "/dev/null" {
        return Ok(None);
    }
    let Some(path) = name.strip_prefix(prefix) else {
        return Err(invalid(format!("Unsupported patch header: {name}")));
    };
    checked_path(path).map(Some)
}

/// Repository-relative paths a patch touches (new side first, old side for deletions), in order.
pub fn patch_paths(patch: &str) -> Result<Vec<String>, ApplyPatchError> {
    if patch.is_empty() || patch.len() > goat2_contracts::GIT_APPLY_PATCH_MAX_BYTES {
        return Err(invalid("The patch is empty or too large."));
    }
    let mut files: Vec<String> = Vec::new();
    let mut old_side: Option<String> = None;
    for raw_line in patch.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.starts_with("GIT binary patch") || line.starts_with("Binary files ") {
            return Err(invalid("Binary patches are not supported."));
        }
        if let Some(mode) = header_mode(line)
            && matches!(mode, "120000" | "160000")
        {
            return Err(invalid(
                "Patches that change symlinks or submodules are not supported.",
            ));
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            for part in rest.split(' ') {
                if let Some(path) = part.strip_prefix("a/").or_else(|| part.strip_prefix("b/")) {
                    checked_path(path)?;
                } else if part.starts_with('/') || part.starts_with('"') {
                    return Err(invalid(format!("Unsupported patch header: {rest}")));
                }
            }
        } else if let Some(rest) = line.strip_prefix("--- ") {
            old_side = side_path(rest, "a/")?;
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            let path = match side_path(rest, "b/")? {
                Some(path) => path,
                None => old_side
                    .take()
                    .ok_or_else(|| invalid("A patch side names no file."))?,
            };
            if !files.contains(&path) {
                files.push(path);
            }
        } else if let Some(rest) = ["rename from ", "rename to ", "copy from ", "copy to "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
        {
            checked_path(rest)?;
        }
    }
    if files.is_empty() {
        return Err(invalid("The patch names no file."));
    }
    Ok(files)
}

fn apply_args(action: GitApplyPatchAction, check: bool) -> Vec<&'static str> {
    let mut args = vec!["apply"];
    match action {
        GitApplyPatchAction::Stage => args.push("--cached"),
        GitApplyPatchAction::Unstage => args.extend(["--cached", "--reverse"]),
        GitApplyPatchAction::Revert => args.push("--reverse"),
        GitApplyPatchAction::Reapply => {}
    }
    args.extend(["--whitespace=nowarn", "--recount"]);
    if check {
        args.push("--check");
    }
    args
}

/// git's first stderr line without the repository's own folder in it.
fn refusal_message(stderr: &str, root: &Path) -> String {
    let root = root.to_string_lossy();
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("The patch no longer applies.");
    let line = line.replace(root.as_ref(), "");
    let line = line
        .strip_prefix("error: ")
        .unwrap_or(&line)
        .trim()
        .to_owned();
    if line.is_empty() {
        "The patch no longer applies.".to_owned()
    } else {
        line
    }
}

/// Checks, then applies, `patch` in the repository holding `cwd`.
///
/// Index-mutating actions (`Stage`, `Unstage`) execute inside an [`AtomicIndexSession`] over a
/// private `GIT_INDEX_FILE` copy so any apply failure or locked-file error leaves `.git/index`
/// and previously staged hunks 100% preserved.
pub async fn apply_patch(
    git: &Git,
    cwd: &Path,
    patch: &str,
    action: GitApplyPatchAction,
) -> Result<GitApplyPatchResult, ApplyPatchError> {
    let files = patch_paths(patch)?;
    let root = ensure_repo_root(git, cwd).await.map_err(|err| match err {
        GitActionError::Precondition(_) => ApplyPatchError::NotRepository,
        other => ApplyPatchError::Git(other),
    })?;
    let mutates_index = matches!(
        action,
        GitApplyPatchAction::Stage | GitApplyPatchAction::Unstage
    );
    if mutates_index {
        let session = partial_commit::AtomicIndexSession::prepare(git, &root)
            .await
            .map_err(ApplyPatchError::Git)?;
        for check in [true, false] {
            let base_args = apply_args(action, check);
            let args = session.with_config(&base_args);
            let out = git
                .run(
                    if check {
                        "git_actions.apply_patch.check"
                    } else {
                        "git_actions.apply_patch"
                    },
                    &root,
                    &args,
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: session.env(),
                        timeout: Some(QUICK_TIMEOUT),
                        stdin: Some(patch.to_owned()),
                        max_stderr: Some(16 * 1024),
                        ..Default::default()
                    },
                )
                .await
                .map_err(|err| ApplyPatchError::Git(session.map_error(err, &files)))?;
            if !out.success() {
                if let Some(locked) = session.classify_stderr(&out.stderr, &files) {
                    return Err(ApplyPatchError::Git(GitActionError::LockedFile(locked)));
                }
                return Err(ApplyPatchError::DoesNotApply(refusal_message(
                    &out.stderr,
                    &root,
                )));
            }
        }
        session.publish().await.map_err(ApplyPatchError::Git)?;
        return Ok(GitApplyPatchResult { action, files });
    }

    for check in [true, false] {
        let args = apply_args(action, check);
        let out = git
            .run(
                if check {
                    "git_actions.apply_patch.check"
                } else {
                    "git_actions.apply_patch"
                },
                &root,
                &args,
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    stdin: Some(patch.to_owned()),
                    max_stderr: Some(16 * 1024),
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| {
                if let Some(locked) =
                    partial_commit::classify_locked_file_error(&err.detail, &files, None)
                {
                    ApplyPatchError::Git(GitActionError::LockedFile(locked))
                } else {
                    ApplyPatchError::Git(map_git_error(err))
                }
            })?;
        if !out.success() {
            if let Some(locked) =
                partial_commit::classify_locked_file_error(&out.stderr, &files, None)
            {
                return Err(ApplyPatchError::Git(GitActionError::LockedFile(locked)));
            }
            return Err(ApplyPatchError::DoesNotApply(refusal_message(
                &out.stderr,
                &root,
            )));
        }
    }
    Ok(GitApplyPatchResult { action, files })
}

fn parse_hunk_range(token: &str, prefix: char) -> Result<(u32, u32), ApplyPatchError> {
    let rest = token
        .strip_prefix(prefix)
        .ok_or_else(|| invalid(format!("Malformed hunk header range: {token}")))?;
    if let Some((start_s, count_s)) = rest.split_once(',') {
        let start = start_s
            .parse::<u32>()
            .map_err(|_| invalid(format!("Invalid hunk line start: {token}")))?;
        let count = count_s
            .parse::<u32>()
            .map_err(|_| invalid(format!("Invalid hunk line count: {token}")))?;
        Ok((start, count))
    } else {
        let start = rest
            .parse::<u32>()
            .map_err(|_| invalid(format!("Invalid hunk line start: {token}")))?;
        Ok((start, 1))
    }
}

fn parse_hunk_header(line: &str) -> Result<(u32, u32, u32, u32, Option<String>), ApplyPatchError> {
    let rest = line
        .strip_prefix("@@ ")
        .ok_or_else(|| invalid("Malformed hunk header."))?;
    let (ranges, trailing) = rest
        .split_once(" @@")
        .ok_or_else(|| invalid("Malformed hunk header missing closing @@."))?;
    let mut parts = ranges.split_whitespace();
    let old_part = parts
        .next()
        .ok_or_else(|| invalid("Missing old range in hunk header."))?;
    let new_part = parts
        .next()
        .ok_or_else(|| invalid("Missing new range in hunk header."))?;
    if parts.next().is_some() {
        return Err(invalid("Unexpected extra tokens in hunk header."));
    }
    let (old_start, old_count) = parse_hunk_range(old_part, '-')?;
    let (new_start, new_count) = parse_hunk_range(new_part, '+')?;
    let ctx = trailing.trim();
    let header = (!ctx.is_empty()).then(|| ctx.to_owned());
    Ok((old_start, old_count, new_start, new_count, header))
}

/// Parses a single-file unified diff into file headers and individual [`ParsedDiffHunk`]s so
/// callers can slice exact Hunk-tier or Section-tier patches while preserving `\ No newline at
/// end of file` markers and path-safety invariants.
pub fn parse_file_diff(patch: &str) -> Result<ParsedFileDiff, ApplyPatchError> {
    let files = patch_paths(patch)?;
    if files.len() != 1 {
        return Err(invalid(
            "Expected a single-file diff when slicing section or hunk patches.",
        ));
    }
    let path = files[0].clone();
    let mut header_lines = Vec::new();
    let mut hunks = Vec::new();
    let mut is_new_file = false;
    let mut is_deleted_file = false;
    let mut is_rename_or_copy = false;
    let mut is_mode_change = false;
    let mut old_header_path: Option<String> = None;
    let mut new_header_path: Option<String> = None;
    let mut current: Option<ParsedDiffHunk> = None;
    let mut seen_diff_header = false;

    for raw_line in patch.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.starts_with("diff --git ") {
            if seen_diff_header {
                return Err(invalid(
                    "Multi-file patches are not supported for single-file hunk slicing.",
                ));
            }
            seen_diff_header = true;
        }
        if line.starts_with("@@ ") {
            if let Some(prev) = current.take() {
                hunks.push(prev);
            }
            let (old_start, old_count, new_start, new_count, header) = parse_hunk_header(line)?;
            current = Some(ParsedDiffHunk {
                index: hunks.len(),
                old_start,
                old_count,
                new_start,
                new_count,
                header,
                body_lines: Vec::new(),
            });
            continue;
        }
        if let Some(hunk) = current.as_mut() {
            if raw_line.is_empty() {
                continue;
            }
            if line == "\\ No newline at end of file" {
                hunk.body_lines.push(line.to_owned());
            } else if raw_line.starts_with(' ')
                || raw_line.starts_with('+')
                || raw_line.starts_with('-')
            {
                // Preserve raw_line verbatim (including trailing '\r' on CRLF files).
                hunk.body_lines.push(raw_line.to_owned());
            } else {
                return Err(invalid(format!("Unexpected line inside hunk: {line}")));
            }
        } else if !line.is_empty() {
            if line == "--- /dev/null" || line.starts_with("new file mode ") {
                is_new_file = true;
            }
            if line == "+++ /dev/null" || line.starts_with("deleted file mode ") {
                is_deleted_file = true;
            }
            if line.starts_with("rename from ")
                || line.starts_with("rename to ")
                || line.starts_with("copy from ")
                || line.starts_with("copy to ")
            {
                is_rename_or_copy = true;
            }
            if line.starts_with("old mode ") || line.starts_with("new mode ") {
                is_mode_change = true;
            }
            if let Some(rest) = line.strip_prefix("--- ") {
                old_header_path = side_path(rest, "a/")?;
            } else if let Some(rest) = line.strip_prefix("+++ ") {
                new_header_path = side_path(rest, "b/")?;
            }
            header_lines.push(line.to_owned());
        }
    }
    if let (Some(old_p), Some(new_p)) = (&old_header_path, &new_header_path)
        && old_p != new_p
    {
        is_rename_or_copy = true;
    }
    if let Some(last) = current.take() {
        hunks.push(last);
    }
    if hunks.is_empty() {
        return Err(invalid("The patch contains no hunks."));
    }
    Ok(ParsedFileDiff {
        path,
        header_lines,
        is_new_file,
        is_deleted_file,
        is_rename_or_copy,
        is_mode_change,
        hunks,
    })
}

/// Builds a standalone unified diff for a selected Section (one or more hunk indices) of `diff`
/// for `action`, recomputing hunk start line numbers from the cumulative deltas of only the
/// selected hunks so forward (`Stage`/`Reapply`) and reverse (`Unstage`/`Revert`) applications
/// never drift onto repeated blocks or fail on `-U0` patches.
///
/// Refuses partial slicing on `/dev/null` file create/delete or rename/copy patches, and omits
/// mode-change headers on partial slices so a text-only hunk action never flips executable bits.
pub fn build_section_patch(
    diff: &ParsedFileDiff,
    hunk_indices: &[usize],
    action: GitApplyPatchAction,
) -> Result<String, ApplyPatchError> {
    if hunk_indices.is_empty() {
        return Err(invalid("Select at least one hunk for a section patch."));
    }
    let mut selected = BTreeSet::new();
    for &idx in hunk_indices {
        if idx >= diff.hunks.len() {
            return Err(invalid(format!(
                "Hunk index {idx} is out of range (file has {} hunk(s)).",
                diff.hunks.len()
            )));
        }
        if !selected.insert(idx) {
            return Err(invalid(format!("Duplicate hunk index {idx} in section.")));
        }
    }
    let is_partial = selected.len() != diff.hunks.len();
    if is_partial && (diff.is_new_file || diff.is_deleted_file || diff.is_rename_or_copy) {
        return Err(invalid(
            "Partial hunk selection is not supported for newly created, deleted, renamed, or copied files.",
        ));
    }

    let mut out = String::new();
    for line in &diff.header_lines {
        if is_partial
            && diff.is_mode_change
            && (line.starts_with("old mode ") || line.starts_with("new mode "))
        {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }

    let reverse = matches!(
        action,
        GitApplyPatchAction::Unstage | GitApplyPatchAction::Revert
    );
    let mut selected_delta: i64 = 0;

    for idx in selected {
        let hunk = &diff.hunks[idx];
        let (adj_old_start, adj_new_start) = if !reverse {
            let new_start = if hunk.old_count > 0 && hunk.new_count > 0 {
                (i64::from(hunk.old_start) + selected_delta).max(1) as u32
            } else if hunk.old_count == 0 && hunk.new_count > 0 {
                (i64::from(hunk.old_start) + 1 + selected_delta).max(1) as u32
            } else if hunk.old_count > 0 && hunk.new_count == 0 {
                (i64::from(hunk.old_start) - 1 + selected_delta).max(0) as u32
            } else {
                hunk.new_start
            };
            (hunk.old_start, new_start)
        } else {
            let old_start = if hunk.old_count > 0 && hunk.new_count > 0 {
                (i64::from(hunk.new_start) - selected_delta).max(1) as u32
            } else if hunk.old_count == 0 && hunk.new_count > 0 {
                (i64::from(hunk.new_start) - 1 - selected_delta).max(0) as u32
            } else if hunk.old_count > 0 && hunk.new_count == 0 {
                (i64::from(hunk.new_start) + 1 - selected_delta).max(1) as u32
            } else {
                hunk.old_start
            };
            (old_start, hunk.new_start)
        };
        selected_delta += i64::from(hunk.new_count) - i64::from(hunk.old_count);

        out.push_str(&format!(
            "@@ -{},{} +{},{} @@",
            adj_old_start, hunk.old_count, adj_new_start, hunk.new_count
        ));
        if let Some(header) = &hunk.header {
            out.push(' ');
            out.push_str(header);
        }
        out.push('\n');
        for body_line in &hunk.body_lines {
            out.push_str(body_line);
            out.push('\n');
        }
    }
    Ok(out)
}

/// Builds a standalone unified diff for a single hunk (`DiffTier::Hunk`).
pub fn build_hunk_patch(
    diff: &ParsedFileDiff,
    hunk_index: usize,
    action: GitApplyPatchAction,
) -> Result<String, ApplyPatchError> {
    build_section_patch(diff, &[hunk_index], action)
}

/// Tier 3 (Hunk): stage, unstage, revert, or reapply one hunk of a single-file unified diff.
pub async fn apply_hunk_action(
    git: &Git,
    cwd: &Path,
    file_patch: &str,
    hunk_index: usize,
    action: GitApplyPatchAction,
) -> Result<GitApplyPatchResult, ApplyPatchError> {
    let parsed = parse_file_diff(file_patch)?;
    let hunk_patch = build_hunk_patch(&parsed, hunk_index, action)?;
    apply_patch(git, cwd, &hunk_patch, action).await
}

/// Tier 2 (Section): stage, unstage, revert, or reapply a selected section of hunks from a
/// single-file unified diff.
pub async fn apply_section_action(
    git: &Git,
    cwd: &Path,
    file_patch: &str,
    hunk_indices: &[usize],
    action: GitApplyPatchAction,
) -> Result<GitApplyPatchResult, ApplyPatchError> {
    let parsed = parse_file_diff(file_patch)?;
    let section_patch = build_section_patch(&parsed, hunk_indices, action)?;
    apply_patch(git, cwd, &section_patch, action).await
}

/// Tier 1 (File): atomically stage, unstage, or revert an entire repository-relative file path.
///
/// - `Stage`: runs `git add -A --literal-pathspecs -- <path>` inside [`AtomicIndexSession`],
///   preserving all existing staged hunks on locked-file failures.
/// - `Unstage`: runs `git reset --quiet HEAD -- <path>` (or `git rm --cached --ignore-unmatch`
///   on unborn HEAD) inside [`AtomicIndexSession`], preserving other files' staged hunks.
/// - `Revert`: restores a tracked file from the index (`git checkout -- <path>`) without ever
///   deleting untracked files, classifying working-tree lock failures cleanly.
pub async fn apply_file_action(
    git: &Git,
    cwd: &Path,
    path: &str,
    action: GitApplyPatchAction,
) -> Result<GitApplyPatchResult, ApplyPatchError> {
    let safe_path = checked_path(path)?;
    if matches!(action, GitApplyPatchAction::Reapply) {
        return Err(invalid(
            "File-tier reapply requires a unified patch via apply_patch.",
        ));
    }
    let root = ensure_repo_root(git, cwd).await.map_err(|err| match err {
        GitActionError::Precondition(_) => ApplyPatchError::NotRepository,
        other => ApplyPatchError::Git(other),
    })?;
    let files = vec![safe_path.clone()];

    match action {
        GitApplyPatchAction::Stage => {
            let session = partial_commit::AtomicIndexSession::prepare(git, &root)
                .await
                .map_err(ApplyPatchError::Git)?;
            let args = session.with_config(&["--literal-pathspecs", "add", "-A", "--", &safe_path]);
            git.run(
                "git_actions.file_stage",
                &root,
                &args,
                GitOptions {
                    env: session.env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| ApplyPatchError::Git(session.map_error(err, &files)))?;
            session.publish().await.map_err(ApplyPatchError::Git)?;
            Ok(GitApplyPatchResult { action, files })
        }
        GitApplyPatchAction::Unstage => {
            let has_head = git
                .run(
                    "git_actions.file_unstage.has_head",
                    &root,
                    &["rev-parse", "--verify", "--quiet", "HEAD"],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(|err| ApplyPatchError::Git(map_git_error(err)))?
                .success();
            let session = partial_commit::AtomicIndexSession::prepare(git, &root)
                .await
                .map_err(ApplyPatchError::Git)?;
            let args = if has_head {
                session.with_config(&[
                    "--literal-pathspecs",
                    "reset",
                    "--quiet",
                    "HEAD",
                    "--",
                    &safe_path,
                ])
            } else {
                session.with_config(&[
                    "--literal-pathspecs",
                    "rm",
                    "--cached",
                    "--ignore-unmatch",
                    "--",
                    &safe_path,
                ])
            };
            git.run(
                "git_actions.file_unstage",
                &root,
                &args,
                GitOptions {
                    env: session.env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| ApplyPatchError::Git(session.map_error(err, &files)))?;
            session.publish().await.map_err(ApplyPatchError::Git)?;
            Ok(GitApplyPatchResult { action, files })
        }
        GitApplyPatchAction::Revert => {
            let tracked = git
                .run(
                    "git_actions.file_revert.is_tracked",
                    &root,
                    &[
                        "--literal-pathspecs",
                        "ls-files",
                        "--error-unmatch",
                        "--",
                        &safe_path,
                    ],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(|err| ApplyPatchError::Git(map_git_error(err)))?;
            if !tracked.success() {
                return Err(ApplyPatchError::DoesNotApply(
                    "Cannot revert an untracked file.".to_owned(),
                ));
            }
            let out = git
                .run(
                    "git_actions.file_revert",
                    &root,
                    &["--literal-pathspecs", "checkout", "--", &safe_path],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        max_stderr: Some(16 * 1024),
                        ..Default::default()
                    },
                )
                .await
                .map_err(|err| {
                    if let Some(locked) =
                        partial_commit::classify_locked_file_error(&err.detail, &files, None)
                    {
                        ApplyPatchError::Git(GitActionError::LockedFile(locked))
                    } else {
                        ApplyPatchError::Git(map_git_error(err))
                    }
                })?;
            if !out.success() {
                if let Some(locked) =
                    partial_commit::classify_locked_file_error(&out.stderr, &files, None)
                {
                    return Err(ApplyPatchError::Git(GitActionError::LockedFile(locked)));
                }
                return Err(ApplyPatchError::DoesNotApply(refusal_message(
                    &out.stderr,
                    &root,
                )));
            }
            Ok(GitApplyPatchResult { action, files })
        }
        GitApplyPatchAction::Reapply => unreachable!("checked above"),
    }
}
