//! Real commits associated with a turn or ahead of the branch review base.

use std::path::Path;

use goat2_contracts::{LocalGitCommit, LocalGitCommitList, RunId, ThreadId};

use super::CheckpointService;
use super::authored::{is_ref_move_subject, list_authored_commits};
use super::git::{Git, GitError, Overflow};
use super::turn_start::{checkpoint_position, read_head_moves};
use super::{branch_base, capture, checkpoint_ref};

const MAX_COMMITS: usize = 200;
const MAX_BYTES: usize = 1_000_000;

fn empty() -> LocalGitCommitList {
    LocalGitCommitList {
        commits: Vec::new(),
        truncated: false,
    }
}

fn error(detail: impl Into<String>) -> GitError {
    GitError::Exit {
        command: "local commits".into(),
        code: 1,
        detail: detail.into(),
    }
}

async fn metadata(
    cwd: &Path,
    revisions: &[String],
    stdin: Option<String>,
) -> Result<LocalGitCommitList, GitError> {
    if revisions.is_empty() {
        return Ok(empty());
    }
    let mut args = vec![
        "-c".to_owned(),
        "log.showSignature=false".into(),
        "log".into(),
        "-z".into(),
        format!("-n{}", MAX_COMMITS + 1),
        "--format=%H%x00%s%x00%an%x00%cI%x00%P".into(),
    ];
    args.extend_from_slice(revisions);
    let mut git = Git::new(cwd, args).max_output(MAX_BYTES, Overflow::Truncate);
    if let Some(input) = stdin {
        git = git.stdin(input);
    }
    let out = git.run().await?;
    let mut fields = out.stdout.split(|b| *b == 0);
    let mut commits = Vec::new();
    while let Some(sha) = fields.next() {
        if sha.is_empty() {
            break;
        }
        let (Some(subject), Some(author), Some(date), Some(parents)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            break;
        };
        // The last field is only complete if its terminating NUL was received.
        if out.truncated && fields.clone().next().is_none() {
            break;
        }
        let string = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
        commits.push(LocalGitCommit {
            sha: string(sha),
            subject: string(subject),
            author: string(author),
            committed_at: string(date),
            parents: string(parents)
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        });
    }
    let truncated = out.truncated || commits.len() > MAX_COMMITS;
    commits.truncate(MAX_COMMITS);
    Ok(LocalGitCommitList { commits, truncated })
}

/// Use the original checkpoint heads: a synthetic post-checkout turn-start would discard
/// commits created before a branch switch in the same turn.
pub(super) async fn turn_commits(
    cwd: &Path,
    start_checkpoint: &str,
    end_checkpoint: &str,
) -> Result<(Option<String>, LocalGitCommitList), GitError> {
    async fn checkpoint(
        cwd: &Path,
        commit: &str,
    ) -> Result<(String, Option<String>, String), GitError> {
        let out = Git::new(
            cwd,
            [
                "show",
                "-s",
                "--format=%ct %P%n%B",
                &format!("{commit}^{{commit}}"),
            ],
        )
        .run()
        .await?;
        let text = out.text();
        let mut lines = text.lines();
        let mut parts = lines.next().unwrap_or_default().split_whitespace();
        let time = parts
            .next()
            .ok_or_else(|| error("checkpoint has no commit time"))?
            .to_owned();
        Ok((
            time,
            parts.next().map(str::to_owned),
            lines.collect::<Vec<_>>().join("\n"),
        ))
    }
    let (time, start, start_message) = checkpoint(cwd, start_checkpoint).await?;
    let (_, end, end_message) = checkpoint(cwd, end_checkpoint).await?;
    let Some(end) = end else {
        return Ok((None, empty()));
    };
    // A turn may commit and then leave a branch, or reset to its original HEAD. The
    // end commit's ancestry loses those commits and may include unrelated checkout history.
    // When both captures pinned reflog positions, only read creations within that interval.
    let moves = read_head_moves(cwd).await;
    let start_pos = start
        .as_deref()
        .and_then(|sha| checkpoint_position(&moves, &start_message, sha));
    let end_pos = checkpoint_position(&moves, &end_message, &end);
    let commits = if let Some(window) = end_pos.zip(start_pos).and_then(|(a, b)| moves.get(a..b)) {
        let mut seen = std::collections::HashSet::new();
        window
            .iter()
            .filter(|m| !is_ref_move_subject(&m.reason) && seen.insert(&m.to))
            .map(|m| m.to.clone())
            .collect()
    } else if start.as_deref() == Some(end.as_str()) {
        Vec::new()
    } else {
        // Older checkpoints and checkouts without retained reflogs use the captured heads.
        list_authored_commits(cwd, &format!("--since=@{time}"), start.as_deref(), &end).await?
    };
    if commits.is_empty() {
        return Ok((Some(end), empty()));
    }
    let list = metadata(
        cwd,
        &["--no-walk=unsorted".into(), "--stdin".into()],
        Some(format!("{}\n", commits.join("\n"))),
    )
    .await?;
    Ok((Some(end), list))
}

