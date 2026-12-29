//! Checkpoints against real git repositories in temporary folders.

use std::path::{Path, PathBuf};

use goat2_contracts::{DiffListState, DiffScope, RunId, ThreadId};

use super::diff::{CHECKPOINT_DIFF_TRUNCATED_MARKER, capped_patch, checkpoint_ref};
use super::*;

#[path = "shared_lists_tests.rs"]
mod shared_lists;

pub(super) fn git(cwd: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub(super) fn write(cwd: &Path, path: &str, text: &str) {
    let path = cwd.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub(super) struct Fixture {
    _dir: tempfile::TempDir,
    data: PathBuf,
    pub(super) repo: PathBuf,
    pub(super) thread: ThreadId,
    pub(super) svc: Arc<CheckpointService>,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let thread = ThreadId::new("thread-1");
        std::fs::create_dir_all(data.join("threads").join(thread.as_str())).unwrap();
        git(&repo, &["init", "-q"]);
        write(&repo, "a.txt", "one\ntwo\nthree\n");
        write(&repo, "b.txt", "bee\n");
        write(&repo, "gone.txt", "bye\n");
        write(&repo, ".gitignore", "ignored/\n*.log\n");
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "base"]);
        let svc = CheckpointService::new(&data);
        Self {
            _dir: dir,
            data,
            repo,
            thread,
            svc,
        }
    }

    pub(super) fn cwd(&self) -> &str {
        self.repo.to_str().unwrap()
    }

    /// Waits for a turn-end capture that after_run queued.
    pub(super) async fn settle(&self) {
        self.svc.settled(&self.thread).await;
    }

    async fn run_turn(&self, run: &str, edit: impl FnOnce(&Path)) {
        self.svc
            .before_run(&self.thread, self.cwd(), &RunId::new(run))
            .await;
        edit(&self.repo);
        self.svc
            .after_run(&self.thread, self.cwd(), &RunId::new(run));
        self.settle().await;
    }

    async fn list(&self, scope: DiffScope) -> DiffList {
        self.svc
            .diff_list(&self.thread, self.cwd(), &scope, None, false, None)
            .await
    }
}

fn paths(list: &DiffList) -> Vec<(String, String)> {
    list.files
        .iter()
        .map(|f| (f.path.clone(), f.change_type.clone().unwrap_or_default()))
        .collect()
}

#[tokio::test]
async fn legacy_binary_stats_are_refreshed_and_cached() {
    let fx = Fixture::new();
    fx.run_turn("binary-run", |repo| {
        std::fs::write(repo.join("image.bin"), [0, 1, 2]).unwrap();
        std::fs::write(repo.join("empty.txt"), []).unwrap();
    })
    .await;
    let path = fx.data.join("threads/thread-1/checkpoints/index.json");
    let mut index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let entry = index["turns"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|turn| turn["runId"] == "binary-run")
        .unwrap();
    entry.as_object_mut().unwrap().remove("binaryStats");
    for name in ["files", "filesWs"] {
        for file in entry[name].as_array_mut().unwrap() {
            file.as_object_mut().unwrap().remove("binary");
        }
    }
    std::fs::write(&path, serde_json::to_vec(&index).unwrap()).unwrap();
    let list = fx.list(DiffScope::Turn).await;
    assert_eq!(
        list.files
            .iter()
            .find(|f| f.path == "image.bin")
            .unwrap()
            .binary,
        Some(true)
    );
    assert_eq!(
        list.files
            .iter()
            .find(|f| f.path == "empty.txt")
            .unwrap()
            .binary,
        Some(false)
    );
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let entry = saved["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|turn| turn["runId"] == "binary-run")
        .unwrap();
    assert_eq!(entry["binaryStats"], true);
    assert_eq!(fx.list(DiffScope::Turn).await.files, list.files);
}

#[tokio::test]
async fn staged_and_unstaged_use_the_real_index_boundary() {
    let fx = Fixture::new();
    write(&fx.repo, "a.txt", "staged\n");
    git(&fx.repo, &["add", "a.txt"]);
    write(&fx.repo, "a.txt", "unstaged\n");
    write(&fx.repo, "new.txt", "new\n");
    let index = std::fs::read(fx.repo.join(".git/index")).unwrap();
    let staged = fx.list(DiffScope::Staged).await;
    let unstaged = fx.list(DiffScope::Unstaged).await;
    assert_eq!(staged.state, DiffListState::Ready, "{:?}", staged.message);
    assert_eq!(paths(&staged), vec![("a.txt".into(), "change".into())]);
    assert_eq!(
        paths(&unstaged),
        vec![
            ("a.txt".into(), "change".into()),
            ("new.txt".into(), "new".into())
        ]
    );
    for (list, path, expected) in [
        (&staged, "a.txt", "+staged"),
        (&unstaged, "a.txt", "+unstaged"),
        (&unstaged, "new.txt", "+new"),
    ] {
        let patch = fx
            .svc
            .patch(
                &fx.thread,
                fx.cwd(),
                list.from.as_deref().unwrap(),
                list.to.as_deref().unwrap(),
                &[path.into()],
                false,
            )
            .await
            .unwrap();
        assert!(patch.patch.contains(expected), "{}", patch.patch);
    }
    assert_eq!(index, std::fs::read(fx.repo.join(".git/index")).unwrap());
}

#[tokio::test]
async fn index_scopes_handle_renames_deletions_and_ignored_files() {
    let fx = Fixture::new();
    git(&fx.repo, &["mv", "b.txt", "renamed.txt"]);
    git(&fx.repo, &["rm", "gone.txt"]);
    write(&fx.repo, "gone.txt", "replacement\n");
    write(&fx.repo, "forced.log", "staged\n");
    git(&fx.repo, &["add", "-f", "forced.log"]);
    write(&fx.repo, "forced.log", "modified\n");
    write(&fx.repo, "renamed.txt", "changed\n");
    let before = std::fs::read(fx.repo.join(".git/index")).unwrap();
    let staged = fx.list(DiffScope::Staged).await;
    assert_eq!(staged.state, DiffListState::Ready, "{:?}", staged.message);
    assert!(paths(&staged).contains(&("renamed.txt".into(), "rename-pure".into())));
    assert!(paths(&staged).contains(&("gone.txt".into(), "deleted".into())));
    let renamed = staged
        .files
        .iter()
        .find(|f| f.path == "renamed.txt")
        .unwrap();
    assert_eq!(renamed.previous_path.as_deref(), Some("b.txt"));
    let patch = fx
        .svc
        .patch(
            &fx.thread,
            fx.cwd(),
            staged.from.as_deref().unwrap(),
            staged.to.as_deref().unwrap(),
            &["b.txt".into(), "renamed.txt".into()],
            false,
        )
        .await
        .unwrap();
    assert!(patch.patch.contains("rename from b.txt"));
    let unstaged = fx.list(DiffScope::Unstaged).await;
    assert_eq!(
        unstaged.state,
        DiffListState::Ready,
        "{:?}",
        unstaged.message
    );
    assert!(paths(&unstaged).contains(&("renamed.txt".into(), "change".into())));
    assert!(paths(&unstaged).contains(&("gone.txt".into(), "new".into())));
    assert!(paths(&unstaged).contains(&("forced.log".into(), "change".into())));
    for list in [&staged, &unstaged] {
        for file in &list.files {
            let mut names = Vec::new();
            if let Some(previous) = &file.previous_path {
                names.push(previous.clone());
            }
            names.push(file.path.clone());
            let patch = fx
                .svc
                .patch(
                    &fx.thread,
                    fx.cwd(),
                    list.from.as_deref().unwrap(),
                    list.to.as_deref().unwrap(),
                    &names,
                    false,
                )
                .await
                .unwrap();
            assert!(!patch.patch.is_empty(), "{}", file.path);
        }
    }
    std::fs::remove_file(fx.repo.join("renamed.txt")).unwrap();
    assert!(
        paths(&fx.list(DiffScope::Unstaged).await)
            .contains(&("renamed.txt".into(), "deleted".into()))
    );
    assert_eq!(before, std::fs::read(fx.repo.join(".git/index")).unwrap());
}

#[tokio::test]
async fn index_scopes_expand_split_index_privately() {
    let fx = Fixture::new();
    write(&fx.repo, "a.txt", "staged\n");
    git(&fx.repo, &["add", "a.txt"]);
    git(&fx.repo, &["update-index", "--split-index"]);
    let before = std::fs::read(fx.repo.join(".git/index")).unwrap();
    write(&fx.repo, "a.txt", "unstaged\n");
    assert_eq!(
        paths(&fx.list(DiffScope::Staged).await),
        vec![("a.txt".into(), "change".into())]
    );
    assert_eq!(
        paths(&fx.list(DiffScope::Unstaged).await),
        vec![("a.txt".into(), "change".into())]
    );
    assert_eq!(before, std::fs::read(fx.repo.join(".git/index")).unwrap());
}

#[tokio::test]
async fn unstaged_scope_detects_renames_from_the_index() {
    let fx = Fixture::new();
    let before = std::fs::read(fx.repo.join(".git/index")).unwrap();
    std::fs::rename(fx.repo.join("b.txt"), fx.repo.join("moved.txt")).unwrap();
    let list = fx.list(DiffScope::Unstaged).await;
    assert_eq!(
        paths(&list),
        vec![("moved.txt".into(), "rename-pure".into())]
    );
    assert_eq!(list.files[0].previous_path.as_deref(), Some("b.txt"));
    let patch = fx
        .svc
        .patch(
            &fx.thread,
            fx.cwd(),
            list.from.as_deref().unwrap(),
            list.to.as_deref().unwrap(),
            &["b.txt".into(), "moved.txt".into()],
            false,
        )
        .await
        .unwrap();
    assert!(patch.patch.contains("rename from b.txt"));
    assert_eq!(before, std::fs::read(fx.repo.join(".git/index")).unwrap());
}

#[tokio::test]
async fn staged_scope_with_head_and_no_index_uses_an_empty_tree() {
    let fx = Fixture::new();
    std::fs::remove_file(fx.repo.join(".git/index")).unwrap();
    let list = fx.list(DiffScope::Staged).await;
    assert_eq!(list.state, DiffListState::Ready, "{:?}", list.message);
    assert!(
        paths(&list)
            .iter()
            .any(|(path, kind)| path == "a.txt" && kind == "deleted")
    );
    assert!(!fx.repo.join(".git/index").exists());
}

#[tokio::test]
async fn index_scopes_work_in_unborn_repositories_without_creating_the_index() {
    let fx = Fixture::new();
    let repo = fx._dir.path().join("unborn");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    write(&repo, "only.txt", "only\n");
    let cwd = repo.to_str().unwrap();
    let staged = fx
        .svc
        .diff_list(&fx.thread, cwd, &DiffScope::Staged, None, false, None)
        .await;
    let unstaged = fx
        .svc
        .diff_list(&fx.thread, cwd, &DiffScope::Unstaged, None, false, None)
        .await;
    assert_eq!(staged.state, DiffListState::Ready, "{:?}", staged.message);
    assert!(staged.files.is_empty());
    assert_eq!(paths(&unstaged), vec![("only.txt".into(), "new".into())]);
    assert!(!repo.join(".git/index").exists());
    git(&repo, &["add", "only.txt"]);
    let before = std::fs::read(repo.join(".git/index")).unwrap();
    write(&repo, "only.txt", "edit\n");
    write(&repo, "other.txt", "other\n");
    let staged = fx
        .svc
        .diff_list(&fx.thread, cwd, &DiffScope::Staged, None, false, None)
        .await;
    let unstaged = fx
        .svc
        .diff_list(&fx.thread, cwd, &DiffScope::Unstaged, None, false, None)
        .await;
    assert_eq!(paths(&staged), vec![("only.txt".into(), "new".into())]);
    assert_eq!(
        paths(&unstaged),
        vec![
            ("only.txt".into(), "change".into()),
            ("other.txt".into(), "new".into())
        ]
    );
    assert_eq!(before, std::fs::read(repo.join(".git/index")).unwrap());
}

#[tokio::test]
async fn index_scopes_resolve_subdirectories_and_ignore_whitespace() {
    let fx = Fixture::new();
    std::fs::create_dir(fx.repo.join("sub")).unwrap();
    write(&fx.repo, "a.txt", "one \ntwo\nthree\n");
    git(&fx.repo, &["add", "a.txt"]);
    write(&fx.repo, "b.txt", "bee \n");
    let cwd = fx.repo.join("sub");
    let visible = fx
        .svc
        .diff_list(
            &fx.thread,
            cwd.to_str().unwrap(),
            &DiffScope::Staged,
            None,
            false,
            None,
        )
        .await;
    assert_eq!(paths(&visible), vec![("a.txt".into(), "change".into())]);
    let patch = fx
        .svc
        .patch(
            &fx.thread,
            cwd.to_str().unwrap(),
            visible.from.as_deref().unwrap(),
            visible.to.as_deref().unwrap(),
            &["a.txt".into()],
            false,
        )
        .await
        .unwrap();
    assert!(patch.patch.contains("+one "));
    for scope in [DiffScope::Staged, DiffScope::Unstaged] {
        let list = fx
            .svc
            .diff_list(&fx.thread, cwd.to_str().unwrap(), &scope, None, true, None)
            .await;
        assert_eq!(list.state, DiffListState::Ready, "{:?}", list.message);
        assert!(list.files.is_empty(), "{:?}", paths(&list));
    }
}

#[tokio::test]
async fn index_scopes_keep_conflicted_paths_out_of_staged_deletions() {
    let fx = Fixture::new();
    git(&fx.repo, &["checkout", "-q", "-b", "side"]);
    write(&fx.repo, "a.txt", "side\n");
    git(&fx.repo, &["commit", "-qam", "side"]);
    git(&fx.repo, &["checkout", "-q", "-"]);
    write(&fx.repo, "a.txt", "main\n");
    git(&fx.repo, &["commit", "-qam", "main"]);
    // The merge needs a committer identity like every other command here: without one (a CI
    // runner has no global git identity) git refuses before merging and leaves no conflict.
    let status = goat2_host_testkit::git()
        .current_dir(&fx.repo)
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "merge",
            "side",
        ])
        .output()
        .unwrap();
    assert!(!status.status.success());
    assert!(
        !git(&fx.repo, &["ls-files", "--unmerged", "--", "a.txt"]).is_empty(),
        "merge must stop on the a.txt conflict: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let before = std::fs::read(fx.repo.join(".git/index")).unwrap();
    let staged = fx.list(DiffScope::Staged).await;
    let unstaged = fx.list(DiffScope::Unstaged).await;
    assert_eq!(staged.state, DiffListState::Ready, "{:?}", staged.message);
    assert!(!paths(&staged).iter().any(|(p, _)| p == "a.txt"));
    assert_eq!(
        unstaged.state,
        DiffListState::Ready,
        "{:?}",
        unstaged.message
    );
    assert!(paths(&unstaged).contains(&("a.txt".into(), "change".into())));
    assert_eq!(before, std::fs::read(fx.repo.join(".git/index")).unwrap());
}

#[tokio::test]
async fn index_scopes_issue_large_truncated_patches() {
    let fx = Fixture::new();
    write(&fx.repo, "large.txt", &"0123456789abcdef\n".repeat(650_000));
    git(&fx.repo, &["add", "large.txt"]);
    write(&fx.repo, "large.txt", &"fedcba9876543210\n".repeat(650_000));
    for (scope, change) in [(DiffScope::Staged, "new"), (DiffScope::Unstaged, "change")] {
        let list = fx.list(scope).await;
        assert_eq!(list.state, DiffListState::Ready, "{:?}", list.message);
        assert_eq!(paths(&list), vec![("large.txt".into(), change.into())]);
        let patch = fx
            .svc
            .patch(
                &fx.thread,
                fx.cwd(),
                list.from.as_deref().unwrap(),
                list.to.as_deref().unwrap(),
                &["large.txt".into()],
                false,
            )
            .await
            .unwrap();
        assert!(patch.truncated);
        assert!(patch.patch.contains(CHECKPOINT_DIFF_TRUNCATED_MARKER));
    }
}

