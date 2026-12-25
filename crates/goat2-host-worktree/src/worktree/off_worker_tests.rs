//! The bulk file work of a worktree clone, a snapshot and its restore leaves the async worker free (#7116).
//! Each test runs on one worker, so a step that holds it holds every other task too.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::blocking::step_probe;
use super::cow_seed::{
    CowCloneError, CowCloner, CowFallbackCheckoutConfig, CowSeedOutcome,
    execute_cow_seed_or_fallback, plan_cow_seed, try_acquire_exclusive_template_lock,
};
use super::cow_seed_tests::{git_sync, make_repo};
use super::git::Git;

const LIMIT: Duration = Duration::from_secs(10);

/// Copies files, but waits inside the first one until the test lets it go on.
struct WaitingCloner {
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    go_on: Mutex<mpsc::Receiver<()>>,
    was_let_go: AtomicBool,
    cloned: AtomicUsize,
}

impl WaitingCloner {
    fn new() -> (
        Arc<Self>,
        tokio::sync::oneshot::Receiver<()>,
        mpsc::Sender<()>,
    ) {
        let (entered, has_entered) = tokio::sync::oneshot::channel();
        let (let_go, go_on) = mpsc::channel();
        let cloner = Self {
            entered: Mutex::new(Some(entered)),
            go_on: Mutex::new(go_on),
            was_let_go: AtomicBool::new(false),
            cloned: AtomicUsize::new(0),
        };
        (Arc::new(cloner), has_entered, let_go)
    }
}

impl CowCloner for WaitingCloner {
    fn clone_file(&self, src: &Path, dst: &Path) -> Result<(), CowCloneError> {
        if let Some(entered) = self.entered.lock().unwrap().take() {
            entered.send(()).unwrap();
            let let_go = self.go_on.lock().unwrap().recv_timeout(LIMIT).is_ok();
            self.was_let_go.store(let_go, Ordering::SeqCst);
        }
        self.cloned.fetch_add(1, Ordering::SeqCst);
        fs::copy(src, dst).map(|_| ()).map_err(CowCloneError::Io)
    }
}

/// A repository, with an ignored file when only its tracked files may be cloned, and an empty worktree of it.
fn repo_and_worktree(base: &Path, ignored: bool) -> (PathBuf, PathBuf) {
    let (repo, worktree) = (base.join("repo"), base.join("worktree"));
    fs::create_dir(&repo).unwrap();
    make_repo(&repo);
    if ignored {
        fs::write(repo.join(".gitignore"), "target/\n").unwrap();
        git_sync(&repo, &["add", ".gitignore"]);
        git_sync(&repo, &["commit", "-m", "ignore"]);
        fs::create_dir(repo.join("target")).unwrap();
        fs::write(repo.join("target/out"), "built").unwrap();
    }
    let path = worktree.to_str().unwrap();
    git_sync(
        &repo,
        &["worktree", "add", "--no-checkout", "--detach", path, "HEAD"],
    );
    (repo, worktree)
}

#[tokio::test]
async fn other_tasks_run_while_a_worktree_is_cloned() {
    for ignored in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, worktree) = repo_and_worktree(tmp.path(), ignored);
        let git = Git::default();
        let plan = plan_cow_seed(&git, &repo, "HEAD", false, false)
            .await
            .unwrap();
        let (cloner, has_entered, let_go) = WaitingCloner::new();
        let (outcome, ()) = tokio::join!(
            execute_cow_seed_or_fallback(
                &git,
                &plan,
                &worktree,
                cloner.clone(),
                CowFallbackCheckoutConfig::default(),
            ),
            async move {
                has_entered.await.unwrap();
                let _ = let_go.send(());
            }
        );
        assert!(
            cloner.was_let_go.load(Ordering::SeqCst),
            "the clone held the async worker (ignored files: {ignored})"
        );
        assert!(matches!(outcome.unwrap(), CowSeedOutcome::Seeded { .. }));
    }
}