impl CheckpointService {
    pub async fn local_commits(
        &self,
        thread: &ThreadId,
        cwd: &str,
        run_id: Option<&RunId>,
    ) -> Result<LocalGitCommitList, GitError> {
        let cwd = Path::new(cwd);
        if let Some(run) = run_id {
            let index = self.index(thread, cwd).await;
            let Some(entry) = index.turns.iter().find(|t| t.run_id.as_ref() == Some(run)) else {
                return Ok(empty());
            };
            let Some(end) = entry.commit.as_deref() else {
                return Ok(empty());
            };
            let Some(start_turn) = entry.start else {
                return Ok(empty());
            };
            // The index follows the thread across workspace changes. Only refs in the
            // current worktree's repository can authorize a cached turn list.
            let start_ref = checkpoint_ref(thread.as_str(), start_turn);
            let end_ref = checkpoint_ref(thread.as_str(), entry.turn);
            let (start, current_end) = tokio::try_join!(
                capture::resolve_commit(cwd, &start_ref),
                capture::resolve_commit(cwd, &end_ref),
            )?;
            let Some(start) = start.filter(|_| current_end.as_deref() == Some(end)) else {
                return Ok(empty());
            };
            return self
                .cached_turn_commits(thread, cwd, entry, &start, end)
                .await;
        }
        // Validate HEAD even when no branch base can be resolved.
        Git::new(cwd, ["rev-parse", "--verify", "HEAD^{commit}"])
            .run()
            .await?;
        let branch = branch_base::head_branch(cwd).await;
        let base = branch_base::review_merge_base(cwd, branch.as_deref(), None)
            .await
            .map_err(error)?;
        let Some(base) = base.merge_base else {
            return Ok(empty());
        };
        metadata(cwd, &[format!("{base}..HEAD")], None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(cwd: &Path, args: &[&str]) -> String {
        let out = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=Test Author",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn commit(cwd: &Path, subject: &str) -> String {
        git(cwd, &["commit", "--allow-empty", "-qm", subject]);
        git(cwd, &["rev-parse", "HEAD"])
    }

    #[tokio::test]
    async fn branch_list_uses_merge_base_and_real_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        git(cwd, &["init", "-q"]);
        let base = commit(cwd, "base");
        git(cwd, &["checkout", "-qb", "feature"]);
        let head = commit(cwd, "feature work");
        let svc = CheckpointService::new(cwd.join("data"));
        let list = svc
            .local_commits(&ThreadId::new("t"), cwd.to_str().unwrap(), None)
            .await
            .unwrap();
        assert!(!list.truncated);
        assert_eq!(list.commits.len(), 1);
        let entry = &list.commits[0];
        assert_eq!(
            (&entry.sha, &entry.subject, &entry.author),
            (&head, &"feature work".to_owned(), &"Test Author".to_owned())
        );
        assert_eq!(entry.parents, vec![base]);
        assert!(chrono::DateTime::parse_from_rfc3339(&entry.committed_at).is_ok());
    }

    #[tokio::test]
    async fn turn_list_includes_first_commit_on_unborn_branch() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        git(cwd, &["init", "-q"]);
        let tree = git(cwd, &["mktree"]);
        let start = git(cwd, &["commit-tree", &tree, "-m", "start checkpoint"]);
        let head = commit(cwd, "first work");
        let end = git(
            cwd,
            &["commit-tree", &tree, "-p", &head, "-m", "end checkpoint"],
        );
        let (_, list) = turn_commits(cwd, &start, &end).await.unwrap();
        assert_eq!(list.commits.len(), 1);
        assert_eq!(list.commits[0].sha, head);
        assert!(list.commits[0].parents.is_empty());
    }

    #[tokio::test]
    async fn turn_list_excludes_fetched_commits() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        git(cwd, &["init", "-q"]);
        let base = commit(cwd, "base");
        let tree = git(cwd, &["rev-parse", "HEAD^{tree}"]);
        let start = git(cwd, &["commit-tree", &tree, "-p", &base, "-m", "start"]);
        let imported = git(cwd, &["commit-tree", &tree, "-p", &base, "-m", "imported"]);
        git(
            cwd,
            &[
                "update-ref",
                "--create-reflog",
                "-m",
                "fetch origin",
                "refs/remotes/origin/other",
                &imported,
            ],
        );
        git(cwd, &["reset", "--hard", "-q", &imported]);
        let own = commit(cwd, "own");
        let end = git(cwd, &["commit-tree", &tree, "-p", &own, "-m", "end"]);
        let (_, list) = turn_commits(cwd, &start, &end).await.unwrap();
        assert_eq!(
            list.commits.iter().map(|c| &c.sha).collect::<Vec<_>>(),
            vec![&own]
        );
    }

    #[tokio::test]
    async fn oversized_metadata_sets_truncated_without_partial_commit() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        git(cwd, &["init", "-q"]);
        commit(cwd, "base");
        git(cwd, &["checkout", "-qb", "feature"]);
        std::fs::write(cwd.join("message"), "x".repeat(MAX_BYTES + 1)).unwrap();
        git(cwd, &["commit", "--allow-empty", "-q", "-F", "message"]);
        let svc = CheckpointService::new(cwd.join("data"));
        let list = svc
            .local_commits(&ThreadId::new("t"), cwd.to_str().unwrap(), None)
            .await
            .unwrap();
        assert!(list.truncated);
        assert!(list.commits.is_empty());
    }
}