#[tokio::test]
async fn a_turn_that_changes_three_files_lists_exactly_those_three() {
    let fx = Fixture::new();
    let status_before = git(&fx.repo, &["status", "--porcelain"]);
    fx.run_turn("run-1", |repo| {
        write(repo, "a.txt", "one\nTWO\nthree\nfour\n");
        write(repo, "src/new.rs", "fn main() {}\n");
        std::fs::remove_file(repo.join("gone.txt")).unwrap();
        // Ignored output never counts.
        write(repo, "ignored/out.bin", "x");
        write(repo, "debug.log", "x");
    })
    .await;
    let list = fx.list(DiffScope::Turn).await;
    assert_eq!(list.state, DiffListState::Ready, "{:?}", list.message);
    assert_eq!(list.turn, Some(1));
    assert_eq!(list.run_id, Some(RunId::new("run-1")));
    assert_eq!(
        paths(&list),
        vec![
            ("a.txt".into(), "change".into()),
            ("gone.txt".into(), "deleted".into()),
            ("src/new.rs".into(), "new".into()),
        ]
    );
    let a = &list.files[0];
    assert_eq!((a.additions, a.deletions), (2, 1));
    assert_eq!(
        (
            list.totals.count,
            list.totals.additions,
            list.totals.deletions
        ),
        (3, 3, 2)
    );
    // Refs are v1's layout; turn 0 is the folder before the run.
    let refs = git(
        &fx.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat/checkpoints",
        ],
    );
    assert_eq!(
        refs.lines().collect::<Vec<_>>(),
        vec![checkpoint_ref("thread-1", 0), checkpoint_ref("thread-1", 1)]
    );
    // The person's index and status are untouched (git status shows the edits, nothing staged).
    let status_after = git(&fx.repo, &["status", "--porcelain"]);
    assert_eq!(status_before, "");
    assert!(
        status_after
            .lines()
            .all(|l| !l.starts_with(['A', 'M', 'D'])),
        "{status_after}"
    );
    // The index file was written and holds the list (first paint needs no git).
    let index: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fx.data.join("threads/thread-1/checkpoints/index.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(index["turns"][1]["files"].as_array().unwrap().len(), 3);

    let patch = fx
        .svc
        .patch(
            &fx.thread,
            fx.cwd(),
            list.from.as_deref().unwrap(),
            list.to.as_deref().unwrap(),
            &["a.txt".into()],
            false,
        )
        .await
        .unwrap();
    assert!(!patch.truncated);
    assert!(
        patch.patch.starts_with("diff --git a/a.txt b/a.txt\n"),
        "{}",
        patch.patch
    );
    assert!(patch.patch.contains("-two\n+TWO\n"));
    assert!(!patch.patch.contains("gone.txt"));
}

#[tokio::test]
async fn second_turn_shows_only_its_own_changes_and_thread_shows_all() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "changed\n"))
        .await;
    fx.run_turn("run-2", |repo| write(repo, "b.txt", "bee 2\n"))
        .await;
    let turn = fx.list(DiffScope::Turn).await;
    assert_eq!(turn.turn, Some(2));
    assert_eq!(paths(&turn), vec![("b.txt".into(), "change".into())]);
    // An older turn by its run.
    let first = fx
        .svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&RunId::new("run-1")),
            false,
            None,
        )
        .await;
    assert_eq!(paths(&first), vec![("a.txt".into(), "change".into())]);
    // Thread: turn 0 to the folder now, including an edit made after the last turn.
    write(&fx.repo, "late.txt", "late\n");
    let thread = fx.list(DiffScope::Thread).await;
    assert_eq!(thread.state, DiffListState::Ready, "{:?}", thread.message);
    assert_eq!(
        paths(&thread),
        vec![
            ("a.txt".into(), "change".into()),
            ("b.txt".into(), "change".into()),
            ("late.txt".into(), "new".into())
        ]
    );
    // Snapshots publish no ref.
    let refs = git(
        &fx.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat/checkpoints",
        ],
    );
    assert_eq!(refs.lines().count(), 3);
    assert_eq!(
        turn.turns.iter().map(|t| t.turn).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
}

#[tokio::test]
async fn a_running_turn_waits_for_its_checkpoint() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "changed\n"))
        .await;
    let active = RunId::new("run-2");
    let waiting = fx
        .svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            None,
            false,
            Some(&active),
        )
        .await;
    assert_eq!(waiting.state, DiffListState::WaitingForCheckpoint);
    assert!(waiting.files.is_empty());
    let asked = fx
        .svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&active),
            false,
            Some(&active),
        )
        .await;
    assert_eq!(asked.state, DiffListState::WaitingForCheckpoint);
    // An earlier turn stays readable while the next runs.
    let earlier = fx
        .svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&RunId::new("run-1")),
            false,
            Some(&active),
        )
        .await;
    assert_eq!(earlier.state, DiffListState::Ready);
}

#[tokio::test]
async fn uncommitted_lists_tracked_edits_and_untracked_files() {
    let fx = Fixture::new();
    let empty = fx.list(DiffScope::Uncommitted).await;
    assert_eq!(empty.state, DiffListState::Ready);
    assert!(empty.files.is_empty());
    write(&fx.repo, "a.txt", "x\n");
    write(&fx.repo, "untracked.txt", "u\n");
    write(&fx.repo, "debug.log", "ignored\n");
    git(&fx.repo, &["mv", "b.txt", "c.txt"]);
    let list = fx.list(DiffScope::Uncommitted).await;
    assert_eq!(
        paths(&list),
        vec![
            ("a.txt".into(), "change".into()),
            ("c.txt".into(), "rename-pure".into()),
            ("untracked.txt".into(), "new".into()),
        ]
    );
    assert_eq!(list.files[1].previous_path.as_deref(), Some("b.txt"));
    // A staged file that ignore rules match still belongs to the snapshot (v1 :1230-1273).
    write(&fx.repo, "forced.log", "f\n");
    git(&fx.repo, &["add", "-f", "forced.log"]);
    let list = fx.list(DiffScope::Uncommitted).await;
    assert!(
        paths(&list).iter().any(|(p, _)| p == "forced.log"),
        "{:?}",
        paths(&list)
    );
    let patch = fx
        .svc
        .patch(
            &fx.thread,
            fx.cwd(),
            list.from.as_deref().unwrap(),
            list.to.as_deref().unwrap(),
            &["untracked.txt".into()],
            false,
        )
        .await
        .unwrap();
    assert!(patch.patch.contains("+u\n"), "{}", patch.patch);
}

#[tokio::test]
async fn a_branch_switch_during_a_turn_is_not_the_turns_change() {
    let fx = Fixture::new();
    git(&fx.repo, &["checkout", "-q", "-b", "other"]);
    write(&fx.repo, "other.txt", "from the other branch\n");
    write(&fx.repo, "b.txt", "bee on other\n");
    git(&fx.repo, &["add", "-A"]);
    git(&fx.repo, &["commit", "-q", "-m", "other"]);
    git(&fx.repo, &["checkout", "-q", "main"]);
    // Make sure the reflog second of the switch differs from the baseline's.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fx.run_turn("run-1", |repo| {
        write(repo, "a.txt", "agent edit\n");
        git(repo, &["checkout", "-q", "other"]);
    })
    .await;
    let list = fx.list(DiffScope::Turn).await;
    assert_eq!(list.state, DiffListState::Ready, "{:?}", list.message);
    assert_eq!(paths(&list), vec![("a.txt".into(), "change".into())]);
    // The checkpoint after the switch carries the turn start (v1 buildTurnStart) as second parent,
    // so the patch starts from the other branch's files too.
    let parents = git(
        &fx.repo,
        &[
            "rev-list",
            "--parents",
            "-n",
            "1",
            &checkpoint_ref("thread-1", 1),
        ],
    );
    assert_eq!(parents.split_whitespace().count(), 3, "{parents}");
    let patch = fx
        .svc
        .patch(
            &fx.thread,
            fx.cwd(),
            list.from.as_deref().unwrap(),
            list.to.as_deref().unwrap(),
            &["a.txt".into()],
            false,
        )
        .await
        .unwrap();
    assert!(
        patch.patch.contains(
            "+agent edit
"
        ),
        "{}",
        patch.patch
    );
    assert!(!patch.patch.contains("other.txt") && !patch.patch.contains("b.txt"));
}

#[tokio::test]
async fn the_index_is_rebuilt_from_refs() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "changed\n"))
        .await;
    std::fs::remove_file(fx.data.join("threads/thread-1/checkpoints/index.json")).unwrap();
    let list = fx.list(DiffScope::Turn).await;
    assert_eq!(list.run_id, Some(RunId::new("run-1")));
    assert_eq!(paths(&list), vec![("a.txt".into(), "change".into())]);
    // The next turn continues the numbering instead of overwriting turn 1.
    fx.run_turn("run-2", |repo| write(repo, "b.txt", "b2\n"))
        .await;
    assert_eq!(fx.list(DiffScope::Turn).await.turn, Some(2));
}

#[tokio::test]
async fn rebuilt_turn_index_caches_binary_and_empty_file_stats() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| {
        std::fs::write(repo.join("image.png"), b"\0binary\0").unwrap();
        std::fs::write(repo.join("empty.txt"), b"").unwrap();
    })
    .await;
    let index_path = fx.data.join("threads/thread-1/checkpoints/index.json");
    std::fs::remove_file(&index_path).unwrap();
    let restarted = Fixture {
        svc: CheckpointService::new(&fx.data),
        ..fx
    };
    let first = restarted.list(DiffScope::Turn).await;
    assert_eq!(first.state, DiffListState::Ready);
    let image = first.files.iter().find(|f| f.path == "image.png").unwrap();
    assert_eq!(image.binary, Some(true));
    let empty = first.files.iter().find(|f| f.path == "empty.txt").unwrap();
    assert_eq!(
        (empty.binary, empty.additions, empty.deletions),
        (Some(false), 0, 0)
    );
    let index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&index_path).unwrap()).unwrap();
    let entry = index["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["runId"] == "run-1")
        .unwrap();
    assert_eq!(entry["files"].as_array().unwrap().len(), 2);
    assert_eq!(restarted.list(DiffScope::Turn).await.files, first.files);
}

#[tokio::test]
async fn folders_outside_git_and_threads_without_turns() {
    let fx = Fixture::new();
    let plain = tempfile::tempdir().unwrap();
    // Too big for a private checkpoint git folder (shadow.rs MAX_BYTES; a sparse file).
    std::fs::File::create(plain.path().join("big.bin"))
        .unwrap()
        .set_len(200 * 1024 * 1024 + 1)
        .unwrap();
    let list = fx
        .svc
        .diff_list(
            &fx.thread,
            plain.path().to_str().unwrap(),
            &DiffScope::Turn,
            None,
            false,
            None,
        )
        .await;
    assert_eq!(list.state, DiffListState::NotRepository);
    // No checkpoint is attempted outside git in a folder too big for a private git folder.
    fx.svc
        .before_run(
            &fx.thread,
            plain.path().to_str().unwrap(),
            &RunId::new("plain"),
        )
        .await;
    assert!(
        !fx.data
            .join("threads/thread-1/checkpoints/index.json")
            .exists()
    );
    assert_eq!(
        fx.list(DiffScope::Turn).await.state,
        DiffListState::NoCheckpoint
    );
    assert_eq!(
        fx.list(DiffScope::Thread).await.state,
        DiffListState::NoCheckpoint
    );
    // A folder outside git answers not_repository for every scope, pr included.
    let pr = fx
        .svc
        .diff_list(
            &fx.thread,
            plain.path().to_str().unwrap(),
            &DiffScope::Pr,
            None,
            false,
            None,
        )
        .await;
    assert_eq!(pr.state, DiffListState::NotRepository);
    // In git with no linked pull request: unavailable, saying so.
    let pr = fx.list(DiffScope::Pr).await;
    assert_eq!(pr.state, DiffListState::Unavailable);
    assert_eq!(
        pr.message.as_deref(),
        Some("This thread has no linked pull request.")
    );
}

#[tokio::test]
async fn an_unborn_branch_is_checkpointed_and_listed() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    let data = dir.path().join("data");
    let thread = ThreadId::new("t");
    std::fs::create_dir_all(data.join("threads/t")).unwrap();
    let svc = CheckpointService::new(&data);
    let cwd = repo.to_str().unwrap();
    svc.before_run(&thread, cwd, &RunId::new("r1")).await;
    write(&repo, "first.txt", "hello\n");
    svc.after_run(&thread, cwd, &RunId::new("r1"));
    svc.settled(&thread).await;
    let list = svc
        .diff_list(&thread, cwd, &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(paths(&list), vec![("first.txt".into(), "new".into())]);
    let unc = svc
        .diff_list(&thread, cwd, &DiffScope::Uncommitted, None, false, None)
        .await;
    assert_eq!(paths(&unc), vec![("first.txt".into(), "new".into())]);
}

#[tokio::test]
async fn patches_are_cut_at_the_cap_with_v1_marker() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| {
        write(repo, "big.txt", &"line of text\n".repeat(2000))
    })
    .await;
    let list = fx.list(DiffScope::Turn).await;
    let (from, to) = (list.from.unwrap(), list.to.unwrap());
    let (patch, truncated) = capped_patch(&fx.repo, &from, &to, false, &[None], 1000)
        .await
        .unwrap();
    assert!(truncated);
    assert_eq!(patch.len(), 1000);
    assert!(patch.ends_with(CHECKPOINT_DIFF_TRUNCATED_MARKER));
    let (whole, truncated) = capped_patch(&fx.repo, &from, &to, false, &[None], 10_000_000)
        .await
        .unwrap();
    assert!(!truncated);
    assert!(whole.len() > 20_000);
    // Bad input is refused before git runs.
    assert!(matches!(
        fx.svc
            .patch(&fx.thread, fx.cwd(), "HEAD", &to, &["a".into()], false)
            .await,
        Err(PatchError::Invalid(_))
    ));
    assert!(matches!(
        fx.svc
            .patch(&fx.thread, fx.cwd(), &from, &to, &[], false)
            .await,
        Err(PatchError::Invalid(_))
    ));
}

#[tokio::test]
async fn a_stale_index_after_a_restart_never_overwrites_a_published_turn() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "one\n"))
        .await;
    let index_path = fx.data.join("threads/thread-1/checkpoints/index.json");
    let after_one = std::fs::read(&index_path).unwrap();
    fx.run_turn("run-2", |repo| write(repo, "b.txt", "two\n"))
        .await;
    let turn2 = git(&fx.repo, &["rev-parse", &checkpoint_ref("thread-1", 2)]);
    // The host died after publishing turn 2 but before saving the index: the file still says turn 1.
    std::fs::write(&index_path, after_one).unwrap();
    let restarted = Fixture {
        svc: CheckpointService::new(&fx.data),
        ..fx
    };
    restarted
        .run_turn("run-3", |repo| write(repo, "c.txt", "three\n"))
        .await;
    assert_eq!(
        git(
            &restarted.repo,
            &["rev-parse", &checkpoint_ref("thread-1", 2)]
        ),
        turn2
    );
    let turn = restarted.list(DiffScope::Turn).await;
    assert_eq!(turn.turn, Some(3));
    assert_eq!(paths(&turn), vec![("c.txt".into(), "new".into())]);
    let second = restarted
        .svc
        .diff_list(
            &restarted.thread,
            restarted.cwd(),
            &DiffScope::Turn,
            Some(&RunId::new("run-2")),
            false,
            None,
        )
        .await;
    assert_eq!(paths(&second), vec![("b.txt".into(), "change".into())]);
}

