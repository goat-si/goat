//! Fast read-only git probes used by checkpoint capture to combine and parallelize metadata lookups.

use std::path::{Path, PathBuf};

use super::git::{Git, GitError, Overflow};

/// The HEAD commit and its tree OID in one git call; `None` on an unborn branch.
pub(super) async fn resolve_head_and_tree(
    cwd: &Path,
) -> Result<Option<(String, String)>, GitError> {
    let out = Git::new(
        cwd,
        ["rev-parse", "--quiet", "HEAD^{commit}", "HEAD^{tree}", "--"],
    )
    .allow_nonzero()
    .run()
    .await?;
    if out.code != 0 {
        return Ok(None);
    }
    let text = out.text();
    let mut lines = text.lines();
    let (Some(commit), Some(tree)) = (lines.next(), lines.next()) else {
        return Ok(None);
    };
    Ok((!commit.is_empty() && !tree.is_empty()).then(|| (commit.to_owned(), tree.to_owned())))
}

/// Resolve both `--git-common-dir` and `--git-path index` in one git call.
pub(super) async fn git_common_and_index(cwd: &Path) -> Result<(PathBuf, PathBuf), GitError> {
    let out = Git::new(
        cwd,
        [
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--git-path",
            "index",
        ],
    )
    .run()
    .await?;
    let text = out.text();
    let mut lines = text.lines();
    let common = lines.next().unwrap_or_default();
    let index = lines.next().unwrap_or_default();
    Ok((PathBuf::from(common), PathBuf::from(index)))
}

/// True when `cwd` has no tracked, staged, or untracked non-ignored changes relative to HEAD
/// and no assume-unchanged / skip-worktree index entries under `cwd`.
pub(super) async fn is_clean_worktree_under(cwd: &Path, index_cfg: &[String]) -> bool {
    let mut status_args: Vec<String> = index_cfg.to_vec();
    status_args.extend([
        "status".into(),
        "--porcelain=v1".into(),
        "-z".into(),
        "--untracked-files=normal".into(),
        "--ignore-submodules=none".into(),
        "--".into(),
        ".".into(),
    ]);
    let status_fut = Git::new(cwd, status_args)
        .allow_nonzero()
        .max_output(4_096, Overflow::Truncate)
        .run();
    let mut ls_args: Vec<String> = index_cfg.to_vec();
    ls_args.extend([
        "ls-files".into(),
        "--full-name".into(),
        "--stage".into(),
        "-v".into(),
        "-z".into(),
        "--".into(),
        ".".into(),
    ]);
    let flags_fut = async {
        let mut flagged = false;
        let mut record_start = true;
        let mut on_chunk = |chunk: &[u8]| -> bool {
            for &b in chunk {
                if record_start && (b.is_ascii_lowercase() || b == b'S') {
                    flagged = true;
                    return false;
                }
                record_start = b == 0;
            }
            true
        };
        let res = Git::new(cwd, ls_args).scan(&mut on_chunk).await;
        res.is_ok() && !flagged
    };
    let (status, no_flags) = tokio::join!(status_fut, flags_fut);
    matches!(status, Ok(out) if out.code == 0 && !out.truncated && out.stdout.is_empty())
        && no_flags
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{RunId, ThreadId};

    use crate::checkpoint::CheckpointService;
    use crate::checkpoint::diff::checkpoint_ref;
    use crate::checkpoint::tests::{git, write};

    #[tokio::test]
    async fn clean_turn_zero_fast_path_detects_submodule_gitlink_changes_when_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let sub_origin = dir.path().join("sub-origin");
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&sub_origin).unwrap();
        std::fs::create_dir_all(&repo).unwrap();

        git(&sub_origin, &["init", "-q"]);
        git(&sub_origin, &["config", "user.name", "Test"]);
        git(&sub_origin, &["config", "user.email", "test@example.com"]);
        write(&sub_origin, "s.txt", "v1\n");
        git(&sub_origin, &["add", "s.txt"]);
        git(&sub_origin, &["commit", "-q", "-m", "sub v1"]);

        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(
            &repo,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                sub_origin.to_str().unwrap(),
                "sub",
            ],
        );
        git(&repo, &["commit", "-q", "-m", "add submodule"]);
        git(&repo, &["config", "diff.ignoreSubmodules", "all"]);

        let sub = repo.join("sub");
        git(&sub, &["config", "user.name", "Test"]);
        git(&sub, &["config", "user.email", "test@example.com"]);
        write(&sub, "s.txt", "v2\n");
        git(&sub, &["add", "s.txt"]);
        git(&sub, &["commit", "-q", "-m", "sub v2"]);
        let sub_v2 = git(&sub, &["rev-parse", "HEAD"]);

        let data = dir.path().join("data");
        let thread = ThreadId::new("thread-sub");
        std::fs::create_dir_all(data.join("threads").join(thread.as_str())).unwrap();
        let svc = CheckpointService::new(data);
        svc.before_run(&thread, repo.to_str().unwrap(), &RunId::new("run-1"))
            .await;

        let turn0_sub_oid = git(
            &repo,
            &[
                "rev-parse",
                &format!("{}:sub", checkpoint_ref("thread-sub", 0)),
            ],
        );
        assert_eq!(
            turn0_sub_oid.trim(),
            sub_v2.trim(),
            "Turn-0 baseline must not skip submodule gitlink changes when diff.ignoreSubmodules=all"
        );
    }
}
