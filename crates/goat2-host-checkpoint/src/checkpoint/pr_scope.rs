//! The Changes tab's `pr` scope (`DiffScope::Pr`, "the linked pull request's diff"): the commits of
//! the thread's linked pull request, from the merge base of its base branch and its head branch to that
//! head, as the forge shows a pull request's files. The links come from the host's forge state
//! ([CheckpointService::set_linked_pull_requests]); refs are read from this clone only (no fetch), so a
//! branch missing here, or a thread with no linked pull request, answers `unavailable` with a sentence
//! saying which.
use std::path::Path;

use goat2_contracts::{DiffList, DiffListState, ThreadId};

use super::branch_base;
use super::diff::{CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, DiffFormat, diff_range, parse_raw_numstat};
use super::git::{Git, GitError};

/// A pull request linked to a thread, as the `pr` scope reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedPullRequestBranches {
    pub number: u32,
    pub head_branch: String,
    pub base_branch: String,
    /// The pull request is still open (neither merged nor closed).
    pub open: bool,
}

/// The pull requests linked to a thread, newest link last (the host wires its forge's links here).
pub type LinkedPullRequests =
    std::sync::Arc<dyn Fn(&ThreadId) -> Vec<LinkedPullRequestBranches> + Send + Sync>;

pub(super) const NO_LINKED_PULL_REQUEST: &str = "This thread has no linked pull request.";

/// Which linked pull request the scope shows: the one whose head is the folder's branch, else the
/// newest open one, else the newest.
fn pick<'a>(
    linked: &'a [LinkedPullRequestBranches],
    branch: Option<&str>,
) -> Option<&'a LinkedPullRequestBranches> {
    linked
        .iter()
        .rev()
        .find(|pr| branch.is_some_and(|b| b == pr.head_branch))
        .or_else(|| linked.iter().rev().find(|pr| pr.open))
        .or_else(|| linked.last())
}

/// A branch name git accepts (never an option, never a revision expression).
async fn valid_branch(cwd: &Path, name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && matches!(
            Git::new(cwd, ["check-ref-format", &format!("refs/heads/{name}")])
                .allow_nonzero()
                .run()
                .await,
            Ok(out) if out.code == 0
        )
}

/// The commit a full ref names, when it exists in this clone.
async fn ref_commit(cwd: &Path, full_ref: &str) -> Option<String> {
    let out = Git::new(
        cwd,
        [
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{full_ref}^{{commit}}"),
        ],
    )
    .allow_nonzero()
    .run()
    .await
    .ok()?;
    let sha = out.line();
    (out.code == 0 && !sha.is_empty()).then_some(sha)
}

/// The first of `candidates` (short name, full ref) that exists, with its commit.
async fn first_existing(cwd: &Path, candidates: Vec<(String, String)>) -> Option<(String, String)> {
    for (short, full) in candidates {
        if let Some(sha) = ref_commit(cwd, &full).await {
            return Some((short, sha));
        }
    }
    None
}

fn unavailable(list: &mut DiffList, message: String) -> Result<(), GitError> {
    list.state = DiffListState::Unavailable;
    list.message = Some(message);
    Ok(())
}