#[tokio::test]
async fn a_finished_run_reads_as_waiting_until_its_capture_is_done() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "one\n"))
        .await;
    fx.svc
        .before_run(&fx.thread, fx.cwd(), &RunId::new("run-2"))
        .await;
    write(&fx.repo, "b.txt", "two\n");
    // Another capture holds the folder: the end capture of run-2 stays queued, and after_run does
    // not wait for it.
    let held = fx.svc.lock_for(&fx.repo).await.lock_owned().await;
    let started = std::time::Instant::now();
    fx.svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-2"));
    // Waiting for the held lock would never return; the bound only allows for a loaded machine.
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    for asked in [None, Some(RunId::new("run-2"))] {
        let list = fx
            .svc
            .diff_list(
                &fx.thread,
                fx.cwd(),
                &DiffScope::Turn,
                asked.as_ref(),
                false,
                None,
            )
            .await;
        assert_eq!(list.state, DiffListState::WaitingForCheckpoint, "{asked:?}");
        assert_eq!(list.run_id, Some(RunId::new("run-2")));
    }
    drop(held);
    fx.settle().await;
    let list = fx.list(DiffScope::Turn).await;
    assert_eq!(list.run_id, Some(RunId::new("run-2")));
    assert_eq!(paths(&list), vec![("b.txt".into(), "change".into())]);
}

#[tokio::test]
async fn a_baseline_behind_a_busy_folder_gives_up_within_its_budget() {
    let fx = Fixture::new();
    let svc =
        CheckpointService::with_baseline_budget(&fx.data, std::time::Duration::from_millis(300));
    let held = svc.lock_for(&fx.repo).await.lock_owned().await;
    let started = std::time::Instant::now();
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("run-2"))
        .await;
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    drop(held);
    let refs = git(
        &fx.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat/checkpoints",
        ],
    );
    assert_eq!(refs, "");
}

#[tokio::test]
async fn patches_are_served_only_for_listed_ranges_and_paths() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "changed\n"))
        .await;
    let list = fx.list(DiffScope::Turn).await;
    let (from, to) = (list.from.clone().unwrap(), list.to.clone().unwrap());
    assert!(
        fx.svc
            .patch(&fx.thread, fx.cwd(), &from, &to, &["a.txt".into()], false)
            .await
            .is_ok()
    );
    let unlisted = fx
        .svc
        .patch(&fx.thread, fx.cwd(), &from, &to, &["b.txt".into()], false)
        .await;
    assert!(matches!(unlisted, Err(PatchError::Invalid(_))));
    let other_thread = fx
        .svc
        .patch(
            &ThreadId::new("thread-2"),
            fx.cwd(),
            &from,
            &to,
            &["a.txt".into()],
            false,
        )
        .await;
    assert!(matches!(other_thread, Err(PatchError::Invalid(_))));
    let reversed = fx
        .svc
        .patch(&fx.thread, fx.cwd(), &to, &from, &["a.txt".into()], false)
        .await;
    assert!(matches!(reversed, Err(PatchError::Invalid(_))));
}

#[tokio::test]
async fn an_unborn_branch_keeps_a_force_staged_ignored_file() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    write(&repo, ".gitignore", "*.log\n");
    write(&repo, "keep.log", "kept\n");
    git(&repo, &["add", "-f", "keep.log"]);
    let svc = CheckpointService::new(dir.path().join("data"));
    let list = svc
        .diff_list(
            &ThreadId::new("t"),
            repo.to_str().unwrap(),
            &DiffScope::Uncommitted,
            None,
            false,
            None,
        )
        .await;
    let names: Vec<&str> = list.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(names, vec![".gitignore", "keep.log"]);
}

#[tokio::test]
async fn a_seal_still_running_at_the_next_start_is_cancelled_not_fed_the_next_runs_edits() {
    let fx = Fixture::new();
    // run-1's baseline (turn 0) must succeed: the long test budget, also on a loaded machine.
    let svc = CheckpointService::new(&fx.data);
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("run-1"))
        .await;
    write(&fx.repo, "a.txt", "run one\n");
    // The folder is busy, so run-1's seal cannot start before run-2 does; run-2's start gives up on
    // it after a short budget (the held lock makes that wait a timeout every time).
    let held = svc.lock_for(&fx.repo).await.lock_owned().await;
    svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-1"));
    svc.set_baseline_budget(std::time::Duration::from_millis(300));
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("run-2"))
        .await;
    // run-2 edits after its start; then the folder frees up.
    write(&fx.repo, "b.txt", "run two\n");
    drop(held);
    svc.settled(&fx.thread).await;
    let refs = git(
        &fx.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat/checkpoints",
        ],
    );
    assert_eq!(
        refs.lines().collect::<Vec<_>>(),
        vec![checkpoint_ref("thread-1", 0)],
        "{refs}"
    );
    let first = svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&RunId::new("run-1")),
            false,
            None,
        )
        .await;
    assert_eq!(first.state, DiffListState::Unavailable, "{first:?}");
    assert_eq!(first.turns[1].status, "cancelled");
    assert_eq!(first.turn, Some(1));
    // The next run gets the next number and its own folder.
    svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-2"));
    svc.settled(&fx.thread).await;
    let second = svc
        .diff_list(&fx.thread, fx.cwd(), &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(second.turn, Some(2));
    assert_eq!(second.run_id, Some(RunId::new("run-2")));
}

#[tokio::test]
async fn list_reads_racing_a_seal_never_show_the_previous_turn() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "one\n"))
        .await;
    fx.svc
        .before_run(&fx.thread, fx.cwd(), &RunId::new("run-2"))
        .await;
    write(&fx.repo, "b.txt", "two\n");
    fx.svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-2"));
    let reads: Vec<_> = (0..24)
        .map(|_| {
            let svc = fx.svc.clone();
            let (thread, cwd) = (fx.thread.clone(), fx.cwd().to_owned());
            tokio::spawn(async move {
                svc.diff_list(&thread, &cwd, &DiffScope::Turn, None, false, None)
                    .await
            })
        })
        .collect();
    for read in reads {
        let list = read.await.unwrap();
        assert!(
            list.state == DiffListState::WaitingForCheckpoint
                || list.run_id == Some(RunId::new("run-2")),
            "{list:?}"
        );
    }
    fx.settle().await;
}

#[tokio::test]
async fn a_seal_is_settled_before_the_next_start_even_when_baselines_are_skipped() {
    let fx = Fixture::new();
    let svc =
        CheckpointService::with_baseline_budget(&fx.data, std::time::Duration::from_millis(200));
    let held = svc.lock_for(&fx.repo).await.lock_owned().await;
    // Two baseline timeouts in a row: baselines on this folder are skipped from now on.
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("t1"))
        .await;
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("t2"))
        .await;
    write(&fx.repo, "a.txt", "run one\n");
    svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-1"));
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("run-2"))
        .await;
    write(&fx.repo, "b.txt", "run two\n");
    drop(held);
    svc.settled(&fx.thread).await;
    let refs = git(
        &fx.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat/checkpoints",
        ],
    );
    assert_eq!(refs, "", "the cancelled seal published nothing");
    let first = svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&RunId::new("run-1")),
            false,
            None,
        )
        .await;
    assert_eq!(first.state, DiffListState::Unavailable, "{first:?}");
}

#[tokio::test]
async fn a_cancellation_being_recorded_reads_as_waiting_never_as_the_previous_turn() {
    let fx = Fixture::new();
    let svc = CheckpointService::new(&fx.data);
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("run-1"))
        .await;
    write(&fx.repo, "a.txt", "one\n");
    svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-1"));
    svc.settled(&fx.thread).await;
    svc.set_baseline_budget(std::time::Duration::from_millis(200));
    // run-2's seal and then its cancellation record wait for the thread lock the test holds.
    let thread_lock = svc.thread_lock(&fx.thread).lock_owned().await;
    write(&fx.repo, "b.txt", "two\n");
    svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-2"));
    let starting = {
        let (svc, thread, cwd) = (svc.clone(), fx.thread.clone(), fx.cwd().to_owned());
        tokio::spawn(async move { svc.before_run(&thread, &cwd, &RunId::new("run-3")).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    // run-3's run.started is on disk while its start settles run-2 (the store's active run).
    let run3 = RunId::new("run-3");
    let latest = svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            None,
            false,
            Some(&run3),
        )
        .await;
    assert_eq!(
        latest.state,
        DiffListState::WaitingForCheckpoint,
        "{latest:?}"
    );
    assert_eq!(latest.run_id, Some(run3.clone()));
    for asked in [Some(RunId::new("run-2"))] {
        let list = svc
            .diff_list(
                &fx.thread,
                fx.cwd(),
                &DiffScope::Turn,
                asked.as_ref(),
                false,
                Some(&run3),
            )
            .await;
        // The cancellation is recorded (a file write) before the run starts: the turn reads as
        // run-2's, never as run-1's.
        assert_eq!(list.run_id, Some(RunId::new("run-2")), "{asked:?} {list:?}");
        assert!(
            matches!(
                list.state,
                DiffListState::WaitingForCheckpoint | DiffListState::Unavailable
            ),
            "{asked:?} {list:?}"
        );
    }
    drop(thread_lock);
    starting.await.unwrap();
    let list = svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&RunId::new("run-2")),
            false,
            Some(&run3),
        )
        .await;
    assert_eq!(list.state, DiffListState::Unavailable, "{list:?}");
    assert_eq!(list.run_id, Some(RunId::new("run-2")));
}

#[tokio::test]
async fn a_run_being_cancelled_while_the_next_one_runs_never_reads_as_an_earlier_turn() {
    let fx = Fixture::new();
    let svc = CheckpointService::new(&fx.data);
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("run-1"))
        .await;
    write(&fx.repo, "a.txt", "one\n");
    svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-1"));
    svc.settled(&fx.thread).await;
    svc.set_baseline_budget(std::time::Duration::from_millis(300));
    let thread_lock = svc.thread_lock(&fx.thread).lock_owned().await;
    write(&fx.repo, "b.txt", "two\n");
    svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-2"));
    // run-3 is active (its run.started is written before its baseline settles run-2).
    let run3 = RunId::new("run-3");
    let run2 = RunId::new("run-2");
    // Read before run-3's start arms its 300 ms deadline: until that deadline cancels run-2's
    // seal the host state is exactly this, and a read racing the deadline on a loaded machine
    // could see the cancellation already done (mac-studio gate flake, 2026-11-30).
    let waiting = svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&run2),
            false,
            Some(&run3),
        )
        .await;
    assert_eq!(
        waiting.state,
        DiffListState::WaitingForCheckpoint,
        "{waiting:?}"
    );
    assert_eq!(waiting.run_id, Some(run2.clone()));
    let mut starting = {
        let (svc, thread, cwd) = (svc.clone(), fx.thread.clone(), fx.cwd().to_owned());
        tokio::spawn(async move { svc.before_run(&thread, &cwd, &RunId::new("run-3")).await })
    };
    // While the start waits and then cancels run-2's seal, run-2 reads as itself (waiting, then
    // unavailable), never as run-1, however the reads and the deadline interleave.
    loop {
        let during = svc
            .diff_list(
                &fx.thread,
                fx.cwd(),
                &DiffScope::Turn,
                Some(&run2),
                false,
                Some(&run3),
            )
            .await;
        assert_eq!(during.run_id, Some(run2.clone()), "{during:?}");
        assert!(
            matches!(
                during.state,
                DiffListState::WaitingForCheckpoint | DiffListState::Unavailable
            ),
            "{during:?}"
        );
        if starting.is_finished() {
            break;
        }
        tokio::task::yield_now().await;
    }
    (&mut starting).await.unwrap();
    drop(thread_lock);
    let after = svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&run2),
            false,
            Some(&run3),
        )
        .await;
    assert_eq!(after.state, DiffListState::Unavailable, "{after:?}");
    assert_eq!(after.run_id, Some(run2.clone()));
    // A restart keeps the cancelled turn and its number.
    let restarted = CheckpointService::new(&fx.data);
    let again = restarted
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&run2),
            false,
            None,
        )
        .await;
    assert_eq!(again.state, DiffListState::Unavailable, "{again:?}");
    assert_eq!(again.turn, Some(2));
    write(&fx.repo, "c.txt", "three\n");
    restarted.after_run(&fx.thread, fx.cwd(), &run3);
    restarted.settled(&fx.thread).await;
    let third = restarted
        .diff_list(&fx.thread, fx.cwd(), &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(third.turn, Some(3));
    assert_eq!(third.run_id, Some(run3));
}

#[tokio::test]
async fn a_reservation_left_by_a_stopped_host_reads_unavailable_and_keeps_its_number() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "one\n"))
        .await;
    // The host stopped right after run-2 ended: its reservation is on disk, its seal never ran.
    let index_path = fx.data.join("threads/thread-1/checkpoints/index.json");
    let mut index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&index_path).unwrap()).unwrap();
    index["turns"].as_array_mut().unwrap().push(serde_json::json!({
        "turn": 2, "runId": "run-2", "status": "pending", "commit": null, "capturedAt": "2026-11-29T00:00:00Z", "reservedAt": chrono::Utc::now().to_rfc3339()
    }));
    std::fs::write(&index_path, serde_json::to_vec(&index).unwrap()).unwrap();
    // The thread log has run-2's start.
    let log = fx.data.join("threads/thread-1/test-runs.log");
    let runs = std::fs::read_to_string(&log).unwrap();
    std::fs::write(&log, format!("{runs}run-2\n")).unwrap();
    let restarted = Fixture {
        svc: CheckpointService::new(&fx.data),
        ..fx
    };
    let latest = restarted.list(DiffScope::Turn).await;
    assert_eq!(latest.state, DiffListState::Unavailable, "{latest:?}");
    assert_eq!(latest.run_id, Some(RunId::new("run-2")));
    restarted
        .run_turn("run-3", |repo| write(repo, "c.txt", "c\n"))
        .await;
    // The dead reservation keeps turn 2; the next run's start takes a baseline as turn 3, so run-3
    // (turn 4) still shows exactly its own change.
    let third = restarted.list(DiffScope::Turn).await;
    assert_eq!(
        (third.turn, third.run_id.clone()),
        (Some(4), Some(RunId::new("run-3")))
    );
    assert_eq!(paths(&third), vec![("c.txt".into(), "new".into())]);
}

#[tokio::test]
async fn an_index_behind_the_refs_never_puts_a_new_run_below_an_older_one() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "1\n"))
        .await;
    let index_path = fx.data.join("threads/thread-1/checkpoints/index.json");
    let after_one = std::fs::read(&index_path).unwrap();
    fx.run_turn("run-2", |repo| write(repo, "b.txt", "2\n"))
        .await;
    fx.run_turn("run-3", |repo| write(repo, "c.txt", "3\n"))
        .await;
    // The file stopped at turn 1, turn 3 is published, turn 2 is not (a gap below the highest ref).
    std::fs::write(&index_path, after_one).unwrap();
    git(
        &fx.repo,
        &["update-ref", "-d", &checkpoint_ref("thread-1", 2)],
    );
    let turn3 = git(&fx.repo, &["rev-parse", &checkpoint_ref("thread-1", 3)]);
    let restarted = Fixture {
        svc: CheckpointService::new(&fx.data),
        ..fx
    };
    restarted
        .run_turn("run-4", |repo| write(repo, "d.txt", "4\n"))
        .await;
    let latest = restarted.list(DiffScope::Turn).await;
    assert_eq!(latest.state, DiffListState::Ready, "{latest:?}");
    assert_eq!(
        (latest.turn, latest.run_id.clone()),
        (Some(4), Some(RunId::new("run-4")))
    );
    assert_eq!(paths(&latest), vec![("d.txt".into(), "new".into())]);
    assert_eq!(
        git(
            &restarted.repo,
            &["rev-parse", &checkpoint_ref("thread-1", 3)]
        ),
        turn3
    );
    let refs = git(
        &restarted.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &checkpoint_ref("thread-1", 2),
        ],
    );
    assert_eq!(refs, "");
}