#[tokio::test]
async fn a_dropped_clone_ends_after_its_file_and_keeps_the_template_locked_until_then() {
    for ignored in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, worktree) = repo_and_worktree(tmp.path(), ignored);
        let git = Git::default();
        let plan = plan_cow_seed(&git, &repo, "HEAD", false, false)
            .await
            .unwrap();
        let (cloner, has_entered, let_go) = WaitingCloner::new();
        let creation_lock: super::blocking::Hold = Arc::new(());
        let still_locked = Arc::downgrade(&creation_lock);
        let seeding = tokio::spawn({
            let cloner = cloner.clone();
            async move {
                execute_cow_seed_or_fallback(
                    &git,
                    &plan,
                    &worktree,
                    cloner,
                    CowFallbackCheckoutConfig {
                        hold: Some(creation_lock),
                        ..Default::default()
                    },
                )
                .await
            }
        });
        has_entered.await.unwrap();
        seeding.abort();
        assert!(seeding.await.unwrap_err().is_cancelled());
        let common_dir = repo.join(".git");
        assert!(
            try_acquire_exclusive_template_lock(&common_dir).is_none(),
            "a file of the template is still being cloned"
        );
        assert!(
            still_locked.upgrade().is_some(),
            "a file of the new worktree is still being written"
        );
        let_go.send(()).unwrap();
        let started = Instant::now();
        while try_acquire_exclusive_template_lock(&common_dir).is_none() {
            assert!(started.elapsed() < LIMIT, "the template stayed locked");
            // discipline-allow: test-fixed-sleep poll interval inside a 10 s deadline
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(cloner.cloned.load(Ordering::SeqCst), 1);
        assert!(still_locked.upgrade().is_none());
    }
}

#[tokio::test]
async fn a_snapshot_and_its_restore_leave_the_worker_free() {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let (repo, restored) = (base.join("repo"), base.join("restored"));
    fs::create_dir(&repo).unwrap();
    make_repo(&repo);
    git_sync(
        &repo,
        &[
            "worktree",
            "add",
            "--detach",
            restored.to_str().unwrap(),
            "HEAD",
        ],
    );
    // One file git status does not look at, one changed, one staged, one new and one deleted with its folder.
    git_sync(&repo, &["update-index", "--assume-unchanged", "link.md"]);
    fs::write(repo.join("README.md"), "changed\n").unwrap();
    fs::write(repo.join("run.sh"), "#!/bin/sh\necho staged\n").unwrap();
    git_sync(&repo, &["add", "run.sh"]);
    fs::write(repo.join("new.txt"), "new\n").unwrap();
    fs::remove_dir_all(repo.join("src")).unwrap();

    let git = Git::default();
    let captured = super::snapshot::capture(&git, &repo).await.unwrap();
    for step in ["hidden files", "sizes", "index copies"] {
        step_probe::assert_off_this_thread(step, &repo);
    }

    let lease = super::lease::try_lease(&restored).unwrap();
    super::restore_core::apply_snapshot_to_worktree(
        &git,
        &restored,
        &captured.snapshot_sha,
        lease.hold(),
    )
    .await
    .unwrap();
    for step in ["delete files", "check paths"] {
        step_probe::assert_off_this_thread(step, &restored);
    }
    assert_eq!(
        git_sync(&restored, &["status", "--porcelain=v1"]),
        " M README.md\nM  run.sh\n D src/nested/lib.rs\n?? new.txt\n"
    );
    assert!(!restored.join("src").exists());
    assert_eq!(fs::read(restored.join("new.txt")).unwrap(), b"new\n");
}

#[tokio::test]
async fn listed_files_are_copied_off_the_worker() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, worktree) = repo_and_worktree(tmp.path(), true);
    fs::write(repo.join(".worktreeinclude"), ".env\n").unwrap();
    fs::write(repo.join(".gitignore"), "target/\n.env\n").unwrap();
    fs::write(repo.join(".env"), "KEY=1\n").unwrap();
    let report = super::include::copy_worktree_include(&Git::default(), &repo, &worktree)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(report.copied, [".env"]);
    assert_eq!(fs::read(worktree.join(".env")).unwrap(), b"KEY=1\n");
    step_probe::assert_off_this_thread("include copies", &worktree);
}

#[tokio::test]
async fn a_hidden_edit_is_still_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    make_repo(&repo);
    let git = Git::default();
    for (flag, back, file) in [
        ("--assume-unchanged", "--no-assume-unchanged", "README.md"),
        ("--skip-worktree", "--no-skip-worktree", "link.md"),
    ] {
        git_sync(&repo, &["update-index", flag, file]);
        // A hidden file that is gone is no edit.
        fs::remove_file(repo.join(file)).unwrap();
        super::snapshot::capture(&git, &repo).await.unwrap();
        // The link becomes a link to another file, the file gets other text.
        if file == "link.md" {
            std::os::unix::fs::symlink("run.sh", repo.join(file)).unwrap();
        } else {
            fs::write(repo.join(file), "hidden\n").unwrap();
        }
        let refused = super::snapshot::capture(&git, &repo).await.unwrap_err();
        assert_eq!(
            refused.detail,
            format!("has uncommitted changes hidden from git status ({file})")
        );
        git_sync(&repo, &["update-index", back, file]);
        fs::remove_file(repo.join(file)).unwrap();
        git_sync(&repo, &["checkout", "--", file]);
    }
}
