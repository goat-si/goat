//! Branch-vs-base diff totals (`GitBranchChanges`) for `GitStatusResult`.
//!
//! Ported from GOAT 1 `apps/server/src/vcs/GitVcsDriverCore.ts:2781-2870` (`readBranchChangeTotals`)
//! @ `9a305e95e5b`. Counts tracked changes via `git diff-index -M --numstat -z <merge_base> --`
//! (with unborn-HEAD fallback to the empty tree hash) and adds bounded line counts of non-binary
//! regular untracked files without ever writing to or locking `.git/index`.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use goat2_contracts::GitBranchChanges;

use crate::worktree::git::{Git, GitOptions, QUICK_TIMEOUT};

use super::{
    GitActionError, ensure_repo_root, is_unborn_head_stderr, map_git_error, non_interactive_env,
    parse_numstat_z, partial_commit, upstream, validate_file_path,
};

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
    let Ok(out) = git
        .run(
            "git_actions.branch_changes.untracked",
            root,
            &["ls-files", "--others", "--exclude-standard", "-z"],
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

    let numstat = parse_numstat_z(&diff_out.stdout);
    let mut insertions: u32 = 0;
    let mut deletions: u32 = 0;
    for (add, del) in numstat.values() {
        insertions = insertions.saturating_add(*add);
        deletions = deletions.saturating_add(*del);
    }

    if input.has_untracked {
        let untracked_files = list_untracked_files(git, worktree_root).await;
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

    let staged_out = git
        .run(
            "git_actions.branch_changes.staged_hunks",
            &root,
            &[
                "-c",
                "diff.relative=false",
                "--literal-pathspecs",
                "diff",
                "--cached",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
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
                "--literal-pathspecs",
                "diff-files",
                "-p",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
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
            count_diff_hunks(&staged_out.stdout)
        } else {
            0
        },
        unstaged_hunks: if unstaged_out.success() {
            count_diff_hunks(&unstaged_out.stdout)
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
}