#[tokio::test]
async fn a_reservation_cancelled_on_a_taken_number_stays_its_runs_and_the_next_run_comes_after() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "1\n"))
        .await;
    let index_path = fx.data.join("threads/thread-1/checkpoints/index.json");
    let after_one = std::fs::read(&index_path).unwrap();
    fx.run_turn("run-y", |repo| write(repo, "y.txt", "y\n"))
        .await;
    // The file does not know turn 2 (run-y's ref).
    std::fs::write(&index_path, after_one).unwrap();
    let svc =
        CheckpointService::with_baseline_budget(&fx.data, std::time::Duration::from_millis(200));
    let thread_lock = svc.thread_lock(&fx.thread).lock_owned().await;
    write(&fx.repo, "x.txt", "x\n");
    svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-x"));
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("run-next"))
        .await;
    drop(thread_lock);
    svc.settled(&fx.thread).await;
    let restarted = Fixture {
        svc: CheckpointService::new(&fx.data),
        ..fx
    };
    // The newest run is run-next (it started and the host stopped): unavailable, its own.
    let latest = restarted.list(DiffScope::Turn).await;
    assert_eq!(latest.state, DiffListState::Unavailable, "{latest:?}");
    assert_eq!(latest.run_id, Some(RunId::new("run-next")));
    let y = restarted
        .svc
        .diff_list(
            &restarted.thread,
            restarted.cwd(),
            &DiffScope::Turn,
            Some(&RunId::new("run-y")),
            false,
            None,
        )
        .await;
    assert_eq!(
        (y.state.clone(), y.turn),
        (DiffListState::Ready, Some(2)),
        "{y:?}"
    );
    restarted
        .run_turn("run-z", |repo| write(repo, "z.txt", "z\n"))
        .await;
    let z = restarted.list(DiffScope::Turn).await;
    assert_eq!(
        (z.state.clone(), z.turn, z.run_id.clone()),
        (DiffListState::Ready, Some(5), Some(RunId::new("run-z"))),
        "{z:?}"
    );
    assert_eq!(paths(&z), vec![("z.txt".into(), "new".into())]);
    let x = restarted
        .svc
        .diff_list(
            &restarted.thread,
            restarted.cwd(),
            &DiffScope::Turn,
            Some(&RunId::new("run-x")),
            false,
            None,
        )
        .await;
    assert_eq!(x.state, DiffListState::Unavailable, "{x:?}");
}

#[tokio::test]
async fn thread_scope_without_the_first_baseline_is_unavailable_never_short() {
    let fx = Fixture::new();
    let svc =
        CheckpointService::with_baseline_budget(&fx.data, std::time::Duration::from_millis(200));
    // The first baseline times out (the folder is busy), the end checkpoint succeeds.
    let held = svc.lock_for(&fx.repo).await.lock_owned().await;
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("run-1"))
        .await;
    drop(held);
    write(&fx.repo, "new.txt", "added by run 1\n");
    svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-1"));
    svc.settled(&fx.thread).await;
    let refs = git(
        &fx.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat/checkpoints",
        ],
    );
    assert_eq!(
        refs.lines().collect::<Vec<_>>(),
        vec![checkpoint_ref("thread-1", 1)]
    );
    let thread = svc
        .diff_list(&fx.thread, fx.cwd(), &DiffScope::Thread, None, false, None)
        .await;
    assert_eq!(thread.state, DiffListState::Unavailable, "{thread:?}");
    assert!(thread.files.is_empty());
}

#[tokio::test]
async fn a_started_run_the_host_never_ended_reads_unavailable_after_a_restart() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "one\n"))
        .await;
    // run-2 starts, edits, and the host stops before its end (the store settles it at startup).
    fx.svc
        .before_run(&fx.thread, fx.cwd(), &RunId::new("run-2"))
        .await;
    write(&fx.repo, "b.txt", "two\n");
    let restarted = Fixture {
        svc: CheckpointService::new(&fx.data),
        ..fx
    };
    for asked in [None, Some(RunId::new("run-2"))] {
        let list = restarted
            .svc
            .diff_list(
                &restarted.thread,
                restarted.cwd(),
                &DiffScope::Turn,
                asked.as_ref(),
                false,
                None,
            )
            .await;
        assert_eq!(list.state, DiffListState::Unavailable, "{asked:?} {list:?}");
        assert_eq!(list.run_id, Some(RunId::new("run-2")), "{asked:?} {list:?}");
    }
}

#[tokio::test]
async fn the_latest_run_in_the_log_without_a_turn_reads_unavailable_as_itself() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "one\n"))
        .await;
    // run-2 is in the thread log (run.started) but the host stopped before reserving its turn.
    let run2 = RunId::new("run-2");
    for asked in [None, Some(run2.clone())] {
        let list = fx
            .svc
            .diff_list_with(
                &fx.thread,
                fx.cwd(),
                &DiffScope::Turn,
                asked.as_ref(),
                false,
                None,
                Some(&run2),
                None,
            )
            .await;
        assert_eq!(list.state, DiffListState::Unavailable, "{asked:?} {list:?}");
        assert_eq!(list.run_id, Some(run2.clone()), "{asked:?} {list:?}");
    }
    // An earlier run asked by name still reads as itself.
    let first = fx
        .svc
        .diff_list_with(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&RunId::new("run-1")),
            false,
            None,
            Some(&run2),
            None,
        )
        .await;
    assert_eq!(
        (first.state, first.run_id),
        (DiffListState::Ready, Some(RunId::new("run-1")))
    );
}

#[tokio::test]
async fn a_folder_that_became_a_repository_after_the_first_run_has_no_thread_base() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let data = dir.path().join("data");
    let thread = ThreadId::new("t");
    std::fs::create_dir_all(data.join("threads/t")).unwrap();
    let svc = CheckpointService::new(&data);
    let cwd = repo.to_str().unwrap();
    // Run 1 starts outside git and makes the folder a repository.
    svc.before_run_with(&thread, cwd, &RunId::new("run-1"), PreviousRun::None)
        .await;
    git(&repo, &["init", "-q"]);
    write(&repo, "first-turn.txt", "made by run 1\n");
    svc.after_run(&thread, cwd, &RunId::new("run-1"));
    svc.settled(&thread).await;
    // Run 2 is not the first run: its baseline is turn 1, never turn 0.
    svc.before_run_with(
        &thread,
        cwd,
        &RunId::new("run-2"),
        PreviousRun::Run(RunId::new("run-1")),
    )
    .await;
    write(&repo, "second.txt", "made by run 2\n");
    svc.after_run(&thread, cwd, &RunId::new("run-2"));
    svc.settled(&thread).await;
    let refs = git(
        &repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat/checkpoints",
        ],
    );
    assert!(!refs.contains("/turn/0"), "{refs}");
    let whole = svc
        .diff_list(&thread, cwd, &DiffScope::Thread, None, false, None)
        .await;
    assert_eq!(whole.state, DiffListState::Unavailable, "{whole:?}");
    let turn = svc
        .diff_list(&thread, cwd, &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(turn.run_id, Some(RunId::new("run-2")));
    assert_eq!(paths(&turn), vec![("second.txt".into(), "new".into())]);
}

#[tokio::test]
async fn a_run_the_host_never_ended_on_a_stale_number_is_never_the_next_runs_edits() {
    // A normal baseline budget, and one every baseline overruns (the start is then unknown: never
    // the stopped run's edits; final review r4).
    let short = std::time::Duration::from_millis(1);
    for (collided, budget) in [
        (false, None),
        (true, None),
        (false, Some(short)),
        (true, Some(short)),
    ] {
        let case = format!("collided {collided}, budget {budget:?}");
        let service = |data: &Path| match budget {
            Some(b) => CheckpointService::with_baseline_budget(data, b),
            None => CheckpointService::new(data),
        };
        let fx = Fixture::new();
        fx.run_turn("run-1", |repo| write(repo, "one.txt", "1\n"))
            .await;
        let index_path = fx.data.join("threads/thread-1/checkpoints/index.json");
        let after_one = std::fs::read(&index_path).unwrap();
        fx.run_turn("run-2", |repo| write(repo, "two.txt", "2\n"))
            .await;
        // The file stopped at turn 1; run-2's ref is turn 2.
        std::fs::write(&index_path, &after_one).unwrap();
        let fx = Fixture {
            svc: service(&fx.data),
            ..fx
        };
        fx.svc
            .before_run(&fx.thread, fx.cwd(), &RunId::new("run-3"))
            .await;
        let mut index: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&index_path).unwrap()).unwrap();
        let turns = index["turns"].as_array_mut().unwrap();
        let three = turns
            .iter_mut()
            .find(|t| t["runId"] == "run-3")
            .expect("run-3 reserved");
        if budget.is_none() {
            assert!(three["turn"].as_u64().unwrap() > 2, "{three}");
        }
        if collided {
            // What an older host left: run-3's reservation on run-2's number, run-2 not in the file.
            three["turn"] = 2.into();
            turns.retain(|t| t["runId"] != "run-2");
            std::fs::write(&index_path, serde_json::to_vec(&index).unwrap()).unwrap();
        }
        // run-3 edits and the host stops before its end.
        write(&fx.repo, "three.txt", "3\n");
        let restarted = Fixture {
            svc: service(&fx.data),
            ..fx
        };
        restarted
            .run_turn("run-4", |repo| write(repo, "four.txt", "4\n"))
            .await;
        let four = restarted.list(DiffScope::Turn).await;
        assert_eq!(four.run_id, Some(RunId::new("run-4")), "{case}");
        if budget.is_none() {
            assert_eq!(four.state, DiffListState::Ready, "{case} {four:?}");
            assert_eq!(
                paths(&four),
                vec![("four.txt".into(), "new".into())],
                "{case}"
            );
        } else {
            // No baseline: run-4 started from a folder no checkpoint holds (after run-3's edits).
            assert_eq!(four.state, DiffListState::Unavailable, "{case} {four:?}");
            assert!(four.files.is_empty(), "{case} {four:?}");
        }
        for (run, state) in [
            ("run-2", DiffListState::Ready),
            ("run-3", DiffListState::Unavailable),
        ] {
            let list = restarted
                .svc
                .diff_list(
                    &restarted.thread,
                    restarted.cwd(),
                    &DiffScope::Turn,
                    Some(&RunId::new(run)),
                    false,
                    None,
                )
                .await;
            assert_eq!(list.state, state, "{case} {run} {list:?}");
            assert_eq!(list.run_id, Some(RunId::new(run)), "{case} {run}");
        }
    }
}

#[tokio::test]
async fn a_run_the_index_lost_is_never_the_next_runs_edits() {
    let short = std::time::Duration::from_millis(1);
    for (rollback, budget) in [
        (false, None),
        (true, None),
        (false, Some(short)),
        (true, Some(short)),
    ] {
        let case = format!("rollback {rollback}, budget {budget:?}");
        let fx = Fixture::new();
        fx.run_turn("run-1", |repo| write(repo, "one.txt", "1\n"))
            .await;
        fx.run_turn("run-2", |repo| write(repo, "two.txt", "2\n"))
            .await;
        let index_path = fx.data.join("threads/thread-1/checkpoints/index.json");
        let after_two = std::fs::read(&index_path).unwrap();
        // run-3 starts, edits, and the host stops; its reservation is then lost with the index.
        fx.svc
            .before_run(&fx.thread, fx.cwd(), &RunId::new("run-3"))
            .await;
        write(&fx.repo, "three.txt", "3\n");
        if rollback {
            std::fs::write(&index_path, &after_two).unwrap();
        } else {
            std::fs::remove_file(&index_path).unwrap();
        }
        let restarted = Fixture {
            svc: match budget {
                Some(b) => CheckpointService::with_baseline_budget(&fx.data, b),
                None => CheckpointService::new(&fx.data),
            },
            ..fx
        };
        restarted
            .run_turn("run-4", |repo| write(repo, "four.txt", "4\n"))
            .await;
        let four = restarted.list(DiffScope::Turn).await;
        assert_eq!(four.run_id, Some(RunId::new("run-4")), "{case}");
        if budget.is_none() {
            assert_eq!(four.state, DiffListState::Ready, "{case} {four:?}");
            assert_eq!(
                paths(&four),
                vec![("four.txt".into(), "new".into())],
                "{case}"
            );
        } else {
            assert_eq!(four.state, DiffListState::Unavailable, "{case} {four:?}");
            assert!(four.files.is_empty(), "{case} {four:?}");
        }
        // The start is in run-4's checkpoint too: losing the index again changes nothing.
        std::fs::remove_file(&index_path).unwrap();
        let again = Fixture {
            svc: CheckpointService::new(&restarted.data),
            ..restarted
        };
        let four_again = again.list(DiffScope::Turn).await;
        assert_eq!(
            (four_again.state.clone(), paths(&four_again)),
            (four.state.clone(), paths(&four)),
            "{case} {four_again:?}"
        );
    }
}

#[tokio::test]
async fn a_run_started_while_the_folder_read_as_no_repository_is_never_the_next_runs_edits() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "one.txt", "1\n"))
        .await;
    fx.run_turn("run-2", |repo| write(repo, "two.txt", "2\n"))
        .await;
    let away = fx.repo.with_file_name("git-away");
    std::fs::rename(fx.repo.join(".git"), &away).unwrap();
    fx.svc
        .before_run(&fx.thread, fx.cwd(), &RunId::new("run-3"))
        .await;
    std::fs::rename(&away, fx.repo.join(".git")).unwrap();
    write(&fx.repo, "three.txt", "3\n");
    fx.svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-3"));
    fx.settle().await;
    fx.run_turn("run-4", |repo| write(repo, "four.txt", "4\n"))
        .await;
    let four = fx.list(DiffScope::Turn).await;
    assert_eq!(four.state, DiffListState::Ready, "{four:?}");
    assert_eq!(four.run_id, Some(RunId::new("run-4")));
    assert_eq!(paths(&four), vec![("four.txt".into(), "new".into())]);
}

#[tokio::test]
async fn after_repeated_baseline_timeouts_a_run_still_starts_from_the_previous_runs_checkpoint() {
    let fx = Fixture::new();
    let svc =
        CheckpointService::with_baseline_budget(&fx.data, std::time::Duration::from_millis(200));
    // Two baseline timeouts in a row on this folder (another capture holds it).
    let held = svc.lock_for(&fx.repo).await.lock_owned().await;
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("t1"))
        .await;
    svc.before_run(&fx.thread, fx.cwd(), &RunId::new("t2"))
        .await;
    drop(held);
    // The runs that follow must find their start: the long test budget, also on a loaded machine.
    svc.set_baseline_budget(super::INITIAL_BASELINE_BUDGET);
    let fx = Fixture { svc, ..fx };
    for (run, file) in [
        ("run-3", "three.txt"),
        ("run-4", "four.txt"),
        ("run-5", "five.txt"),
    ] {
        fx.run_turn(run, |repo| write(repo, file, "x\n")).await;
    }
    // run-3 started with no baseline (skipped): unavailable. run-4 and run-5 start from the run
    // before them, and the seal of run-3 ended the timeout streak.
    for (run, file) in [("run-4", "four.txt"), ("run-5", "five.txt")] {
        let list = fx
            .svc
            .diff_list(
                &fx.thread,
                fx.cwd(),
                &DiffScope::Turn,
                Some(&RunId::new(run)),
                false,
                None,
            )
            .await;
        assert_eq!(list.state, DiffListState::Ready, "{run} {list:?}");
        assert_eq!(list.run_id, Some(RunId::new(run)));
        assert_eq!(paths(&list), vec![(file.into(), "new".into())], "{run}");
    }
    assert!(
        fx.svc
            .baseline_timeouts
            .lock()
            .unwrap()
            .get(&fx.repo)
            .is_none()
    );
}

async fn branch_list(fx: &Fixture, base: Option<&str>) -> DiffList {
    fx.svc
        .diff_list_with(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Branch,
            None,
            false,
            None,
            None,
            base,
        )
        .await
}

