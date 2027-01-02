//! Branch totals via `diff-index -M --numstat -z` against the merge base (empty tree for unborn
//! HEAD), plus bounded line counts for regular nonbinary untracked files. Never lock or write the
//! index. GOAT 1 `apps/server/src/vcs/GitVcsDriverCore.ts:2781-2870` @ `9a305e95e5b`.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use goat2_contracts::GitBranchChanges;

use crate::worktree::git::{Git, GitOptions, QUICK_TIMEOUT};

use super::{
    GitActionError, ensure_repo_root, is_unborn_head_stderr, map_git_error, non_interactive_env,
    parse_numstat_z_entries, partial_commit, upstream, validate_file_path,
};

/// Result of screening a unified local diff against the shared credential denylist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilteredLocalDiff {
    pub diff: String,
    pub withheld_count: usize,
}

/// Result of screening untracked or status file paths against the shared credential denylist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilteredPaths {
    pub kept: Vec<String>,
    pub withheld_count: usize,
}

/// Returns `true` when `rel_path` (under `root`) matches the shared credential/secret denylist,
/// including multi-account CLI homes/stores (`.omo/agent/auth.json`, `.pi/`, `.grok/`,
/// `.config/gh/hosts.yml`, `.hermes/`, `.devin/`, `.kimi/`, `.config/github-copilot/`, and
/// numbered/suffixed account-profile variants), without inspecting `root`'s own parent directories.
pub fn is_denied_local_diff_path(root: &Path, rel_path: &str) -> bool {
    goat2_host_assets::files::policy::is_secret_repo_relative_path(root, rel_path)
}