/// Fills `list` with the linked pull request's files (see the module doc).
pub(super) async fn pr_list(
    cwd: &Path,
    linked: &[LinkedPullRequestBranches],
    ignore_whitespace: bool,
    list: &mut DiffList,
) -> Result<(), GitError> {
    let branch = branch_base::head_branch(cwd).await;
    let Some(pr) = pick(linked, branch.as_deref()) else {
        return unavailable(list, NO_LINKED_PULL_REQUEST.into());
    };
    let (head, base) = (pr.head_branch.as_str(), pr.base_branch.as_str());
    if !valid_branch(cwd, head).await || !valid_branch(cwd, base).await {
        return unavailable(
            list,
            format!(
                "Pull request #{} names a branch git cannot read here.",
                pr.number
            ),
        );
    }
    let remote = branch_base::primary_remote(cwd).await;
    let remote_ref = |name: &str| {
        remote
            .as_deref()
            .map(|r| (format!("{r}/{name}"), format!("refs/remotes/{r}/{name}")))
    };
    // The base as the forge sees it (the remote's branch) before a local copy that may be behind;
    // the head as this thread has it (its local branch) before the pushed one.
    let base_candidates = remote_ref(base)
        .into_iter()
        .chain([(base.to_owned(), format!("refs/heads/{base}"))])
        .collect();
    let head_candidates = [(head.to_owned(), format!("refs/heads/{head}"))]
        .into_iter()
        .chain(remote_ref(head))
        .collect();
    let Some((base_ref, base_sha)) = first_existing(cwd, base_candidates).await else {
        return unavailable(
            list,
            format!(
                "The base branch '{base}' of pull request #{} is not in this clone. Fetch it to see the pull request's changes.",
                pr.number
            ),
        );
    };
    let Some((head_ref, head_sha)) = first_existing(cwd, head_candidates).await else {
        return unavailable(
            list,
            format!(
                "The branch '{head}' of pull request #{} is not in this clone. Fetch it to see the pull request's changes.",
                pr.number
            ),
        );
    };
    let out = Git::new(cwd, ["merge-base", base_sha.as_str(), head_sha.as_str()])
        .allow_nonzero()
        .run()
        .await?;
    let merge_base = out.line();
    if out.code != 0 || merge_base.is_empty() {
        list.base_ref = Some(base_ref.clone());
        list.head_ref = Some(head_ref.clone());
        return unavailable(
            list,
            format!("Could not find a common commit between '{base_ref}' and '{head_ref}'."),
        );
    }
    // An exact range: ordinary commits, never the checkpoint turn-start rewrite of `from`, which a
    // merge whose second parent merged the merge base would trigger (review r1). The list overflows
    // with an error (raw numstat), never a silent prefix.
    let (diff, _) = diff_range(
        cwd,
        &merge_base,
        &head_sha,
        ignore_whitespace,
        DiffFormat::RawNumstat,
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        None,
        true,
        false,
    )
    .await?;
    list.files = parse_raw_numstat(&diff);
    list.from = Some(merge_base);
    list.to = Some(head_sha);
    list.base_ref = Some(base_ref);
    list.head_ref = Some(head_ref);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use goat2_contracts::{DiffListState, DiffScope, ThreadId};

    use super::super::CheckpointService;
    use super::LinkedPullRequestBranches;

    fn git(cwd: &Path, args: &[&str]) -> String {
        let out = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn commit(repo: &Path, path: &str, text: &str, message: &str) {
        std::fs::write(repo.join(path), text).unwrap();
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "-m", message]);
    }

    fn pr(number: u32, head: &str, base: &str, open: bool) -> LinkedPullRequestBranches {
        LinkedPullRequestBranches {
            number,
            head_branch: head.into(),
            base_branch: base.into(),
            open,
        }
    }

    struct Fx {
        _dir: tempfile::TempDir,
        repo: PathBuf,
        thread: ThreadId,
        svc: Arc<CheckpointService>,
        links: Arc<Mutex<Vec<LinkedPullRequestBranches>>>,
    }

    impl Fx {
        /// main: base.txt; feature (checked out): feature.txt on top; main then moves on with main.txt.
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let repo = dir.path().join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            git(&repo, &["init", "-q"]);
            commit(&repo, "base.txt", "base\n", "base");
            git(&repo, &["checkout", "-q", "-b", "feature"]);
            commit(&repo, "feature.txt", "one\ntwo\n", "feature");
            git(&repo, &["checkout", "-q", "main"]);
            commit(&repo, "main.txt", "later\n", "main moves on");
            git(&repo, &["checkout", "-q", "feature"]);
            let data = dir.path().join("data");
            let thread = ThreadId::new("thread-pr");
            std::fs::create_dir_all(data.join("threads").join(thread.as_str())).unwrap();
            let svc = CheckpointService::new(&data);
            let links: Arc<Mutex<Vec<LinkedPullRequestBranches>>> = Arc::default();
            let read = links.clone();
            svc.set_linked_pull_requests(Arc::new(move |_| read.lock().unwrap().clone()));
            Self {
                _dir: dir,
                repo,
                thread,
                svc,
                links,
            }
        }

        fn link(&self, pr: LinkedPullRequestBranches) {
            self.links.lock().unwrap().push(pr);
        }

        async fn list(&self) -> goat2_contracts::DiffList {
            self.svc
                .diff_list(
                    &self.thread,
                    self.repo.to_str().unwrap(),
                    &DiffScope::Pr,
                    None,
                    false,
                    None,
                )
                .await
        }
    }

    fn paths(list: &goat2_contracts::DiffList) -> Vec<String> {
        list.files.iter().map(|f| f.path.clone()).collect()
    }

    #[tokio::test]
    async fn pr_scope_lists_the_linked_pull_requests_own_commits() {
        let fx = Fx::new();
        fx.link(pr(7, "feature", "main", true));
        let list = fx.list().await;
        assert_eq!(list.state, DiffListState::Ready, "{:?}", list.message);
        // Only the PR's commit: main's later commit is not part of it.
        assert_eq!(paths(&list), vec!["feature.txt".to_owned()]);
        assert_eq!(list.totals.additions, 2);
        assert_eq!(list.base_ref.as_deref(), Some("main"));
        assert_eq!(list.head_ref.as_deref(), Some("feature"));
        let merge_base = git(&fx.repo, &["merge-base", "main", "feature"]);
        assert_eq!(list.from.as_deref(), Some(merge_base.as_str()));
        assert_eq!(
            list.to.as_deref(),
            Some(git(&fx.repo, &["rev-parse", "feature"]).as_str())
        );
        // The range is issued, so the patch of a listed file can be read.
        let patch = fx
            .svc
            .patch(
                &fx.thread,
                fx.repo.to_str().unwrap(),
                list.from.as_deref().unwrap(),
                list.to.as_deref().unwrap(),
                &["feature.txt".to_owned()],
                false,
            )
            .await
            .expect("patch of an issued pr range");
        assert!(patch.patch.contains("+one"), "{}", patch.patch);
    }

    #[tokio::test]
    async fn pr_scope_is_unavailable_without_a_linked_pull_request() {
        let fx = Fx::new();
        let list = fx.list().await;
        assert_eq!(list.state, DiffListState::Unavailable);
        assert_eq!(list.message.as_deref(), Some(super::NO_LINKED_PULL_REQUEST));
        assert!(list.files.is_empty() && list.from.is_none());
    }

    #[tokio::test]
    async fn pr_scope_prefers_the_remote_base_and_works_off_the_pr_branch() {
        let fx = Fx::new();
        // origin/main is ahead of the local main by a commit that also changes base.txt; the local
        // main is stale. The PR head is reached from main's checkout.
        let origin = fx._dir.path().join("origin.git");
        git(
            fx._dir.path(),
            &["init", "-q", "--bare", origin.to_str().unwrap()],
        );
        git(
            &fx.repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&fx.repo, &["push", "-q", "origin", "main", "feature"]);
        git(&fx.repo, &["fetch", "-q", "origin"]);
        git(&fx.repo, &["checkout", "-q", "main"]);
        git(&fx.repo, &["branch", "-q", "-D", "feature"]);
        fx.link(pr(9, "feature", "main", true));
        let list = fx.list().await;
        assert_eq!(list.state, DiffListState::Ready, "{:?}", list.message);
        assert_eq!(paths(&list), vec!["feature.txt".to_owned()]);
        assert_eq!(list.base_ref.as_deref(), Some("origin/main"));
        assert_eq!(list.head_ref.as_deref(), Some("origin/feature"));
    }

    #[tokio::test]
    async fn pr_scope_says_which_branch_is_missing_from_the_clone() {
        let fx = Fx::new();
        fx.link(pr(11, "feature", "release/9", true));
        let list = fx.list().await;
        assert_eq!(list.state, DiffListState::Unavailable);
        let message = list.message.unwrap();
        assert!(
            message.contains("'release/9'") && message.contains("#11"),
            "{message}"
        );

        let fx = Fx::new();
        fx.link(pr(12, "gone-branch", "main", true));
        let list = fx.list().await;
        assert_eq!(list.state, DiffListState::Unavailable);
        let message = list.message.unwrap();
        assert!(
            message.contains("'gone-branch'") && message.contains("#12"),
            "{message}"
        );

        let fx = Fx::new();
        fx.link(pr(13, "--output=/tmp/x", "main", true));
        let list = fx.list().await;
        assert_eq!(list.state, DiffListState::Unavailable);
        assert!(list.message.unwrap().contains("#13"));
    }

    /// A PR head that merges a branch whose own merge has the merge base as its second parent: the
    /// checkpoint turn-start rewrite would diff from that merge and drop side.txt (review r1 P1).
    #[tokio::test]
    async fn pr_scope_diffs_exactly_from_the_merge_base_through_merges() {
        let fx = Fx::new();
        let merge_base = git(&fx.repo, &["merge-base", "main", "feature"]);
        git(&fx.repo, &["checkout", "-q", "-b", "side", &merge_base]);
        commit(&fx.repo, "side.txt", "side\n", "side");
        let side_tree = git(&fx.repo, &["rev-parse", "HEAD^{tree}"]);
        let m2 = git(
            &fx.repo,
            &[
                "commit-tree",
                &side_tree,
                "-p",
                "HEAD",
                "-p",
                &merge_base,
                "-m",
                "m2",
            ],
        );
        git(&fx.repo, &["checkout", "-q", "feature"]);
        git(
            &fx.repo,
            &["merge", "-q", "--no-ff", "-m", "merge side", &m2],
        );
        fx.link(pr(21, "feature", "main", true));
        let list = fx.list().await;
        assert_eq!(list.state, DiffListState::Ready, "{:?}", list.message);
        assert_eq!(list.from.as_deref(), Some(merge_base.as_str()));
        assert_eq!(
            paths(&list),
            vec!["feature.txt".to_owned(), "side.txt".to_owned()]
        );
        // The patch reads the same exact range.
        let patch = fx
            .svc
            .patch(
                &fx.thread,
                fx.repo.to_str().unwrap(),
                list.from.as_deref().unwrap(),
                list.to.as_deref().unwrap(),
                &["side.txt".to_owned()],
                false,
            )
            .await
            .expect("patch of an issued pr range");
        assert!(patch.patch.contains("+side"), "{}", patch.patch);
    }

    #[tokio::test]
    async fn pr_scope_picks_the_pull_request_of_the_checked_out_branch() {
        let fx = Fx::new();
        git(&fx.repo, &["checkout", "-q", "-b", "other", "main"]);
        commit(&fx.repo, "other.txt", "x\n", "other");
        git(&fx.repo, &["checkout", "-q", "feature"]);
        fx.link(pr(1, "feature", "main", false));
        fx.link(pr(2, "other", "main", true));
        // The folder is on feature: its PR wins over the newer open one.
        assert_eq!(paths(&fx.list().await), vec!["feature.txt".to_owned()]);
        // Detached: the newest open one.
        git(&fx.repo, &["checkout", "-q", "--detach", "HEAD"]);
        assert_eq!(paths(&fx.list().await), vec!["other.txt".to_owned()]);
    }
}