#[tokio::test]
async fn branch_scope_lists_the_branch_since_its_base_with_working_tree_changes() {
    let fx = Fixture::new();
    git(&fx.repo, &["switch", "-q", "-c", "feature"]);
    write(&fx.repo, "a.txt", "one\ntwo\nthree\nfour\n");
    git(&fx.repo, &["commit", "-q", "-am", "feature work"]);
    write(&fx.repo, "b.txt", "bee\nmore\n");
    write(&fx.repo, "new.txt", "untracked\n");
    let list = branch_list(&fx, None).await;
    assert_eq!(list.state, DiffListState::Ready, "{list:?}");
    assert_eq!(list.base_ref.as_deref(), Some("main"));
    assert_eq!(list.head_ref.as_deref(), Some("feature"));
    assert_eq!(
        paths(&list),
        vec![
            ("a.txt".into(), "change".into()),
            ("b.txt".into(), "change".into()),
            ("new.txt".into(), "new".into()),
        ]
    );
    // The listed range serves its patches.
    let patch = fx
        .svc
        .patch(
            &fx.thread,
            fx.cwd(),
            list.from.as_deref().unwrap(),
            list.to.as_deref().unwrap(),
            &["a.txt".to_owned()],
            false,
        )
        .await
        .unwrap();
    assert!(patch.patch.contains("+four"), "{}", patch.patch);
    // An explicit base reads the same.
    let explicit = branch_list(&fx, Some("main")).await;
    assert_eq!(explicit.base_ref.as_deref(), Some("main"));
    assert_eq!(paths(&explicit), paths(&list));
}

#[tokio::test]
async fn branch_scope_prefers_the_remote_default_branch() {
    let fx = Fixture::new();
    let main = git(&fx.repo, &["rev-parse", "HEAD"]).trim().to_owned();
    git(
        &fx.repo,
        &[
            "remote",
            "add",
            "origin",
            "https://example.invalid/repo.git",
        ],
    );
    git(&fx.repo, &["update-ref", "refs/remotes/origin/main", &main]);
    git(
        &fx.repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    git(&fx.repo, &["switch", "-q", "-c", "topic"]);
    write(&fx.repo, "c.txt", "topic\n");
    git(&fx.repo, &["add", "c.txt"]);
    git(&fx.repo, &["commit", "-q", "-m", "topic"]);
    let list = branch_list(&fx, None).await;
    assert_eq!(list.state, DiffListState::Ready, "{list:?}");
    assert_eq!(list.base_ref.as_deref(), Some("origin/main"));
    assert_eq!(paths(&list), vec![("c.txt".into(), "new".into())]);
}

#[tokio::test]
async fn branch_scope_without_a_base_compares_with_head_and_refuses_a_bad_base() {
    let fx = Fixture::new();
    // On main with no remote and no other branch: no base, so HEAD (v1).
    write(&fx.repo, "b.txt", "bee\nedited\n");
    let list = branch_list(&fx, None).await;
    assert_eq!(list.state, DiffListState::Ready, "{list:?}");
    assert_eq!(list.base_ref, None);
    assert_eq!(list.head_ref.as_deref(), Some("main"));
    assert_eq!(paths(&list), vec![("b.txt".into(), "change".into())]);
    // A base with no common commit, and one that would read as an option.
    let none = branch_list(&fx, Some("no-such-branch")).await;
    assert_eq!(none.state, DiffListState::Unavailable, "{none:?}");
    assert_eq!(
        none.message.as_deref(),
        Some("Could not find a common commit between 'no-such-branch' and HEAD.")
    );
    let option = branch_list(&fx, Some("--output=/tmp/x")).await;
    assert_eq!(option.state, DiffListState::Unavailable, "{option:?}");
    assert!(option.files.is_empty());
}

#[tokio::test]
async fn branch_scope_finds_the_base_when_a_tag_shares_the_branch_name() {
    let fx = Fixture::new();
    git(&fx.repo, &["switch", "-q", "-c", "v1.2"]);
    write(&fx.repo, "c.txt", "release\n");
    git(&fx.repo, &["add", "c.txt"]);
    git(&fx.repo, &["commit", "-q", "-m", "release"]);
    // A tag with the branch's name: "symbolic-ref --short" would print heads/v1.2.
    git(&fx.repo, &["tag", "v1.2"]);
    let list = branch_list(&fx, None).await;
    assert_eq!(list.state, DiffListState::Ready, "{list:?}");
    assert_eq!(list.head_ref.as_deref(), Some("v1.2"));
    assert_eq!(list.base_ref.as_deref(), Some("main"));
    assert_eq!(paths(&list), vec![("c.txt".into(), "new".into())]);
}

#[tokio::test]
async fn restore_refuses_a_folder_that_is_not_the_threads_worktree_and_deletes_nothing() {
    let fx = Fixture::new();
    let subdir = fx.repo.join("packages/app");
    std::fs::create_dir_all(&subdir).unwrap();
    fx.run_turn("run-1", |repo| {
        write(repo, "a.txt", "turn1\n");
        write(repo, "packages/app/pkg.txt", "pkg-turn1\n");
    })
    .await;
    write(&fx.repo, "a.txt", "owner-edit\n");
    write(&fx.repo, "packages/app/pkg.txt", "pkg-owner-edit\n");
    write(&fx.repo, "untracked-owner.txt", "keep me\n");

    let other = tempfile::tempdir().unwrap();
    let wt = other.path().to_string_lossy().into_owned();

    // 1) Completely different directory must be refused and delete nothing.
    let refused = fx
        .svc
        .restore_checkpoint_checked(&fx.thread, fx.cwd(), &wt, 1, || Ok(()))
        .await;
    match refused {
        Err(RestoreCheckpointError::Unsupported(msg)) => {
            assert!(
                msg.contains("Rewinding the conversation still works"),
                "{msg}"
            );
        }
        other => panic!("expected Unsupported refusal, got {other:?}"),
    }
    let undo = fx
        .svc
        .undo_restore_checked(&fx.thread, fx.cwd(), &wt, || Ok(()))
        .await;
    assert!(
        matches!(undo, Err(RestoreCheckpointError::Unsupported(_))),
        "{undo:?}"
    );

    // 2) Sibling prefix trap (`/tmp/.../wt-other` vs `/tmp/.../wt`) must be refused
    //    (component-wise Path::starts_with, never string prefix matching).
    let prefix_root = tempfile::tempdir().unwrap();
    let wt_dir = prefix_root.path().join("wt");
    let wt_sibling = prefix_root.path().join("wt-other");
    std::fs::create_dir_all(&wt_dir).unwrap();
    std::fs::create_dir_all(&wt_sibling).unwrap();
    let prefix_refused = super::restore::validate_restore_directory(&wt_sibling, &wt_dir);
    assert!(
        matches!(prefix_refused, Err(RestoreCheckpointError::Unsupported(_))),
        "sibling prefix must be refused: {prefix_refused:?}"
    );

    // 3) Missing / cleaned-up worktree directory must be refused with conversation-rewind guidance.
    let missing_wt = other.path().join("cleaned-up-wt");
    let missing_refused = fx
        .svc
        .restore_checkpoint_checked(
            &fx.thread,
            fx.cwd(),
            &missing_wt.to_string_lossy(),
            1,
            || Ok(()),
        )
        .await;
    match missing_refused {
        Err(RestoreCheckpointError::Unsupported(msg)) => {
            assert!(
                msg.contains("Rewinding the conversation still works"),
                "{msg}"
            );
        }
        other => panic!("expected Unsupported for missing worktree, got {other:?}"),
    }

    // 4) Lowest-level restore_worktree_to_commit itself enforces the boundary before git restore/clean.
    let commit = capture::resolve_commit(&fx.repo, &checkpoint_ref(fx.thread.as_str(), 1))
        .await
        .unwrap()
        .unwrap();
    let direct_refused =
        super::restore::restore_worktree_to_commit(&fx.repo, other.path(), &commit).await;
    assert!(
        matches!(direct_refused, Err(RestoreCheckpointError::Unsupported(_))),
        "lowest-level restore must refuse outside expected root: {direct_refused:?}"
    );
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "owner-edit\n"
    );
    assert!(
        fx.repo.join("untracked-owner.txt").exists(),
        "restore must not delete untracked files when refused"
    );

    // 5) A subfolder inside the worktree (e.g. a package directory) is allowed.
    let own = fx.cwd().to_owned();
    let subdir_str = subdir.to_string_lossy().into_owned();
    fx.svc
        .restore_checkpoint_checked(&fx.thread, &subdir_str, &own, 1, || Ok(()))
        .await
        .expect("restore in a subfolder of the thread's worktree must succeed");
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("packages/app/pkg.txt")).unwrap(),
        "pkg-turn1\n"
    );

    // 6) The thread's own worktree root still restores completely.
    fx.svc
        .restore_checkpoint_checked(&fx.thread, fx.cwd(), &own, 1, || Ok(()))
        .await
        .expect("restore in the thread's own worktree");
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "turn1\n"
    );
    assert!(
        !fx.repo.join("untracked-owner.txt").exists(),
        "valid restore in own worktree cleans post-turn untracked files"
    );
}

#[tokio::test]
async fn restore_checkpoint_reverts_files_saves_undo_and_supports_undo_of_undo() {
    let fx = Fixture::new();
    // Turn 1: modify a.txt, delete b.txt, create new1.txt.
    fx.run_turn("run-1", |repo| {
        write(repo, "a.txt", "turn1\n");
        std::fs::remove_file(repo.join("b.txt")).unwrap();
        write(repo, "new1.txt", "created-in-turn1\n");
    })
    .await;
    // Turn 2: modify a.txt again, create untracked2.txt.
    fx.run_turn("run-2", |repo| {
        write(repo, "a.txt", "turn2\n");
        write(repo, "untracked2.txt", "created-in-turn2\n");
    })
    .await;
    // Also make an extra uncommitted edit after turn 2.
    write(&fx.repo, "extra.txt", "post-turn2\n");

    // Issue a range before revert to verify revert invalidates issued ranges.
    let before_list = fx.list(DiffScope::Turn).await;
    let (old_from, old_to) = (
        before_list.from.clone().unwrap(),
        before_list.to.clone().unwrap(),
    );

    // 1. Revert to turn 1: a.txt -> turn1, b.txt still deleted, new1.txt present, untracked2/extra removed.
    let restored1 = fx
        .svc
        .restore_checkpoint(&fx.thread, fx.cwd(), 1)
        .await
        .expect("restore turn 1");
    assert!(restored1.undo_available);
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "turn1\n"
    );
    assert!(!fx.repo.join("b.txt").exists());
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("new1.txt")).unwrap(),
        "created-in-turn1\n"
    );
    assert!(!fx.repo.join("untracked2.txt").exists());
    assert!(!fx.repo.join("extra.txt").exists());

    // Issued range from before revert was invalidated.
    assert!(
        fx.svc
            .patch(
                &fx.thread,
                fx.cwd(),
                &old_from,
                &old_to,
                &["a.txt".to_owned()],
                false,
            )
            .await
            .is_err()
    );

    // Undo ref must NOT pollute rebuild_index (only /turn/<n> refs belong to the index).
    let rebuilt = rebuild_index(&fx.thread, &fx.repo).await;
    assert_eq!(
        rebuilt.turns.iter().map(|t| t.turn).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );

    // 2. Undo restore brings back the exact pre-revert state (including post-turn2 extra.txt).
    let undone = fx
        .svc
        .undo_restore(&fx.thread, fx.cwd())
        .await
        .expect("undo restore");
    assert!(undone.undo_available);
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "turn2\n"
    );
    assert!(!fx.repo.join("b.txt").exists());
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("untracked2.txt")).unwrap(),
        "created-in-turn2\n"
    );
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("extra.txt")).unwrap(),
        "post-turn2\n"
    );

    // 3. Undo-of-undo returns cleanly to turn 1 state!
    let redone = fx
        .svc
        .undo_restore(&fx.thread, fx.cwd())
        .await
        .expect("undo of undo");
    assert!(redone.undo_available);
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "turn1\n"
    );
    assert!(!fx.repo.join("extra.txt").exists());

    // 4. Revert to turn 0 restores the initial repository state (including deleted b.txt).
    let restored0 = fx
        .svc
        .restore_checkpoint(&fx.thread, fx.cwd(), 0)
        .await
        .expect("restore turn 0");
    assert!(restored0.undo_available);
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("b.txt")).unwrap(),
        "bee\n"
    );
    assert!(!fx.repo.join("new1.txt").exists());
}

#[tokio::test]
async fn active_running_turn_serves_live_diff_and_patch_once_files_change() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    let active = RunId::new("run-2");
    fx.svc.before_run(&fx.thread, fx.cwd(), &active).await;

    // Before run-2 modifies anything on disk, Turn scope stays WaitingForCheckpoint.
    let before_edits = fx
        .svc
        .diff_list(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            None,
            false,
            Some(&active),
        )
        .await;
    assert_eq!(before_edits.state, DiffListState::WaitingForCheckpoint);
    assert_eq!(before_edits.run_id, Some(active.clone()));

    // Once run-2 edits files on disk mid-turn, Turn scope serves Ready with live files & patch!
    write(&fx.repo, "b.txt", "mid-turn-edit\n");
    write(&fx.repo, "live.txt", "brand-new\n");
    for asked in [None, Some(&active)] {
        let live = fx
            .svc
            .diff_list(
                &fx.thread,
                fx.cwd(),
                &DiffScope::Turn,
                asked,
                false,
                Some(&active),
            )
            .await;
        assert_eq!(live.state, DiffListState::Ready, "{live:?}");
        assert_eq!(live.run_id, Some(active.clone()));
        assert_eq!(live.turn, Some(2));
        assert_eq!(
            paths(&live),
            vec![
                ("b.txt".into(), "change".into()),
                ("live.txt".into(), "new".into()),
            ]
        );
        let patch = fx
            .svc
            .patch(
                &fx.thread,
                fx.cwd(),
                live.from.as_deref().unwrap(),
                live.to.as_deref().unwrap(),
                &["live.txt".to_owned()],
                false,
            )
            .await
            .expect("live mid-turn vcs_patch must be issued and readable");
        assert!(patch.patch.contains("+brand-new"), "{}", patch.patch);
    }
}