/// Screens untracked file paths against the shared credential denylist, returning kept paths and
/// the deterministic number of withheld entries.
pub fn filter_untracked_paths(root: &Path, paths: Vec<String>) -> FilteredPaths {
    let mut kept = Vec::with_capacity(paths.len());
    let mut withheld_count = 0usize;
    for path in paths {
        if is_denied_local_diff_path(root, &path) {
            withheld_count += 1;
        } else {
            kept.push(path);
        }
    }
    FilteredPaths {
        kept,
        withheld_count,
    }
}

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut bytes = Vec::with_capacity(inner.len());
        let raw_bytes = inner.as_bytes();
        let mut i = 0;
        while i < raw_bytes.len() {
            if raw_bytes[i] == b'\\' && i + 1 < raw_bytes.len() {
                match raw_bytes[i + 1] {
                    b'\\' => {
                        bytes.push(b'\\');
                        i += 2;
                    }
                    b'"' => {
                        bytes.push(b'"');
                        i += 2;
                    }
                    b't' => {
                        bytes.push(b'\t');
                        i += 2;
                    }
                    b'n' => {
                        bytes.push(b'\n');
                        i += 2;
                    }
                    b'r' => {
                        bytes.push(b'\r');
                        i += 2;
                    }
                    b'0'..=b'7' if i + 3 < raw_bytes.len() => {
                        if let Ok(text) = std::str::from_utf8(&raw_bytes[i + 1..i + 4])
                            && let Ok(val) = u8::from_str_radix(text, 8)
                        {
                            bytes.push(val);
                            i += 4;
                            continue;
                        }
                        bytes.push(raw_bytes[i + 1]);
                        i += 2;
                    }
                    other => {
                        bytes.push(other);
                        i += 2;
                    }
                }
            } else {
                bytes.push(raw_bytes[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        trimmed.to_owned()
    }
}

fn strip_git_diff_prefix(path: &str) -> &str {
    for prefix in ["a/", "b/", "i/", "w/", "c/", "o/"] {
        if let Some(stripped) = path.strip_prefix(prefix) {
            return stripped;
        }
    }
    path
}

fn strip_diff_side_prefix(raw: &str) -> Option<String> {
    let without_ts = raw.split('\t').next().unwrap_or(raw).trim();
    if without_ts == "/dev/null" {
        return None;
    }
    let unquoted = unquote_git_path(without_ts);
    Some(strip_git_diff_prefix(&unquoted).to_owned())
}

fn parse_diff_git_header_paths(rest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let trimmed = rest.trim();
    if trimmed.starts_with('"') {
        // Parse two C-quoted tokens separated by space.
        let mut chars = trimmed.char_indices().peekable();
        while let Some(&(start, ch)) = chars.peek() {
            if ch == ' ' {
                chars.next();
                continue;
            }
            if ch == '"' {
                chars.next();
                let mut escaped = false;
                let mut end = trimmed.len();
                for (idx, c) in chars.by_ref() {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '"' {
                        end = idx + 1;
                        break;
                    }
                }
                let unquoted = unquote_git_path(&trimmed[start..end]);
                out.push(strip_git_diff_prefix(&unquoted).to_owned());
            } else {
                let mut end = trimmed.len();
                for (idx, c) in chars.by_ref() {
                    if c == ' ' {
                        end = idx;
                        break;
                    }
                }
                let tok = &trimmed[start..end];
                out.push(strip_git_diff_prefix(tok).to_owned());
            }
        }
        return out;
    }
    for sep in [" b/", " w/", " i/", " c/", " o/"] {
        if let Some((left, right)) = trimmed.split_once(sep) {
            out.push(strip_git_diff_prefix(left).to_owned());
            out.push(right.to_owned());
            return out;
        }
    }
    out
}

fn section_mentions_denied_path(root: &Path, section: &str) -> bool {
    for raw_line in section.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if parse_diff_git_header_paths(rest)
                .iter()
                .any(|p| is_denied_local_diff_path(root, p))
            {
                return true;
            }
        } else if let Some(rest) = line.strip_prefix("--- ") {
            if strip_diff_side_prefix(rest).is_some_and(|p| is_denied_local_diff_path(root, &p)) {
                return true;
            }
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            if strip_diff_side_prefix(rest).is_some_and(|p| is_denied_local_diff_path(root, &p)) {
                return true;
            }
        } else if let Some(rest) = ["rename from ", "rename to ", "copy from ", "copy to "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
        {
            let path = unquote_git_path(rest);
            if is_denied_local_diff_path(root, &path) {
                return true;
            }
        } else if let Some(rest) = line.strip_prefix("Binary files ")
            && let Some((left, right)) = rest.split_once(" and ")
        {
            let right = right.strip_suffix(" differ").unwrap_or(right);
            if strip_diff_side_prefix(left).is_some_and(|p| is_denied_local_diff_path(root, &p))
                || strip_diff_side_prefix(right)
                    .is_some_and(|p| is_denied_local_diff_path(root, &p))
            {
                return true;
            }
        } else if line.starts_with("@@ ") {
            break;
        }
    }
    false
}

/// Screens both `from` and `to` paths of every file diff section in `raw_diff` against the shared
/// credential denylist, stripping matching sections (all their hunks) and returning deterministic
/// `withheld_count`.
pub fn filter_unified_diff_paths(root: &Path, raw_diff: &str) -> FilteredLocalDiff {
    if raw_diff.is_empty() {
        return FilteredLocalDiff {
            diff: String::new(),
            withheld_count: 0,
        };
    }
    let mut sections: Vec<(bool, String)> = Vec::new();
    let mut current = String::new();
    let mut in_section = false;
    for chunk in raw_diff.split_inclusive('\n') {
        if chunk.starts_with("diff --git ") {
            if !current.is_empty() {
                sections.push((in_section, std::mem::take(&mut current)));
            }
            in_section = true;
        }
        current.push_str(chunk);
    }
    if !current.is_empty() {
        let is_diff_section = in_section
            || current
                .lines()
                .any(|l| l.starts_with("--- ") || l.starts_with("+++ "));
        sections.push((is_diff_section, current));
    }

    let mut diff = String::with_capacity(raw_diff.len());
    let mut withheld_count = 0usize;
    for (is_diff_section, section) in sections {
        if is_diff_section && section_mentions_denied_path(root, &section) {
            withheld_count += 1;
        } else {
            diff.push_str(&section);
        }
    }
    FilteredLocalDiff {
        diff,
        withheld_count,
    }
}

/// Maximum number of untracked files scanned for branch-change line totals.
const MAX_UNTRACKED_FILES: usize = 128;
/// Maximum bytes read from a single untracked file when counting lines.
const MAX_UNTRACKED_FILE_BYTES: usize = 1_048_576;
/// Maximum cumulative bytes read across all untracked files in one status read.
const MAX_UNTRACKED_TOTAL_BYTES: usize = 4 * 1_048_576;
/// Number of leading bytes checked for NUL when classifying a file as binary (matches Git).
const BINARY_SNIFF_BYTES: usize = 8_000;

/// Strips `refs/remotes/` or `refs/heads/` into the short human-readable base label shown in the
/// Changes row (e.g. `origin/main` or `main`).
fn display_base_ref(full_ref: &str) -> String {
    full_ref
        .strip_prefix("refs/remotes/")
        .or_else(|| full_ref.strip_prefix("refs/heads/"))
        .unwrap_or(full_ref)
        .to_owned()
}

/// Computes `git merge-base <base> HEAD`, returning `None` if there is no common ancestor.
async fn resolve_merge_base(git: &Git, cwd: &Path, base_ref: &str) -> Option<String> {
    let out = git
        .run(
            "git_actions.branch_changes.merge_base",
            cwd,
            &["merge-base", "--", base_ref, "HEAD"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    let oid = out.stdout.trim();
    (out.success() && !oid.is_empty()).then(|| oid.to_owned())
}

/// Computes the empty tree hash for unborn-HEAD repos (supports both SHA-1 and SHA-256 repos).
async fn read_empty_tree_hash(git: &Git, cwd: &Path) -> Option<String> {
    let out = git
        .run(
            "git_actions.branch_changes.empty_tree",
            cwd,
            &["hash-object", "-t", "tree", "--stdin"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                stdin: Some(String::new()),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    let oid = out.stdout.trim();
    (out.success() && !oid.is_empty()).then(|| oid.to_owned())
}

/// Lists individual untracked file paths under `root` (`git ls-files --others --exclude-standard -z`),
/// bounded to [`MAX_UNTRACKED_FILES`] so large untracked directories never stall status reads.
async fn list_untracked_files(git: &Git, root: &Path) -> Vec<String> {
    list_untracked_files_in_dirs(git, root, &[]).await
}

/// Lists individual untracked file paths under `root`, optionally restricted to `dirs` (used to
/// expand collapsed porcelain `--untracked-files=normal` directories for credential screening).
pub(super) async fn list_untracked_files_in_dirs(
    git: &Git,
    root: &Path,
    dirs: &[String],
) -> Vec<String> {
    let mut args: Vec<&str> = Vec::with_capacity(6 + dirs.len());
    args.extend([
        "--literal-pathspecs",
        "ls-files",
        "--others",
        "--exclude-standard",
        "-z",
    ]);
    if !dirs.is_empty() {
        args.push("--");
        args.extend(dirs.iter().map(String::as_str));
    }
    let Ok(out) = git
        .run(
            "git_actions.branch_changes.untracked",
            root,
            &args,
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
    else {
        return Vec::new();
    };
    if !out.success() {
        return Vec::new();
    }
    out.stdout
        .split('\0')
        .filter(|s| !s.is_empty())
        .take(MAX_UNTRACKED_FILES)
        .map(str::to_owned)
        .collect()
}

/// Counts text lines across bounded non-binary regular untracked files inside `root`.
/// Uses `symlink_metadata` so symlinks, FIFOs, and directories are never followed or opened.
fn count_untracked_lines(root: &Path, paths: &[String]) -> u32 {
    let mut total_lines: u32 = 0;
    let mut total_bytes: usize = 0;
    for rel in paths {
        if total_bytes >= MAX_UNTRACKED_TOTAL_BYTES {
            break;
        }
        let full = root.join(rel);
        let Ok(meta) = std::fs::symlink_metadata(&full) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let file_len = meta.len() as usize;
        if file_len == 0 || file_len > MAX_UNTRACKED_FILE_BYTES {
            continue;
        }
        if total_bytes.saturating_add(file_len) > MAX_UNTRACKED_TOTAL_BYTES {
            continue;
        }
        let Ok(mut file) = std::fs::File::open(&full) else {
            continue;
        };
        let mut buf = Vec::with_capacity(file_len.min(MAX_UNTRACKED_FILE_BYTES));
        let Ok(read_len) = file
            .by_ref()
            .take((MAX_UNTRACKED_FILE_BYTES + 1) as u64)
            .read_to_end(&mut buf)
        else {
            continue;
        };
        if read_len == 0 || read_len > MAX_UNTRACKED_FILE_BYTES {
            continue;
        }
        total_bytes = total_bytes.saturating_add(read_len);
        let sniff_end = read_len.min(BINARY_SNIFF_BYTES);
        if buf[..sniff_end].contains(&0) {
            continue;
        }
        let newlines = buf.iter().filter(|&&b| b == b'\n').count();
        let lines = if buf.ends_with(b"\n") {
            newlines
        } else {
            newlines + 1
        };
        total_lines = total_lines.saturating_add(u32::try_from(lines).unwrap_or(u32::MAX));
    }
    total_lines
}

/// Context passed to [`read_branch_change_totals`].
pub(super) struct BranchChangesInput<'a> {
    pub cwd: &'a Path,
    pub root_path: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub is_default_ref: bool,
    pub primary_remote: Option<&'a str>,
    pub default_branch: Option<&'a str>,
    pub has_untracked: bool,
}

/// Computes branch-vs-base diff totals (`GitBranchChanges`) for `cwd`.
pub(super) async fn read_branch_change_totals(
    git: &Git,
    input: BranchChangesInput<'_>,
) -> Option<GitBranchChanges> {
    let worktree_root = input.root_path.map(Path::new).unwrap_or(input.cwd);

    // Resolve merge-base against the comparison base ref for non-default branches.
    let (display_base, compare_ref) =
        if let Some(b) = input.branch.filter(|_| !input.is_default_ref) {
            if let Some(full_base) = upstream::resolve_base(
                git,
                worktree_root,
                b,
                input.primary_remote,
                input.default_branch,
            )
            .await
                && let Some(mb) = resolve_merge_base(git, worktree_root, &full_base).await
            {
                (Some(display_base_ref(&full_base)), mb)
            } else {
                (None, "HEAD".to_owned())
            }
        } else {
            (None, "HEAD".to_owned())
        };

    let run_numstat = |target: String| async move {
        git.run(
            "git_actions.branch_changes.numstat",
            worktree_root,
            &["diff-index", "-M", "--numstat", "-z", &target, "--"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
    };

    let mut diff_out = run_numstat(compare_ref.clone()).await.ok()?;
    if !diff_out.success() && compare_ref == "HEAD" && is_unborn_head_stderr(&diff_out.stderr) {
        let empty_tree = read_empty_tree_hash(git, worktree_root).await?;
        diff_out = run_numstat(empty_tree).await.ok()?;
    }
    if !diff_out.success() {
        return None;
    }

    let numstat_entries = parse_numstat_z_entries(&diff_out.stdout);
    let mut insertions: u32 = 0;
    let mut deletions: u32 = 0;
    for entry in numstat_entries {
        let denied = is_denied_local_diff_path(worktree_root, &entry.to_path)
            || entry
                .from_path
                .as_deref()
                .is_some_and(|from| is_denied_local_diff_path(worktree_root, from));
        if denied {
            continue;
        }
        insertions = insertions.saturating_add(entry.insertions);
        deletions = deletions.saturating_add(entry.deletions);
    }

    if input.has_untracked {
        let untracked_files = filter_untracked_paths(
            worktree_root,
            list_untracked_files(git, worktree_root).await,
        )
        .kept;
        if !untracked_files.is_empty() {
            let root_owned = worktree_root.to_path_buf();
            let extra = tokio::task::spawn_blocking(move || {
                count_untracked_lines(&root_owned, &untracked_files)
            })
            .await
            .unwrap_or(0);
            insertions = insertions.saturating_add(extra);
        }
    }

    Some(GitBranchChanges {
        base_ref: display_base,
        insertions,
        deletions,
    })
}

/// Returns whether any porcelain status entry represents an untracked path.
pub(super) fn has_untracked_entries(
    status_paths: &BTreeSet<String>,
    tracked_paths: &BTreeSet<String>,
) -> bool {
    status_paths.len() > tracked_paths.len()
}

/// Per-file diff tier summary read without ever writing to or locking `.git/index`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiffTierSummary {
    pub path: String,
    pub staged_hunks: u32,
    pub unstaged_hunks: u32,
    pub untracked: bool,
    pub index_locked: bool,
}

fn count_diff_hunks(diff_stdout: &str) -> u32 {
    let count = diff_stdout
        .lines()
        .filter(|line| line.starts_with("@@ "))
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// Reads per-file staged/unstaged hunk counts, untracked status, and passive `.git/index.lock`
/// presence using the shared index-path resolver without ever locking or mutating `.git/index`.
pub async fn read_file_diff_tier_summary(
    git: &Git,
    cwd: &Path,
    path: &str,
) -> Result<FileDiffTierSummary, GitActionError> {
    validate_file_path(path)?;
    let root = ensure_repo_root(git, cwd).await?;
    let index_locked = match partial_commit::resolve_repo_index_path(git, &root).await {
        Ok(index_path) => {
            let mut lock_os = index_path.into_os_string();
            lock_os.push(".lock");
            std::path::PathBuf::from(lock_os).exists()
        }
        Err(_) => false,
    };
    if is_denied_local_diff_path(&root, path) {
        return Ok(FileDiffTierSummary {
            path: path.to_owned(),
            staged_hunks: 0,
            unstaged_hunks: 0,
            untracked: false,
            index_locked,
        });
    }

    let staged_out = git
        .run(
            "git_actions.branch_changes.staged_hunks",
            &root,
            &[
                "-c",
                "diff.relative=false",
                "-c",
                "diff.noprefix=false",
                "-c",
                "diff.mnemonicPrefix=false",
                "--literal-pathspecs",
                "diff",
                "--cached",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "-U3",
                "--",
                path,
            ],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    // Plumbing `diff-files`: porcelain `git diff` may refresh and rewrite the index when it finds
    // stat-dirty entries; `diff-files` only reads it.
    let unstaged_out = git
        .run(
            "git_actions.branch_changes.unstaged_hunks",
            &root,
            &[
                "-c",
                "diff.relative=false",
                "-c",
                "diff.noprefix=false",
                "-c",
                "diff.mnemonicPrefix=false",
                "--literal-pathspecs",
                "diff-files",
                "-p",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "-U3",
                "--",
                path,
            ],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    let untracked_out = git
        .run(
            "git_actions.branch_changes.file_untracked",
            &root,
            &[
                "--literal-pathspecs",
                "ls-files",
                "--others",
                "--exclude-standard",
                "--",
                path,
            ],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;

    Ok(FileDiffTierSummary {
        path: path.to_owned(),
        staged_hunks: if staged_out.success() {
            let filtered = filter_unified_diff_paths(&root, &staged_out.stdout);
            count_diff_hunks(&filtered.diff)
        } else {
            0
        },
        unstaged_hunks: if unstaged_out.success() {
            let filtered = filter_unified_diff_paths(&root, &unstaged_out.stdout);
            count_diff_hunks(&filtered.diff)
        } else {
            0
        },
        untracked: untracked_out.success() && !untracked_out.stdout.trim().is_empty(),
        index_locked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::git_actions::upstream_tests::{repo, run};
    use crate::forge::git_actions::{GitStatusOptions, read_git_status_with_options};

    #[tokio::test]
    async fn branch_changes_sums_committed_unstaged_and_untracked_lines_against_base() {
        let (_dir, _bare, work) = repo();
        run(&work, &["checkout", "-b", "feat/totals"]);
        // Commit 3 lines on the feature branch.
        std::fs::write(work.join("committed.txt"), "a\nb\nc\n").unwrap();
        run(&work, &["add", "committed.txt"]);
        run(&work, &["commit", "-q", "-m", "feat: add 3 lines"]);
        // Add 2 unstaged lines to committed.txt and 4 untracked lines in a subdir.
        std::fs::write(work.join("committed.txt"), "a\nb\nc\nd\ne\n").unwrap();
        std::fs::create_dir_all(work.join("sub")).unwrap();
        std::fs::write(work.join("sub/new.txt"), "1\n2\n3\n4").unwrap();
        // Add a binary untracked file (NUL byte -> must contribute 0 lines).
        std::fs::write(work.join("bin.dat"), b"\x00\x01\n\x02\n").unwrap();

        let status = read_git_status_with_options(
            &Git::default(),
            &work,
            GitStatusOptions {
                include_branch_changes: true,
            },
        )
        .await
        .expect("git status");

        let branch = status.branch_changes.expect("branch_changes populated");
        assert_eq!(branch.base_ref.as_deref(), Some("origin/main"));
        // 5 lines in committed.txt (3 committed + 2 unstaged) + 4 lines in sub/new.txt = 9.
        assert_eq!(branch.insertions, 9);
        assert_eq!(branch.deletions, 0);
        // Working tree sees only the 2 unstaged tracked lines against HEAD.
        assert_eq!(status.working_tree.insertions, 2);
        assert_eq!(status.working_tree.deletions, 0);
    }

    #[tokio::test]
    async fn default_branch_reports_null_base_ref_and_working_tree_plus_untracked() {
        let (_dir, _bare, work) = repo();
        std::fs::write(work.join("untracked.txt"), "line1\nline2\n").unwrap();

        let status = read_git_status_with_options(
            &Git::default(),
            &work,
            GitStatusOptions {
                include_branch_changes: true,
            },
        )
        .await
        .expect("git status");

        let branch = status.branch_changes.expect("branch_changes populated");
        assert_eq!(branch.base_ref, None);
        assert_eq!(branch.insertions, 2);
        assert_eq!(branch.deletions, 0);
    }

    #[tokio::test]
    async fn passive_status_omits_branch_changes_when_not_requested() {
        let (_dir, _bare, work) = repo();
        let status = read_git_status_with_options(
            &Git::default(),
            &work,
            GitStatusOptions {
                include_branch_changes: false,
            },
        )
        .await
        .expect("git status");
        assert!(status.branch_changes.is_none());
    }

    #[tokio::test]
    async fn read_file_diff_tier_summary_counts_hunks_and_detects_lock_without_locking_index() {
        let (_dir, _bare, work) = repo();
        let mut base = String::new();
        for i in 1..=20 {
            base.push_str(&format!("line{i}\n"));
        }
        std::fs::write(work.join("tiered.txt"), &base).unwrap();
        run(&work, &["add", "tiered.txt"]);
        run(&work, &["commit", "-q", "-m", "add tiered"]);

        // Stage 1 hunk (line 2), leave 2nd hunk unstaged (line 18).
        std::fs::write(
            work.join("tiered.txt"),
            base.replace("line2\n", "STAGED2\n"),
        )
        .unwrap();
        run(&work, &["add", "tiered.txt"]);
        std::fs::write(
            work.join("tiered.txt"),
            base.replace("line2\n", "STAGED2\n")
                .replace("line18\n", "UNSTAGED18\n"),
        )
        .unwrap();

        let summary = read_file_diff_tier_summary(&Git::default(), &work, "tiered.txt")
            .await
            .expect("tier summary");
        assert_eq!(summary.staged_hunks, 1);
        assert_eq!(summary.unstaged_hunks, 1);
        assert!(!summary.untracked);
        assert!(!summary.index_locked);

        // Passive lock detection sees index.lock without removing or creating locks itself.
        let lock_file = work.join(".git/index.lock");
        std::fs::write(&lock_file, b"").unwrap();
        let locked_summary = read_file_diff_tier_summary(&Git::default(), &work, "tiered.txt")
            .await
            .expect("locked tier summary");
        assert!(locked_summary.index_locked);
        std::fs::remove_file(&lock_file).unwrap();

        // color.diff=always must not hide hunk headers from the passive count.
        run(&work, &["config", "color.diff", "always"]);
        let colored_summary = read_file_diff_tier_summary(&Git::default(), &work, "tiered.txt")
            .await
            .expect("colored tier summary");
        assert_eq!(colored_summary.staged_hunks, 1);
        assert_eq!(colored_summary.unstaged_hunks, 1);
    }

    #[test]
    fn filter_unified_diff_screens_from_and_to_paths_against_denylist() {
        // Parent folder named `wallet` or `.cursor/worktrees` must NOT cause benign files to be
        // withheld, nor should an in-repo `src/wallet/mod.rs` folder.
        let root = Path::new("/home/alice/code/wallet/.cursor/worktrees/app");
        let raw_diff = concat!(
            "diff --git a/src/wallet/mod.rs b/src/wallet/mod.rs\n",
            "--- a/src/wallet/mod.rs\n",
            "+++ b/src/wallet/mod.rs\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
            "diff --git a/.config/gh/hosts.yml b/notes.txt\n",
            "rename from .config/gh/hosts.yml\n",
            "rename to notes.txt\n",
            "--- a/.config/gh/hosts.yml\n",
            "+++ b/notes.txt\n",
            "@@ -1 +1 @@\n",
            "-oauth_token: secret\n",
            "+oauth_token: secret2\n",
            "diff --git a/plain.txt b/.omo-2/agent/auth.json\n",
            "rename from plain.txt\n",
            "rename to .omo-2/agent/auth.json\n",
            "--- a/plain.txt\n",
            "+++ b/.omo-2/agent/auth.json\n",
            "@@ -1 +1 @@\n",
            "-x\n",
            "+y\n",
            "diff --git i/nested/.pi-work/token w/nested/.pi-work/token\n",
            "--- i/nested/.pi-work/token\n",
            "+++ w/nested/.pi-work/token\n",
            "@@ -1 +1 @@\n",
            "-a\n",
            "+b\n",
        );
        let filtered = filter_unified_diff_paths(root, raw_diff);
        assert_eq!(filtered.withheld_count, 3);
        assert!(filtered.diff.contains("src/wallet/mod.rs"));
        assert!(!filtered.diff.contains("hosts.yml"));
        assert!(!filtered.diff.contains("notes.txt"));
        assert!(!filtered.diff.contains(".omo-2"));
        assert!(!filtered.diff.contains(".pi-work"));
    }

    #[tokio::test]
    async fn status_and_branch_changes_withhold_denied_renames_and_untracked_credentials() {
        let (_dir, _bare, work) = repo();
        std::fs::create_dir_all(work.join(".config/gh")).unwrap();
        std::fs::write(
            work.join(".config/gh/hosts.yml"),
            "github.com:\n  oauth_token: tok\n",
        )
        .unwrap();
        std::fs::write(work.join("safe.txt"), "one\n").unwrap();
        run(&work, &["add", ".config/gh/hosts.yml", "safe.txt"]);
        run(&work, &["commit", "-q", "-m", "seed"]);

        // Rename denied `from` path to a benign `to` path, add collapsed untracked credential
        // folders (`.hermes-2/`, `.omo/`), add an untracked `.env`, and add a safe untracked file.
        run(&work, &["mv", ".config/gh/hosts.yml", "renamed-out.txt"]);
        std::fs::create_dir_all(work.join(".hermes-2")).unwrap();
        std::fs::write(work.join(".hermes-2/auth.json"), "secret\nline2\n").unwrap();
        std::fs::create_dir_all(work.join(".omo/agent")).unwrap();
        std::fs::write(work.join(".omo/agent/auth.json"), "token\n").unwrap();
        std::fs::write(work.join(".env"), "API_KEY=secret\n").unwrap();
        std::fs::write(work.join("visible.txt"), "hello\nworld\n").unwrap();

        let (status, withheld) = crate::forge::git_actions::read_git_status_with_withheld(
            &Git::default(),
            &work,
            GitStatusOptions {
                include_branch_changes: true,
            },
        )
        .await
        .expect("git status");
        assert!(status.has_working_tree_changes);
        assert_eq!(
            withheld, 4,
            "denied rename, collapsed .hermes-2/auth.json, collapsed .omo/agent/auth.json, and .env must be counted"
        );
        // Denied files stay visible in `working_tree.files` with 0/0 counts so users can deselect
        // `.env` in commit dialogs (never silently committed via `git add -A`).
        let env_entry = status
            .working_tree
            .files
            .iter()
            .find(|f| f.path == ".env")
            .expect(".env must remain visible in working_tree.files");
        assert_eq!((env_entry.insertions, env_entry.deletions), (0, 0));
        assert_eq!(
            (
                status.working_tree.insertions,
                status.working_tree.deletions
            ),
            (0, 0),
            "denied rename must contribute zero working_tree line counts"
        );
        let branch = status.branch_changes.expect("branch_changes");
        assert_eq!(
            branch.insertions, 2,
            "only visible.txt lines should be counted"
        );
        assert_eq!(branch.deletions, 0);

        // Even with `diff.mnemonicPrefix=true`, commit context strips denied `.env` and `.pi`
        // hunks while retaining `visible.txt`.
        run(&work, &["config", "diff.mnemonicPrefix", "true"]);
        std::fs::create_dir_all(work.join(".pi")).unwrap();
        std::fs::write(work.join(".pi/token"), "pi-secret\n").unwrap();
        let ctx = crate::forge::git_actions::text_context::prepare_commit_context(
            &Git::default(),
            &work,
            None,
        )
        .await
        .expect("commit context")
        .expect("non-empty commit context");
        assert!(ctx.patch.contains("visible.txt"), "{}", ctx.patch);
        assert!(!ctx.patch.contains("API_KEY=secret"), "{}", ctx.patch);
        assert!(!ctx.patch.contains("pi-secret"), "{}", ctx.patch);
    }
}