#[tokio::test]
async fn revert_rescue_ref_created_survives_new_turn_and_prunes_after_30_days() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    fx.run_turn("run-2", |repo| write(repo, "a.txt", "turn2\n"))
        .await;
    write(&fx.repo, "pre-revert.txt", "keep-safe\n");

    // 1. Revert to turn 1 creates both undo_ref and a rescue ref pointing to the safety commit.
    fx.svc
        .restore_checkpoint(&fx.thread, fx.cwd(), 1)
        .await
        .expect("restore turn 1");
    let undo_commit = capture::resolve_commit(&fx.repo, &undo_ref(fx.thread.as_str()))
        .await
        .unwrap()
        .expect("undo ref exists");
    assert!(
        restore::has_rescue_ref_for_commit(&fx.repo, &undo_commit).await,
        "revert must create a refs/goat/revert-rescue/<ts> ref for the safety commit"
    );

    // 2. Starting a new turn deletes active undo_ref while keeping the rescue ref intact.
    fx.run_turn("run-3", |repo| write(repo, "a.txt", "turn3\n"))
        .await;
    assert!(!fx.svc.has_undo(&fx.thread, fx.cwd()).await);
    assert!(
        restore::has_rescue_ref_for_commit(&fx.repo, &undo_commit).await,
        "rescue ref must survive before_run_with even after undo_ref is deleted"
    );

    // 3. If an undo ref exists whose commit has no rescue ref yet, before_run_with archives it
    //    into refs/goat/revert-rescue/<ts> before deleting undo_ref.
    let head = capture::resolve_head(&fx.repo).await.unwrap().unwrap();
    restore::update_undo_ref(&fx.repo, &undo_ref(fx.thread.as_str()), &head)
        .await
        .unwrap();
    assert!(!restore::has_rescue_ref_for_commit(&fx.repo, &head).await);
    fx.svc
        .before_run(&fx.thread, fx.cwd(), &RunId::new("run-4"))
        .await;
    assert!(!fx.svc.has_undo(&fx.thread, fx.cwd()).await);
    assert!(
        restore::has_rescue_ref_for_commit(&fx.repo, &head).await,
        "before_run_with must archive unrescued undo commit before deleting undo_ref"
    );

    // 4. Same-millisecond collision writes <ts>-1 instead of failing or overwriting.
    let fixed_ms = 1_750_000_000_000u64;
    let first = restore::write_rescue_ref(&fx.repo, &undo_commit, fixed_ms)
        .await
        .expect("first rescue ref");
    let second = restore::write_rescue_ref(&fx.repo, &head, fixed_ms)
        .await
        .expect("second same-ms rescue ref");
    assert_eq!(
        first,
        format!("{}1750000000000", restore::RESCUE_REF_PREFIX)
    );
    assert_eq!(
        second,
        format!("{}1750000000000-1", restore::RESCUE_REF_PREFIX)
    );

    // 5. prune_expired_rescue_refs removes refs > 30 days old (ms or secs) and preserves
    //    refs <= 30 days old as well as unparseable refs.
    let now_ms = 1_800_000_000_000u64;
    let expired_ms = now_ms - restore::RESCUE_RETENTION_MS - 1_000;
    let expired_secs = (now_ms - restore::RESCUE_RETENTION_MS - 60_000) / 1_000;
    let boundary_ms = now_ms - restore::RESCUE_RETENTION_MS;
    let fresh_ms = now_ms - 60_000;
    let unparseable = format!("{}keep-manual-note", restore::RESCUE_REF_PREFIX);
    let r_expired_ms = restore::write_rescue_ref(&fx.repo, &head, expired_ms)
        .await
        .unwrap();
    let r_expired_secs = restore::write_rescue_ref(&fx.repo, &head, expired_secs)
        .await
        .unwrap();
    let r_boundary = restore::write_rescue_ref(&fx.repo, &head, boundary_ms)
        .await
        .unwrap();
    let r_fresh = restore::write_rescue_ref(&fx.repo, &head, fresh_ms)
        .await
        .unwrap();
    git(&fx.repo, &["update-ref", &unparseable, &head]);

    let pruned = restore::prune_expired_rescue_refs(&fx.repo, now_ms).await;
    assert!(
        pruned >= 2,
        "expected at least 2 expired refs pruned, got {pruned}"
    );
    assert!(
        capture::resolve_commit(&fx.repo, &r_expired_ms)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        capture::resolve_commit(&fx.repo, &r_expired_secs)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        capture::resolve_commit(&fx.repo, &r_boundary)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        capture::resolve_commit(&fx.repo, &r_fresh)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        capture::resolve_commit(&fx.repo, &unparseable)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn restore_safety_detects_external_and_shared_folder_edits_without_false_positives() {
    let fx = Fixture::new();

    // Turn 1 edits tracked a.txt and creates an untracked file captured in the checkpoint.
    fx.run_turn("run-1", |repo| {
        write(repo, "a.txt", "turn1-a\n");
        write(repo, "captured-untracked.txt", "part-of-turn1\n");
    })
    .await;

    // 1. Clean against latest checkpoint: untracked file already in checkpoint -> 0 edits.
    let clean = fx
        .svc
        .restore_safety(&fx.thread, fx.cwd())
        .await
        .expect("clean restore safety");
    assert_eq!(clean.external_edit_count, 0);
    assert!(clean.external_edit_paths.is_empty());
    assert!(!clean.truncated);

    let turn_list = fx.list(DiffScope::Turn).await;
    assert_eq!(turn_list.restore_safety, Some(clean));

    // 2. External tracked modification + external untracked files -> exact count & sorted paths.
    write(&fx.repo, "a.txt", "external-a\n");
    write(&fx.repo, "z-extra.txt", "new-z\n");
    write(&fx.repo, "m-extra.txt", "new-m\n");
    let dirty = fx
        .svc
        .restore_safety(&fx.thread, fx.cwd())
        .await
        .expect("dirty restore safety");
    assert_eq!(dirty.external_edit_count, 3);
    assert_eq!(
        dirty.external_edit_paths,
        vec![
            "a.txt".to_owned(),
            "m-extra.txt".to_owned(),
            "z-extra.txt".to_owned(),
        ]
    );
    assert!(!dirty.truncated);

    // 3. Shared-folder edit by another thread is detected by the original thread.
    let other_thread = ThreadId::new("thread-b");
    std::fs::create_dir_all(fx.data.join("threads").join(other_thread.as_str())).unwrap();
    fx.svc
        .before_run(&other_thread, fx.cwd(), &RunId::new("other-1"))
        .await;
    write(&fx.repo, "shared-from-other.txt", "other-thread\n");
    fx.svc
        .after_run(&other_thread, fx.cwd(), &RunId::new("other-1"));
    fx.svc.settled(&other_thread).await;

    let shared_dirty = fx
        .svc
        .restore_safety(&fx.thread, fx.cwd())
        .await
        .expect("shared folder dirty safety");
    assert_eq!(shared_dirty.external_edit_count, 4);
    assert!(
        shared_dirty
            .external_edit_paths
            .contains(&"shared-from-other.txt".to_owned())
    );

    // 4. Immediately after restoring thread A to turn 1, post-restore baseline -> 0 external edits.
    fx.svc
        .restore_checkpoint(&fx.thread, fx.cwd(), 1)
        .await
        .expect("restore to turn 1");
    let after_restore = fx
        .svc
        .restore_safety(&fx.thread, fx.cwd())
        .await
        .expect("post-restore safety");
    assert_eq!(after_restore.external_edit_count, 0);
    assert!(after_restore.external_edit_paths.is_empty());
    assert!(!after_restore.truncated);

    // 5. Paths are capped at 50 with truncated=true when more than 50 files are externally edited.
    for i in 0..55 {
        write(&fx.repo, &format!("bulk-{i:02}.txt"), "bulk\n");
    }
    let capped = fx
        .svc
        .restore_safety(&fx.thread, fx.cwd())
        .await
        .expect("capped restore safety");
    assert_eq!(capped.external_edit_count, 55);
    assert_eq!(capped.external_edit_paths.len(), 50);
    assert!(capped.truncated);
}

#[tokio::test]
async fn diff_list_has_undo_is_durable_across_service_reload_and_clears_on_new_turn() {
    let fx = Fixture::new();

    // Non-repository folder leaves has_undo and restore_safety as None.
    let plain = tempfile::tempdir().unwrap();
    let plain_list = fx
        .svc
        .diff_list(
            &fx.thread,
            plain.path().to_str().unwrap(),
            &DiffScope::Turn,
            None,
            false,
            None,
        )
        .await;
    assert_eq!(plain_list.state, DiffListState::NotRepository);
    assert_eq!(plain_list.has_undo, None);
    assert_eq!(plain_list.restore_safety, None);

    // Initially false in a git repository.
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    let initial = fx.list(DiffScope::Turn).await;
    assert_eq!(initial.has_undo, Some(false));

    // After revert, has_undo is true.
    fx.svc
        .restore_checkpoint(&fx.thread, fx.cwd(), 0)
        .await
        .expect("revert to turn 0");
    let after_revert = fx.list(DiffScope::Turn).await;
    assert_eq!(after_revert.has_undo, Some(true));

    // Fresh CheckpointService (simulating host/UI reload) still reports has_undo == Some(true).
    let reloaded = CheckpointService::new(&fx.data);
    let after_reload = reloaded
        .diff_list(&fx.thread, fx.cwd(), &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(after_reload.has_undo, Some(true));

    // Starting a new turn clears has_undo back to Some(false).
    fx.run_turn("run-2", |repo| write(repo, "a.txt", "turn2\n"))
        .await;
    let after_new_turn = fx.list(DiffScope::Turn).await;
    assert_eq!(after_new_turn.has_undo, Some(false));
}

#[tokio::test]
async fn live_vcs_diff_coalesces_concurrent_requests_under_folder_lock() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    let active = RunId::new("run-2");
    fx.svc.before_run(&fx.thread, fx.cwd(), &active).await;
    write(&fx.repo, "b.txt", "live-concurrent-edit\n");

    // Hold the folder lock so the leader waits on lock_for(cwd) while 3 peer callers coalesce.
    let folder_lock = fx.svc.lock_for(&fx.repo).await;
    let held_guard = folder_lock.lock().await;

    let mut handles = Vec::new();
    for _ in 0..4 {
        let svc = fx.svc.clone();
        let thread = fx.thread.clone();
        let cwd = fx.cwd().to_owned();
        let active = active.clone();
        handles.push(tokio::spawn(async move {
            svc.diff_list_with(
                &thread,
                &cwd,
                &DiffScope::Turn,
                None,
                false,
                Some(&active),
                Some(&active),
                None,
            )
            .await
        }));
    }

    // Wait until 1 leader is registered in live_inflight and all 3 other callers joined as waiters.
    for _ in 0..200 {
        let inflight = fx
            .svc
            .live_inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        let waiters = fx
            .svc
            .live_waiter_count
            .load(std::sync::atomic::Ordering::SeqCst);
        if inflight == 1 && waiters == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        fx.svc
            .live_inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len(),
        1
    );
    assert_eq!(
        fx.svc
            .live_waiter_count
            .load(std::sync::atomic::Ordering::SeqCst),
        3
    );
    assert_eq!(
        fx.svc
            .live_capture_count
            .load(std::sync::atomic::Ordering::SeqCst),
        0,
        "leader must wait for lock_for(cwd) before capturing"
    );

    // Release the folder lock: a single capture runs and satisfies all 4 concurrent callers.
    drop(held_guard);

    let mut commits = Vec::new();
    for handle in handles {
        let list = handle.await.expect("live diff task");
        assert_eq!(list.state, DiffListState::Ready, "{list:?}");
        assert_eq!(paths(&list), vec![("b.txt".into(), "change".into())]);
        assert!(list.restore_safety.is_none());
        commits.push(list.to.expect("live to commit"));
    }
    assert!(
        commits.windows(2).all(|w| w[0] == w[1]),
        "all 4 coalesced callers must observe the same snapshot commit: {commits:?}"
    );
    assert_eq!(
        fx.svc
            .live_capture_count
            .load(std::sync::atomic::Ordering::SeqCst),
        1,
        "4 concurrent live vcs_diff calls must coalesce onto a single capture"
    );
    assert!(
        fx.svc
            .live_inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty(),
        "live_inflight entry must be removed after completion"
    );
}

#[tokio::test]
async fn restore_safety_persists_restored_baseline_across_host_restart() {
    let fx = Fixture::new();

    // Turn 1 edits a.txt and adds an untracked file captured in Turn 1.
    fx.run_turn("run-1", |repo| {
        write(repo, "a.txt", "turn1-a\n");
        write(repo, "t1-untracked.txt", "keep-in-turn1\n");
    })
    .await;

    // Turn 2 modifies b.txt and creates a Turn-2-only file.
    fx.run_turn("run-2", |repo| {
        write(repo, "b.txt", "turn2-b\n");
        write(repo, "t2-only.txt", "turn2-only\n");
    })
    .await;

    // Restore Turn 1 (persists refs/goat/checkpoints/<id>/restored).
    fx.svc
        .restore_checkpoint(&fx.thread, fx.cwd(), 1)
        .await
        .expect("restore to turn 1");

    // /restored ref must never pollute rebuild_index.
    let rebuilt = rebuild_index(&fx.thread, &fx.repo).await;
    assert_eq!(
        rebuilt.turns.iter().map(|t| t.turn).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );

    // Simulate host restart with a brand-new CheckpointService (empty in-memory last_restored).
    let reloaded = CheckpointService::new(&fx.data);
    let clean = reloaded
        .restore_safety(&fx.thread, fx.cwd())
        .await
        .expect("post-restart restore safety");
    assert_eq!(clean.external_edit_count, 0);
    assert!(clean.external_edit_paths.is_empty());
    assert!(!clean.truncated);

    // Externally editing one file is reported accurately against the persisted Turn 1 baseline.
    write(&fx.repo, "a.txt", "external-after-restart\n");
    let dirty = reloaded
        .restore_safety(&fx.thread, fx.cwd())
        .await
        .expect("external edit after restart");
    assert_eq!(dirty.external_edit_count, 1);
    assert_eq!(dirty.external_edit_paths, vec!["a.txt".to_owned()]);
    assert!(!dirty.truncated);

    // Deleting an untracked file that was captured in Turn 1 is also detected.
    std::fs::remove_file(fx.repo.join("t1-untracked.txt")).unwrap();
    let deleted_untracked = reloaded
        .restore_safety(&fx.thread, fx.cwd())
        .await
        .expect("deleted baseline untracked file");
    assert_eq!(deleted_untracked.external_edit_count, 2);
    assert_eq!(
        deleted_untracked.external_edit_paths,
        vec!["a.txt".to_owned(), "t1-untracked.txt".to_owned()]
    );

    // Starting a new turn clears the persisted restored baseline ref.
    reloaded
        .before_run(&fx.thread, fx.cwd(), &RunId::new("run-3"))
        .await;
    assert!(
        capture::resolve_commit(&fx.repo, &restored_ref(fx.thread.as_str()))
            .await
            .unwrap()
            .is_none(),
        "before_run must delete the persisted restored baseline ref"
    );
}

#[tokio::test]
async fn diff_list_bounds_restore_safety_by_baseline_budget() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    fx.svc
        .set_baseline_budget(std::time::Duration::from_millis(100));

    // Hold lock_for(cwd) so restore_safety cannot acquire it within the short budget.
    let held = fx.svc.lock_for(&fx.repo).await.lock_owned().await;
    let started = std::time::Instant::now();
    let list = fx.list(DiffScope::Turn).await;
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "vcs_diff must not stall past baseline_budget when folder lock is held"
    );
    assert_eq!(list.state, DiffListState::Ready);
    assert_eq!(list.restore_safety, None);
    drop(held);
}

#[tokio::test]
async fn file_contents_serves_change_new_deleted_and_renames_from_issued_commits() {
    let fx = Fixture::new();
    let long_old: String = (1..=40).map(|i| format!("line-{i}\n")).collect();
    write(&fx.repo, "change.txt", &long_old);
    write(&fx.repo, "delete.txt", "gone-old\n");
    write(&fx.repo, "rename_pure_old.txt", "pure-1\npure-2\n");
    write(
        &fx.repo,
        "rename_chg_old.txt",
        "chg-1\nchg-2\nchg-3\nchg-4\n",
    );
    git(&fx.repo, &["add", "-A"]);
    git(&fx.repo, &["commit", "-q", "-m", "fixture-base"]);

    let long_new = long_old.replace("line-30\n", "line-30-edited\n");
    write(&fx.repo, "change.txt", &long_new);
    write(&fx.repo, "added.txt", "brand-new\n");
    std::fs::remove_file(fx.repo.join("delete.txt")).unwrap();
    std::fs::rename(
        fx.repo.join("rename_pure_old.txt"),
        fx.repo.join("rename_pure_new.txt"),
    )
    .unwrap();
    std::fs::remove_file(fx.repo.join("rename_chg_old.txt")).unwrap();
    write(
        &fx.repo,
        "rename_chg_new.txt",
        "chg-1\nchg-2-mod\nchg-3\nchg-4\n",
    );

    let list = fx.list(DiffScope::Uncommitted).await;
    assert_eq!(list.state, DiffListState::Ready);
    let from = list.from.as_deref().expect("from oid");
    let to = list.to.as_deref().expect("to oid");

    // Mutate disk after vcs_diff; snapshot reads must still match the issued (from, to) commits.
    write(&fx.repo, "change.txt", "mutated-after-vcs-diff\n");

    let changed = fx
        .svc
        .file_contents(
            &fx.thread,
            fx.cwd(),
            from,
            to,
            "change.txt",
            "change.txt",
            DiffFileChangeType::Change,
        )
        .await
        .expect("change contents");
    assert_eq!(changed.old_contents, long_old);
    assert_eq!(changed.new_contents, long_new);

    let added = fx
        .svc
        .file_contents(
            &fx.thread,
            fx.cwd(),
            from,
            to,
            "added.txt",
            "added.txt",
            DiffFileChangeType::New,
        )
        .await
        .expect("new contents");
    assert_eq!(added.old_contents, "");
    assert_eq!(added.new_contents, "brand-new\n");

    let deleted = fx
        .svc
        .file_contents(
            &fx.thread,
            fx.cwd(),
            from,
            to,
            "delete.txt",
            "delete.txt",
            DiffFileChangeType::Deleted,
        )
        .await
        .expect("deleted contents");
    assert_eq!(deleted.old_contents, "gone-old\n");
    assert_eq!(deleted.new_contents, "");

    let pure_rename = fx
        .svc
        .file_contents(
            &fx.thread,
            fx.cwd(),
            from,
            to,
            "rename_pure_old.txt",
            "rename_pure_new.txt",
            DiffFileChangeType::RenamePure,
        )
        .await
        .expect("pure rename contents");
    assert_eq!(pure_rename.old_contents, "pure-1\npure-2\n");
    assert_eq!(pure_rename.new_contents, "pure-1\npure-2\n");

    let changed_rename = fx
        .svc
        .file_contents(
            &fx.thread,
            fx.cwd(),
            from,
            to,
            "rename_chg_old.txt",
            "rename_chg_new.txt",
            DiffFileChangeType::RenameChanged,
        )
        .await
        .expect("changed rename contents");
    assert_eq!(changed_rename.old_contents, "chg-1\nchg-2\nchg-3\nchg-4\n");
    assert_eq!(
        changed_rename.new_contents,
        "chg-1\nchg-2-mod\nchg-3\nchg-4\n"
    );
}

#[tokio::test]
async fn file_contents_refuses_unissued_invalid_binary_and_over_limit_files() {
    let fx = Fixture::new();
    std::fs::write(fx.repo.join("bin.dat"), b"abc\x00def").unwrap();
    let exact_limit = "x".repeat(DIFF_FILE_CONTENTS_MAX_BYTES);
    let over_limit = "y".repeat(DIFF_FILE_CONTENTS_MAX_BYTES + 1);
    write(&fx.repo, "exact.txt", &exact_limit);
    write(&fx.repo, "over.txt", &over_limit);

    let list = fx.list(DiffScope::Uncommitted).await;
    assert_eq!(list.state, DiffListState::Ready);
    let from = list.from.as_deref().expect("from oid");
    let to = list.to.as_deref().expect("to oid");

    // Exact 1 MiB limit succeeds.
    let exact = fx
        .svc
        .file_contents(
            &fx.thread,
            fx.cwd(),
            from,
            to,
            "exact.txt",
            "exact.txt",
            DiffFileChangeType::New,
        )
        .await
        .expect("exact 1 MiB blob should succeed");
    assert_eq!(exact.new_contents.len(), DIFF_FILE_CONTENTS_MAX_BYTES);

    // 1 MiB + 1 byte fails with TooLarge matching v1 message.
    let too_large = fx
        .svc
        .file_contents(
            &fx.thread,
            fx.cwd(),
            from,
            to,
            "over.txt",
            "over.txt",
            DiffFileChangeType::New,
        )
        .await
        .expect_err("over 1 MiB blob must fail");
    assert!(
        matches!(too_large, DiffFileContentsError::TooLarge(_)),
        "expected TooLarge, got {too_large:?}"
    );
    assert_eq!(
        too_large.to_string(),
        "Diff file 'over.txt' exceeds the 1 MB expansion limit."
    );

    // Binary file with NUL byte fails with Binary matching v1 message.
    let binary = fx
        .svc
        .file_contents(
            &fx.thread,
            fx.cwd(),
            from,
            to,
            "bin.dat",
            "bin.dat",
            DiffFileChangeType::New,
        )
        .await
        .expect_err("binary blob must fail");
    assert!(
        matches!(binary, DiffFileContentsError::Binary(_)),
        "expected Binary, got {binary:?}"
    );
    assert_eq!(binary.to_string(), "Cannot expand binary file 'bin.dat'.");

    // Unissued path, invalid OID, and traversal paths are refused.
    for (bad_from, bad_to, bad_path) in [
        (from, to, "a.txt"),
        ("HEAD", to, "exact.txt"),
        (from, to, "../exact.txt"),
        (from, to, "./exact.txt"),
        (from, to, "/exact.txt"),
    ] {
        let err = fx
            .svc
            .file_contents(
                &fx.thread,
                fx.cwd(),
                bad_from,
                bad_to,
                bad_path,
                bad_path,
                DiffFileChangeType::New,
            )
            .await
            .expect_err("invalid or unissued file_contents must fail");
        assert!(
            matches!(err, DiffFileContentsError::Invalid(_)),
            "expected Invalid for ({bad_from}, {bad_to}, {bad_path}), got {err:?}"
        );
    }
}

// GOAT 1 #3703 (R2 P1, goat2_p0_worktree_safety): a run start in a folder around or inside a
// folder being restored waits for the restore, as v1 reserveTurnStart, not only one in the same folder.
#[tokio::test]
async fn a_run_start_in_an_overlapping_folder_waits_for_a_restore() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    write(&fx.repo, "a.txt", "dirty\n");
    std::fs::create_dir_all(fx.repo.join("sub")).unwrap();
    let (entered, release) = fx.svc.arm_restore_pause();
    let restore = {
        let (svc, thread, cwd) = (fx.svc.clone(), fx.thread.clone(), fx.cwd().to_owned());
        tokio::spawn(async move { svc.restore_checkpoint(&thread, &cwd, 1).await })
    };
    entered.await.unwrap();
    let around = fx.repo.parent().unwrap().to_string_lossy().into_owned();
    let inside = fx.repo.join("sub").to_string_lossy().into_owned();
    for folder in [&around, &inside] {
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(300),
                fx.svc.wait_while_restoring(folder)
            )
            .await
            .is_err(),
            "a run start in {folder} went ahead during the restore"
        );
    }
    release.send(()).unwrap();
    restore.await.unwrap().unwrap();
    for folder in [&around, &inside] {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            fx.svc.wait_while_restoring(folder),
        )
        .await
        .unwrap();
    }
}

// The other order (R2 P1): a run start already under way in an overlapping folder (here inside it,
// held in its baseline by the folder lock) when a restore begins: the restore waits for it.
#[tokio::test]
async fn a_restore_waits_for_an_overlapping_run_start_under_way() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    write(&fx.repo, "a.txt", "dirty\n");
    let sub = fx.repo.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(fx.data.join("threads").join("thread-2")).unwrap();
    let lock = fx.svc.lock_for(&sub).await;
    let idle = std::sync::Arc::strong_count(&lock);
    let held = lock.clone().lock_owned().await;
    let start = {
        let (svc, cwd) = (fx.svc.clone(), sub.to_string_lossy().into_owned());
        tokio::spawn(async move {
            svc.before_run(&ThreadId::new("thread-2"), &cwd, &RunId::new("run-other"))
                .await
        })
    };
    // Under way: its baseline took the folder lock's handle and waits on it (bounded poll).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::sync::Arc::strong_count(&lock) <= idle + 1 {
        assert!(
            std::time::Instant::now() < deadline,
            "the start never reached its baseline"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let mut restore = {
        let (svc, thread, cwd) = (fx.svc.clone(), fx.thread.clone(), fx.cwd().to_owned());
        tokio::spawn(async move { svc.restore_checkpoint(&thread, &cwd, 1).await })
    };
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(500), &mut restore)
            .await
            .is_err(),
        "the restore rewrote files while a run start was under way inside its folder"
    );
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "dirty\n"
    );
    drop(held);
    start.await.unwrap();
    restore.await.unwrap().unwrap();
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "turn1\n"
    );
}

// backlog P1.md:318 (marker half): the host marks the turns a file restore undid, keeps the marks
// across a restart (not in a browser), takes them back on Undo and puts them back on a second
// Undo; a new run start keeps the marks but drops what an Undo took back; a bad file is no marks.
#[tokio::test]
async fn reverted_turns_are_marked_by_the_host_and_follow_undo() {
    let fx = Fixture::new();
    for (run, text) in [("run-1", "one\n"), ("run-2", "two\n"), ("run-3", "three\n")] {
        fx.run_turn(run, |repo| write(repo, "a.txt", text)).await;
    }
    let marked = |list: &goat2_contracts::DiffList| -> Vec<u32> {
        list.turns
            .iter()
            .filter(|t| t.reverted)
            .map(|t| t.turn)
            .collect()
    };
    assert!(marked(&fx.list(DiffScope::Turn).await).is_empty());

    fx.svc
        .restore_checkpoint(&fx.thread, fx.cwd(), 1)
        .await
        .unwrap();
    assert_eq!(marked(&fx.list(DiffScope::Turn).await), vec![2, 3]);
    // A restart (another service on the same data folder) reads them back.
    let restarted = Fixture {
        svc: CheckpointService::new(&fx.data),
        ..fx
    };
    let fx = restarted;
    assert_eq!(marked(&fx.list(DiffScope::Turn).await), vec![2, 3]);

    fx.svc.undo_restore(&fx.thread, fx.cwd()).await.unwrap();
    assert!(
        marked(&fx.list(DiffScope::Turn).await).is_empty(),
        "Undo takes them back"
    );
    fx.svc.undo_restore(&fx.thread, fx.cwd()).await.unwrap();
    assert_eq!(
        marked(&fx.list(DiffScope::Turn).await),
        vec![2, 3],
        "Undo of the Undo"
    );

    fx.svc.undo_restore(&fx.thread, fx.cwd()).await.unwrap();
    fx.run_turn("run-4", |repo| write(repo, "a.txt", "four\n"))
        .await;
    assert!(marked(&fx.list(DiffScope::Turn).await).is_empty());

    fx.svc
        .restore_checkpoint(&fx.thread, fx.cwd(), 2)
        .await
        .unwrap();
    assert_eq!(marked(&fx.list(DiffScope::Turn).await), vec![3, 4]);
    let file = fx.data.join("threads/thread-1/checkpoints/reverts.json");
    std::fs::write(&file, b"{ not json").unwrap();
    let list = fx.list(DiffScope::Turn).await;
    assert_eq!(list.state, DiffListState::Ready);
    assert!(
        marked(&list).is_empty(),
        "an unreadable file is no marks, never a failure"
    );
}

/// #47 (goat2_win_store_write_gate, decision 2): the index and the revert markers are written only
/// through the thread store's write gate, and a thread folder removed meanwhile is never made
/// again (`create_dir_all` on `checkpoints/` used to recreate it).
#[test]
fn checkpoint_files_go_through_the_thread_write_gate_and_never_recreate_a_removed_folder() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU8, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let svc = CheckpointService::new(dir.path());
    let thread = ThreadId::from("t");
    let folder = dir.path().join("threads").join("t");
    std::fs::create_dir_all(&folder).unwrap();
    // 0 refuse, 1 allow, 2 remove the thread folder, then run the write.
    let mode = Arc::new(AtomicU8::new(0));
    let gate_mode = mode.clone();
    let gate_folder = folder.clone();
    svc.set_thread_write_gate(Arc::new(
        move |_thread: &ThreadId, write: &mut dyn FnMut()| match gate_mode.load(Ordering::SeqCst) {
            0 => false,
            1 => {
                write();
                true
            }
            _ => {
                std::fs::remove_dir_all(&gate_folder).unwrap();
                write();
                true
            }
        },
    ));
    svc.update_index(&thread, |index| index.turns.clear());
    svc.update_reverts(&thread, |_| true);
    assert!(
        !folder.join("checkpoints").exists(),
        "written although refused"
    );
    mode.store(1, Ordering::SeqCst);
    svc.update_index(&thread, |index| index.turns.clear());
    assert!(folder.join("checkpoints").join("index.json").is_file());
    mode.store(2, Ordering::SeqCst);
    svc.update_index(&thread, |index| index.turns.clear());
    assert!(!folder.exists(), "the removed thread folder was made again");
}

/// P0 2026-12-05 (review r2): a run start in a folder that never answers (a TCC prompt, a stuck
/// mount) used to canonicalize it on the runtime worker in wait_while_restoring and park it. Now
/// the probe is bounded and off the worker: the worker keeps serving and the wait returns.
#[test]
fn a_run_start_in_a_folder_that_never_answers_never_parks_a_worker() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let stuck = dir.path().join("stuck");
    std::fs::create_dir_all(&stuck).unwrap();
    let svc = CheckpointService::new(dir.path().join("data"));
    let folder = goat2_engine_api::fs_gate::test_hooks::stick(&stuck);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let asked = std::time::Instant::now();
    let (wait_svc, wait_folder) = (svc.clone(), stuck.to_string_lossy().into_owned());
    rt.spawn(async move {
        wait_svc.wait_while_restoring(&wait_folder).await;
        let _ = done_tx.send(());
    });
    // Wait (bounded) until the probe is parked in the folder, then arm the bounds.
    assert!(folder.wait_entered(1, Duration::from_secs(10)));
    let (ping_tx, ping_rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let _ = ping_tx.send(());
    });
    assert!(
        ping_rx.recv_timeout(Duration::from_secs(3)).is_ok(),
        "the folder parked the runtime worker"
    );
    let bound = goat2_engine_api::fs_gate::PROBE_TIMEOUT + Duration::from_secs(10);
    done_rx
        .recv_timeout(bound.saturating_sub(asked.elapsed()))
        .expect("the run start never got past the restore wait");
    drop(folder);
    rt.shutdown_timeout(Duration::from_secs(5));
}

/// A folder key that is unknown (its folder did not answer) overlaps every folder: a run start
/// waits for every restore and a restore for every such start (fail closed).
#[test]
fn an_unknown_folder_key_overlaps_every_folder() {
    let (a, b) = (Path::new("/a/repo"), Path::new("/b"));
    assert!(!super::overlaps_key(Some(a), Some(b)));
    assert!(super::overlaps_key(Some(a), Some(Path::new("/a"))));
    assert!(super::overlaps_key(None, Some(a)));
    assert!(super::overlaps_key(Some(a), None));
}

/// A checkpoint write or restore for a thread the store deleted never brings its folder back.
/// The store deletes a thread by renaming `threads/<id>` to `threads/.trash-<id>-<hex>`; a
/// folder recreated by a late checkpoint write would hold no `goat.jsonl` and no index row.
mod deleted_thread {
    use super::*;
    use goat2_thread_store::contract as c;
    use goat2_thread_store::{Store, StoreOptions};

    struct StoreFixture {
        _dir: tempfile::TempDir,
        data: PathBuf,
        repo: PathBuf,
        thread: ThreadId,
        store: Arc<Store>,
        svc: Arc<CheckpointService>,
    }

    fn created(cwd: &str) -> c::ThreadCreated {
        c::ThreadCreated {
            capability_ceiling: None,
            kind: c::ThreadKind::User,
            title: "t".into(),
            project_id: None,
            bot_id: None,
            bot_work_kind: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            parent: None,
            launched_by: None,
            engine: c::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: c::ProviderInstanceId::new("codex"),
                model_selection: c::ModelSelection {
                    instance_id: c::ProviderInstanceId::new("codex"),
                    model: "gpt-test".into(),
                    options: None,
                },
                runtime_mode: c::RuntimeMode::FullAccess,
                cwd: cwd.into(),
            },
            follow_up_mode: c::FollowUpMode::Steer,
            google_workspace_connectors: None,
        }
    }

    impl StoreFixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("data");
            let repo = dir.path().join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            git(&repo, &["init", "-q"]);
            write(&repo, "a.txt", "one\n");
            git(&repo, &["add", "-A"]);
            git(&repo, &["commit", "-q", "-m", "base"]);
            let (store, _) = Store::open(&data, StoreOptions::default()).unwrap();
            let thread = ThreadId::new("thread-1");
            store
                .create_thread(Some(thread.clone()), created(repo.to_str().unwrap()))
                .unwrap();
            let svc = CheckpointService::new(&data);
            Self {
                _dir: dir,
                data,
                repo,
                thread,
                store: Arc::new(store),
                svc,
            }
        }

        fn cwd(&self) -> &str {
            self.repo.to_str().unwrap()
        }

        fn thread_dir(&self) -> PathBuf {
            self.data.join("threads").join(self.thread.as_str())
        }

        /// The store's own delete: the folder goes to trash, the row is removed.
        fn delete_thread(&self) {
            assert!(self.thread_dir().join("goat.jsonl").is_file());
            self.store.delete_thread(&self.thread).unwrap();
            assert!(!self.thread_dir().exists());
        }

        async fn run_turn(&self, run: &str) {
            self.svc
                .before_run_with(
                    &self.thread,
                    self.cwd(),
                    &RunId::new(run),
                    PreviousRun::None,
                )
                .await;
            write(&self.repo, "a.txt", "edited\n");
            self.svc
                .after_run(&self.thread, self.cwd(), &RunId::new(run));
            self.svc.settled(&self.thread).await;
        }
    }

    #[tokio::test]
    async fn a_checkpoint_write_after_the_delete_leaves_the_thread_folder_gone() {
        let fx = StoreFixture::new();
        fx.delete_thread();
        fx.run_turn("run-1").await;
        assert!(
            !fx.thread_dir().exists(),
            "a checkpoint write recreated the deleted thread's folder"
        );
    }

    #[test]
    fn a_checkpoint_file_write_for_a_deleted_thread_answers_thread_gone() {
        let fx = StoreFixture::new();
        fx.delete_thread();
        for (name, stem) in [("index.json", "index"), (reverts::FILE, "reverts")] {
            let written = fx.svc.write_checkpoint_file(&fx.thread, name, stem, b"{}");
            assert!(
                matches!(written, Err(CheckpointWriteError::ThreadGone)),
                "{written:?}"
            );
        }
        assert!(!fx.thread_dir().exists());
    }

    #[tokio::test]
    async fn a_delete_between_the_folder_check_and_the_index_write_is_not_undone() {
        let fx = StoreFixture::new();
        fx.svc
            .before_run_with(
                &fx.thread,
                fx.cwd(),
                &RunId::new("run-1"),
                PreviousRun::None,
            )
            .await;
        assert!(fx.thread_dir().join("checkpoints").is_dir());
        // The delete lands inside the next index write (after_run's reservation), after the
        // write saw the thread folder.
        let (store, thread) = (fx.store.clone(), fx.thread.clone());
        *fx.svc.write_hook.lock().unwrap() = Some(Box::new(move || {
            store.delete_thread(&thread).unwrap();
        }));
        fx.svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-1"));
        fx.svc.settled(&fx.thread).await;
        assert!(fx.svc.write_hook.lock().unwrap().is_none(), "hook ran");
        assert!(
            !fx.thread_dir().exists(),
            "the index write recreated the deleted thread's folder"
        );
        // The same id can be created again (no orphan folder answers ThreadExists).
        fx.store
            .create_thread(Some(fx.thread.clone()), created(fx.cwd()))
            .unwrap();
    }

    #[tokio::test]
    async fn a_restore_for_a_deleted_thread_is_refused_and_touches_nothing() {
        let fx = StoreFixture::new();
        fx.run_turn("run-1").await;
        write(&fx.repo, "a.txt", "after\n");
        fx.delete_thread();
        let restored = fx.svc.restore_checkpoint(&fx.thread, fx.cwd(), 0).await;
        assert!(
            matches!(restored, Err(RestoreCheckpointError::ThreadGone)),
            "{restored:?}"
        );
        assert!(!fx.thread_dir().exists());
        assert_eq!(
            std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
            "after\n"
        );
    }

    #[tokio::test]
    async fn a_delete_while_a_restore_waits_for_its_locks_refuses_the_restore() {
        let fx = StoreFixture::new();
        fx.run_turn("run-1").await;
        write(&fx.repo, "a.txt", "after\n");
        // The restore stops after its locks and idle check; the delete lands there.
        let (entered, release) = fx.svc.arm_restore_pause();
        let restore = {
            let (svc, thread, cwd) = (fx.svc.clone(), fx.thread.clone(), fx.cwd().to_owned());
            tokio::spawn(async move { svc.restore_checkpoint(&thread, &cwd, 0).await })
        };
        entered.await.unwrap();
        fx.delete_thread();
        release.send(()).unwrap();
        let restored = restore.await.unwrap();
        assert!(
            matches!(restored, Err(RestoreCheckpointError::ThreadGone)),
            "{restored:?}"
        );
        assert!(!fx.thread_dir().exists());
        assert_eq!(
            std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
            "after\n"
        );
    }

    #[tokio::test]
    async fn a_delete_during_the_restores_marker_write_is_not_undone() {
        let fx = StoreFixture::new();
        fx.run_turn("run-1").await;
        write(&fx.repo, "a.txt", "after\n");
        // The files are restored first; the delete lands in the revert marker write after them.
        let (store, thread) = (fx.store.clone(), fx.thread.clone());
        *fx.svc.write_hook.lock().unwrap() = Some(Box::new(move || {
            store.delete_thread(&thread).unwrap();
        }));
        let restored = fx.svc.restore_checkpoint(&fx.thread, fx.cwd(), 0).await;
        assert!(fx.svc.write_hook.lock().unwrap().is_none(), "hook ran");
        assert!(restored.is_ok(), "{restored:?}");
        assert!(
            !fx.thread_dir().exists(),
            "the revert marker write recreated the deleted thread's folder"
        );
        assert_eq!(
            std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
            "one\n"
        );
    }
}

#[tokio::test]
async fn local_commits_lists_turn_commit_and_issues_its_patch() {
    let f = Fixture::new();
    f.run_turn("commit-run", |repo| {
        write(repo, "a.txt", "committed change\n");
        git(repo, &["add", "a.txt"]);
        git(repo, &["commit", "-q", "-m", "turn change"]);
    })
    .await;
    let sha = git(&f.repo, &["rev-parse", "HEAD"]).trim().to_owned();
    let commits = f
        .svc
        .local_commits(&f.thread, f.cwd(), Some(&RunId::new("commit-run")))
        .await
        .unwrap();
    assert_eq!(commits.commits.len(), 1);
    assert_eq!(commits.commits[0].sha, sha);
    assert_eq!(commits.commits[0].subject, "turn change");
    let list = f
        .svc
        .commit_diff(
            &f.thread,
            f.cwd(),
            Some(&RunId::new("commit-run")),
            &sha,
            false,
        )
        .await
        .unwrap();
    let patch = f
        .svc
        .patch(
            &f.thread,
            f.cwd(),
            list.from.as_deref().unwrap(),
            list.to.as_deref().unwrap(),
            &["a.txt".into()],
            false,
        )
        .await
        .unwrap();
    assert!(patch.patch.contains("+committed change"));
}

#[tokio::test]
async fn local_commit_cache_rebuilds_old_indexes_and_follows_workspace_refs() {
    let f = Fixture::new();
    let run = RunId::new("cached-run");
    f.run_turn(run.as_str(), |repo| {
        git(repo, &["commit", "--allow-empty", "-qm", "recorded"]);
    })
    .await;
    let index_path = f.svc.index_path(&f.thread);
    let mut legacy: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&index_path).unwrap()).unwrap();
    let turn = legacy["turns"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["runId"] == run.as_str())
        .unwrap();
    let snapshot = turn
        .as_object_mut()
        .unwrap()
        .remove("localCommits")
        .expect("cached at seal");
    let sha = git(&f.repo, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(snapshot["headSha"], sha);
    std::fs::write(&index_path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let result = f
        .svc
        .local_commits(&f.thread, f.cwd(), Some(&run))
        .await
        .unwrap();
    assert_eq!(result.commits[0].sha, sha);
    let rebuilt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&index_path).unwrap()).unwrap();
    assert!(
        rebuilt["turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["localCommits"] == snapshot)
    );

    // A thread can acquire a different workspace. Its old index still exists on disk.
    let other = tempfile::tempdir().unwrap();
    git(other.path(), &["init", "-q"]);
    let result = f
        .svc
        .local_commits(&f.thread, other.path().to_str().unwrap(), Some(&run))
        .await
        .unwrap();
    assert!(
        result.commits.is_empty(),
        "old workspace commits appeared after a workspace switch"
    );
}

#[tokio::test]
async fn turn_commits_keep_work_on_both_sides_of_a_branch_switch() {
    let f = Fixture::new();
    git(&f.repo, &["branch", "parallel"]);
    let run = RunId::new("switching-run");
    f.run_turn(run.as_str(), |repo| {
        git(
            repo,
            &["commit", "--allow-empty", "-qm", "before switching"],
        );
        git(repo, &["checkout", "-q", "parallel"]);
        write(repo, "after.txt", "after switching\n");
        git(repo, &["add", "after.txt"]);
        git(repo, &["commit", "-qm", "after switching"]);
    })
    .await;
    let list = f
        .svc
        .local_commits(&f.thread, f.cwd(), Some(&run))
        .await
        .unwrap();
    let subjects: Vec<_> = list.commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["after switching", "before switching"]);
    let before = &list.commits[1].sha;
    let diff = f
        .svc
        .commit_diff(&f.thread, f.cwd(), Some(&run), before, false)
        .await
        .unwrap();
    assert_eq!(diff.to.as_ref(), Some(before));
}

/// R2 review P1: if `after_run` passes its entry `closing` check and then `shutdown()` completes
/// before `after_run` registers its seal task, `after_run` must not push an untracked task or
/// release the seal after `shutdown()` has already returned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_run_racing_with_shutdown_never_spawns_an_untracked_seal() {
    let f = Fixture::new();
    write(&f.repo, "a.txt", "race\n");
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *f.svc.write_hook.lock().unwrap() = Some(Box::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(10));
    }));

    let svc = f.svc.clone();
    let thread = f.thread.clone();
    let cwd = f.cwd().to_owned();
    let handle = tokio::runtime::Handle::current();
    let caller = std::thread::spawn(move || {
        let _enter = handle.enter();
        svc.after_run(&thread, &cwd, &RunId::new("run-race"));
    });

    entered_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("after_run reached its reservation write");
    f.svc.shutdown().await;
    let _ = release_tx.send(());
    caller.join().expect("after_run thread joined");

    assert!(
        f.svc.seal_tasks.lock().unwrap().tasks.is_empty(),
        "after_run pushed an untracked seal task after shutdown() returned"
    );
    assert!(
        f.svc.pending.lock().unwrap().is_empty(),
        "after_run left a pending seal entry after shutdown() returned"
    );
    let refs = git(
        &f.repo,
        &["for-each-ref", "--format=%(refname)", "refs/goat"],
    );
    assert!(
        refs.trim().is_empty(),
        "a seal ran after shutdown() returned: {refs}"
    );
}

/// run.finished is on disk (latest run, no active run) while the read's index snapshot predates the
/// run's reservation and its seal is still alive in this host: the turn reads as waiting, never as
/// "no checkpoint" (the sticky "Checkpoints didn't load" banner after a turn ended).
#[tokio::test]
async fn an_unindexed_latest_run_whose_seal_is_pending_reads_as_waiting() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "one\n"))
        .await;
    let run2 = RunId::new("run-2");
    let (sealed, _) = tokio::sync::watch::channel(false);
    let seal = tokio::spawn(std::future::pending::<()>());
    fx.svc.pending.lock().unwrap().insert(
        fx.thread.clone(),
        Pending {
            run_id: run2.clone(),
            folder: fx.repo.clone(),
            sealed,
            abort: seal.abort_handle(),
        },
    );
    let list = fx
        .svc
        .diff_list_with(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            None,
            false,
            None,
            Some(&run2),
            None,
        )
        .await;
    assert_eq!(list.state, DiffListState::WaitingForCheckpoint, "{list:?}");
    assert_eq!(list.run_id, Some(run2.clone()));
    assert!(list.turns.iter().any(|t| t.turn == 1), "{list:?}");
    let asked = fx
        .svc
        .diff_list_with(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            Some(&run2),
            false,
            None,
            Some(&run2),
            None,
        )
        .await;
    assert_eq!(
        asked.state,
        DiffListState::WaitingForCheckpoint,
        "{asked:?}"
    );
    fx.svc.pending.lock().unwrap().remove(&fx.thread);
    seal.abort();
    let gone = fx
        .svc
        .diff_list_with(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            None,
            false,
            None,
            Some(&run2),
            None,
        )
        .await;
    assert_eq!(gone.state, DiffListState::Unavailable, "{gone:?}");
}

// #5909: the golden first thread runs in a plain folder (no git). An agent that appended to README.md there with a
// shell command left no reviewable diff: checkpoints were git-only. A small plain folder is now checkpointed through a
// private git folder under the host's data folder, so the turn lists the file with its change, also after a host
// restart, while the folder itself gains no .git and is never restored.
#[tokio::test]
async fn a_small_folder_outside_git_gets_a_reviewable_turn_diff() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("goat-first-project");
    write(&project, "README.md", "# goat-first-project\n");
    let data = dir.path().join("data");
    let thread = ThreadId::new("t");
    std::fs::create_dir_all(data.join("threads/t")).unwrap();
    let svc = CheckpointService::new(&data);
    let cwd = project.to_str().unwrap();
    svc.before_run(&thread, cwd, &RunId::new("r1")).await;
    // What Claude ran: echo 'hello from Claude' >> README.md
    let mut readme = std::fs::OpenOptions::new()
        .append(true)
        .open(project.join("README.md"))
        .unwrap();
    std::io::Write::write_all(&mut readme, b"hello from Claude\n").unwrap();
    drop(readme);
    svc.after_run(&thread, cwd, &RunId::new("r1"));
    svc.settled(&thread).await;

    let list = svc
        .diff_list(&thread, cwd, &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(list.state, DiffListState::Ready, "{list:?}");
    assert_eq!(paths(&list), vec![("README.md".into(), "change".into())]);
    assert_eq!(list.files[0].additions, 1);
    assert!(
        !project.join(".git").exists(),
        "the project folder gains no .git"
    );
    assert!(shadow::exists(&data, &project));
    assert!(
        list.restore_safety.is_none(),
        "a folder without git history is never restored"
    );

    // A restarted host attaches the private git folder again from disk.
    shadow::detach(&project);
    let restarted = CheckpointService::new(&data);
    let list = restarted
        .diff_list(&thread, cwd, &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(paths(&list), vec![("README.md".into(), "change".into())]);
    shadow::detach(&project);
}

// Review of #5909 (P1): a real repository inside a plain folder with a private git folder keeps its own .git.
#[tokio::test]
async fn a_repository_inside_a_shadowed_folder_keeps_its_own_git() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("notes");
    write(&project, "todo.md", "one\n");
    let data = dir.path().join("data");
    for t in ["t", "u"] {
        std::fs::create_dir_all(data.join("threads").join(t)).unwrap();
    }
    let svc = CheckpointService::new(&data);
    let plain = ThreadId::new("t");
    svc.before_run(&plain, project.to_str().unwrap(), &RunId::new("p1"))
        .await;
    assert!(shadow::is_shadowed(&project));

    let app = project.join("app");
    write(&app, "x.txt", "a\n");
    git(&app, &["init", "-q"]);
    git(&app, &["add", "-A"]);
    git(&app, &["commit", "-q", "-m", "base"]);
    assert!(shadow::lookup(&app).is_none());
    let repo_thread = ThreadId::new("u");
    let cwd = app.to_str().unwrap();
    svc.before_run(&repo_thread, cwd, &RunId::new("r1")).await;
    write(&app, "x.txt", "a\nb\n");
    svc.after_run(&repo_thread, cwd, &RunId::new("r1"));
    svc.settled(&repo_thread).await;
    let list = svc
        .diff_list(&repo_thread, cwd, &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(paths(&list), vec![("x.txt".into(), "change".into())]);
    assert!(
        !git(&app, &["for-each-ref", "refs/goat"]).is_empty(),
        "the nested repository holds its own checkpoint refs"
    );
    shadow::detach(&project);
}

#[tokio::test]
async fn pending_reservation_for_active_run_answers_waiting_for_checkpoint() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "one\n"))
        .await;
    let run2 = RunId::new("run-2");

    // Simulate the race window where after_run wrote a `pending` reservation into index.json
    // before `self.pending` registered and before the fold cleared `active_run`.
    fx.svc.update_index(&fx.thread, |index| {
        index.upsert(IndexTurn {
            reserved_at: Some(now()),
            start: Some(1),
            ..IndexTurn::unavailable(2, &run2, "pending")
        });
    });

    let list = fx
        .svc
        .diff_list_with(
            &fx.thread,
            fx.cwd(),
            &DiffScope::Turn,
            None,
            false,
            Some(&run2),
            Some(&run2),
            None,
        )
        .await;
    assert_eq!(list.state, DiffListState::WaitingForCheckpoint, "{list:?}");
    assert_eq!(list.run_id, Some(run2));
}
