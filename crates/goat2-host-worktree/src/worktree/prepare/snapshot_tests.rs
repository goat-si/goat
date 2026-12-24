//! `workspaceStrategy: {type: "snapshot"}`: the thread gets its own checkout with the source folder's
//! `HEAD` and uncommitted changes, and nothing it does there reaches the source.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn sh(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn repo(dir: &Path) -> PathBuf {
    let root = dir.join("source");
    std::fs::create_dir_all(&root).unwrap();
    sh(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "base\n").unwrap();
    std::fs::write(root.join("staged"), "base\n").unwrap();
    std::fs::write(root.join("deleted"), "base\n").unwrap();
    std::fs::write(root.join(".gitignore"), "ignored\n").unwrap();
    sh(&root, &["add", "."]);
    sh(&root, &["commit", "-q", "-m", "init"]);
    root
}

/// Staged, unstaged, deleted, untracked and ignored changes.
fn dirty(root: &Path) {
    std::fs::write(root.join("staged"), "staged\n").unwrap();
    sh(root, &["add", "staged"]);
    std::fs::write(root.join("README.md"), "working\n").unwrap();
    std::fs::remove_file(root.join("deleted")).unwrap();
    std::fs::write(root.join("untracked"), "new\n").unwrap();
    std::fs::write(root.join("ignored"), "private\n").unwrap();
}

/// Everything a child could change in the source: its commit, branch, index, status and files.
fn state(root: &Path) -> Vec<String> {
    vec![
        sh(root, &["rev-parse", "HEAD"]),
        sh(root, &["symbolic-ref", "HEAD"]),
        sh(root, &["ls-files", "--stage"]),
        sh(root, &["status", "--porcelain=v1", "--untracked-files=all"]),
        sh(root, &["diff"]),
        std::fs::read_to_string(root.join("ignored")).unwrap_or_default(),
    ]
}

fn snapshot_refs(root: &Path) -> String {
    sh(root, &["for-each-ref", "refs/goat/snapshots"])
}

fn request(dir: &Path, root: &Path) -> PrepareRequest {
    PrepareRequest {
        project_title: "source".into(),
        project_root: root.to_path_buf(),
        strategy: serde_json::from_value(serde_json::json!({ "type": "snapshot" })).unwrap(),
        default_dir: dir.join("data/worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::super::setup_script::default_shell(),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    }
}

fn checkout(prepared: &Prepared) -> PathBuf {
    PathBuf::from(prepared.workspace.worktree_path.as_ref().unwrap())
}

#[tokio::test]
async fn a_snapshot_has_the_source_changes_and_keeps_the_source_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    dirty(&root);
    let before = state(&root);
    let prepared = prepare(&Git::default(), &request(dir.path(), &root))
        .await
        .unwrap();
    let child = checkout(&prepared);
    let ws = &prepared.workspace;
    assert_eq!(ws.mode, ThreadEnvMode::Worktree);
    assert!(ws.managed);
    assert_eq!(ws.preparation, Some(WorktreePreparation::Ready));
    assert_eq!(ws.root, root.to_string_lossy());
    assert_eq!(snapshot_source(ws), Some(&*root.to_string_lossy()));
    assert_eq!(ws.base_ref.as_deref(), Some(before[0].as_str()));
    assert!(!prepared.started_from_origin);
    assert_ne!(child, root);
    let read = |name: &str| std::fs::read_to_string(child.join(name)).unwrap();
    assert_eq!(read("README.md"), "working\n");
    assert_eq!(read("staged"), "staged\n");
    assert_eq!(read("untracked"), "new\n");
    assert!(!child.join("deleted").exists());
    assert!(!child.join("ignored").exists());

    // The reported accident: a patch applied and files edited in the thread's own folder.
    let patch = dir.path().join("change.patch");
    std::fs::write(
        &patch,
        "--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-working\n+patched\n",
    )
    .unwrap();
    sh(&child, &["apply", patch.to_str().unwrap()]);
    std::fs::write(child.join("untracked"), "changed\n").unwrap();
    sh(&child, &["add", "-A"]);
    sh(&child, &["commit", "-q", "-m", "child work"]);
    assert_eq!(read("README.md"), "patched\n");
    assert_eq!(state(&root), before);
    assert_eq!(snapshot_refs(&root), "");
}

#[tokio::test]
async fn a_clean_source_gives_a_clean_snapshot_of_its_local_commit() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    let prepared = prepare(&Git::default(), &request(dir.path(), &root))
        .await
        .unwrap();
    let child = checkout(&prepared);
    assert_eq!(sh(&child, &["status", "--porcelain"]), "");
    assert_eq!(
        sh(&child, &["rev-parse", "HEAD"]),
        sh(&root, &["rev-parse", "HEAD"])
    );
    assert_eq!(snapshot_refs(&root), "");
}

/// A setup that fails leaves the checkout; Retry continues in it with the changes of the launch,
/// also when the source moved on meanwhile.
#[cfg(unix)]
#[tokio::test]
async fn retry_after_a_failed_setup_keeps_the_captured_changes() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    std::fs::write(
        root.join("goat.json"),
        r#"{"scripts":[{"name":"Setup","command":"test -e ready","runOnWorktreeCreate":true,"async":false}]}"#,
    )
    .unwrap();
    sh(&root, &["add", "goat.json"]);
    sh(&root, &["commit", "-q", "-m", "setup"]);
    let base = sh(&root, &["rev-parse", "HEAD"]);
    dirty(&root);
    let git = Git::default();
    let mut req = request(dir.path(), &root);
    let failure = prepare_without_card(&git, &req).await.unwrap_err();
    assert_eq!(snapshot_refs(&root), "");
    let created = *failure
        .created
        .expect("the failed setup keeps its checkout");
    std::fs::write(Path::new(&created.path).join("ready"), "").unwrap();
    std::fs::write(root.join("README.md"), "changed later\n").unwrap();
    sh(&root, &["commit", "-qam", "source moved on"]);
    req.resume = Some(created.clone());
    let prepared = prepare_without_card(&git, &req).await.unwrap();
    assert_eq!(checkout(&prepared), PathBuf::from(&created.path));
    assert_eq!(prepared.workspace.base_ref.as_deref(), Some(base.as_str()));
    assert_eq!(
        std::fs::read_to_string(Path::new(&created.path).join("README.md")).unwrap(),
        "working\n"
    );
    assert_eq!(snapshot_refs(&root), "");
}

/// A checkout that is gone is captured again, never made without the source's changes.
#[tokio::test]
async fn retry_without_its_checkout_captures_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    dirty(&root);
    let mut req = request(dir.path(), &root);
    req.resume = Some(CreatedCheckout {
        path: dir.path().join("gone").to_string_lossy().into_owned(),
        branch: "goat/gone".into(),
    });
    let prepared = prepare(&Git::default(), &req).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(checkout(&prepared).join("README.md")).unwrap(),
        "working\n"
    );
}

/// A failure after the capture removes its ref, and the saved launch is only asked to record what
/// it knows (the branch and the checkout).
#[tokio::test]
async fn a_failed_attempt_leaves_no_ref_and_never_falls_back_to_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    dirty(&root);
    let before = state(&root);
    let calls = AtomicUsize::new(0);
    let refuse = |progress| {
        assert!(!matches!(
            progress,
            PrepareProgress::SnapshotConsumed { .. }
        ));
        calls.fetch_add(1, Ordering::SeqCst);
        Err(std::io::Error::other("disk full"))
    };
    let failure = prepare_with(&Git::default(), &request(dir.path(), &root), &refuse)
        .await
        .unwrap_err();
    assert!(failure.can_retry);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(snapshot_refs(&root), "");
    assert_eq!(state(&root), before);
}

#[tokio::test]
async fn sources_that_cannot_be_captured_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    // No commit yet.
    let unborn = dir.path().join("unborn");
    std::fs::create_dir_all(&unborn).unwrap();
    sh(&unborn, &["init", "-q", "-b", "main"]);
    let failure = prepare(&Git::default(), &request(dir.path(), &unborn))
        .await
        .unwrap_err();
    assert!(failure.error.contains("snapshot"), "{}", failure.error);

    // A submodule.
    let root = repo(dir.path());
    let library = dir.path().join("library");
    std::fs::create_dir_all(&library).unwrap();
    sh(&library, &["init", "-q", "-b", "main"]);
    sh(&library, &["commit", "-q", "--allow-empty", "-m", "init"]);
    sh(
        &root,
        &[
            "submodule",
            "add",
            "-q",
            library.to_str().unwrap(),
            "library",
        ],
    );
    sh(&root, &["commit", "-q", "-m", "submodule"]);
    let failure = prepare(&Git::default(), &request(dir.path(), &root))
        .await
        .unwrap_err();
    assert!(failure.error.contains("snapshot"), "{}", failure.error);
    assert!(failure.created.is_none());
    assert_eq!(
        sh(&root, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
}

/// Capture stops at a point where the source was read but not yet checked for later changes.
fn pause_capture(root: &Path) -> Arc<crate::worktree::carry::capture::test_hooks::Pause> {
    let pause = Arc::new(crate::worktree::carry::capture::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    crate::worktree::carry::capture::test_hooks::AFTER_ADD
        .lock()
        .unwrap()
        .insert(root.canonicalize().unwrap(), pause.clone());
    pause
}

async fn reached(pause: &crate::worktree::carry::capture::test_hooks::Pause) {
    tokio::time::timeout(std::time::Duration::from_secs(30), pause.ready.notified())
        .await
        .expect("capture reached the pause");
}

/// Another thread saves a file in the source while it is read: the launch starts over by itself and
/// has the new content.
#[tokio::test]
async fn a_source_that_changes_while_it_is_read_is_captured_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    dirty(&root);
    let pause = pause_capture(&root);
    let (git, req) = (Git::default(), request(dir.path(), &root));
    let (prepared, ()) = tokio::join!(prepare(&git, &req), async {
        reached(&pause).await;
        std::fs::write(root.join("README.md"), "saved meanwhile\n").unwrap();
        pause.release.notify_one();
    });
    let child = checkout(&prepared.unwrap());
    assert_eq!(
        std::fs::read_to_string(child.join("README.md")).unwrap(),
        "saved meanwhile\n"
    );
    assert_eq!(snapshot_refs(&root), "");
}

/// A Stop before or during the capture ends the launch there: no branch is planned, no ref stays.
#[tokio::test]
async fn a_stopped_launch_goes_no_further_than_the_capture() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    dirty(&root);
    let (git, req) = (Git::default(), request(dir.path(), &root));
    let went_on = |step| -> std::io::Result<()> { panic!("went on after the stop: {step:?}") };

    let (_stop, stopped) = tokio::sync::watch::channel(true);
    let failure = prepare_cancellable(&git, &req, &went_on, stopped)
        .await
        .unwrap_err();
    assert!(failure.can_retry && failure.created.is_none());

    let pause = pause_capture(&root);
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let (result, ()) = tokio::join!(prepare_cancellable(&git, &req, &went_on, stopped), async {
        reached(&pause).await;
        stop.send_replace(true);
    });
    assert!(result.unwrap_err().created.is_none());
    assert_eq!(snapshot_refs(&root), "");
}

/// `symlinkDirectories` would put the source's own folders inside the copy; a build there would write
/// into the source, unseen by `git status`.
#[cfg(unix)]
#[tokio::test]
async fn configured_directories_are_not_linked_to_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    std::fs::write(root.join(".gitignore"), "ignored\nnode_modules\n").unwrap();
    std::fs::write(
        root.join("goat.json"),
        r#"{"symlinkDirectories":["node_modules"]}"#,
    )
    .unwrap();
    sh(&root, &["add", "."]);
    sh(&root, &["commit", "-q", "-m", "links"]);
    std::fs::create_dir(root.join("node_modules")).unwrap();
    std::fs::write(root.join("node_modules/lib"), "source\n").unwrap();

    // A plain worktree links it, so the setting is live in this fixture.
    let mut plain = request(dir.path(), &root);
    plain.strategy = serde_json::from_value(
        serde_json::json!({ "type": "worktree", "baseRef": "main", "startFromOrigin": false }),
    )
    .unwrap();
    let plain = checkout(&prepare(&Git::default(), &plain).await.unwrap());
    assert!(plain.join("node_modules").is_symlink());

    let child = checkout(
        &prepare(&Git::default(), &request(dir.path(), &root))
            .await
            .unwrap(),
    );
    assert!(!child.join("node_modules").exists());
    std::fs::create_dir(child.join("node_modules")).unwrap();
    std::fs::write(child.join("node_modules/lib"), "child\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("node_modules/lib")).unwrap(),
        "source\n"
    );
}

/// The host's own saved launch: it never names the ref of the attempt, and must not fail on it.
#[tokio::test]
async fn a_saved_launch_records_the_attempt() {
    use crate::worktree::stored_launch::{StoredLaunch, load_launch, record_progress, save_launch};
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    dirty(&root);
    let data = dir.path().join("data");
    let id = goat2_contracts::ThreadId::new("thr_snapshot");
    let req = request(dir.path(), &root);
    let launch = StoredLaunch {
        strategy: req.strategy.clone(),
        extras: PrepareExtras::default(),
        planned_branch: None,
        created: None,
        fork_admission: None,
    };
    save_launch(&data, &id, &launch).unwrap();
    let prepared = prepare_with(&Git::default(), &req, &|step| {
        record_progress(&data, &id, &step)
    })
    .await
    .unwrap();
    let saved = load_launch(&data, &id).unwrap().unwrap();
    assert_eq!(saved.strategy, req.strategy);
    assert_eq!(saved.extras, PrepareExtras::default());
    assert_eq!(
        saved.created.unwrap().path,
        checkout(&prepared).to_string_lossy()
    );
}

/// The branch of an attempt that made no checkout is dropped once the source left its commit.
#[tokio::test]
async fn retry_after_the_source_was_amended_starts_on_a_new_branch() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path());
    sh(&root, &["branch", "goat/planned"]);
    sh(&root, &["commit", "-q", "--amend", "-m", "amended"]);
    let mut req = request(dir.path(), &root);
    req.planned_branch = Some("goat/planned".into());
    let prepared = prepare(&Git::default(), &req).await.unwrap();
    assert_ne!(prepared.workspace.branch.as_deref(), Some("goat/planned"));

    // One that still fits is continued.
    sh(&root, &["branch", "goat/fits"]);
    req.planned_branch = Some("goat/fits".into());
    let prepared = prepare(&Git::default(), &req).await.unwrap();
    assert_eq!(prepared.workspace.branch.as_deref(), Some("goat/fits"));
}

/// Without its saved launch, the card alone still says snapshot: Retry never makes a plain worktree
/// from the origin instead.
#[test]
fn the_card_of_a_snapshot_stands_for_a_snapshot() {
    let strategy: WorkspaceStrategy =
        serde_json::from_value(serde_json::json!({ "type": "snapshot" })).unwrap();
    let mut workspace = initial_workspace(Path::new("/repo"), &strategy);
    assert_eq!(workspace.preparation, Some(WorktreePreparation::Preparing));
    assert!(workspace.managed && workspace.worktree_path.is_none());
    workspace.worktree_path = Some("/wt".into());
    workspace.branch = Some("goat/x".into());
    assert_eq!(strategy_of(&workspace), Some(strategy));
    assert_eq!(snapshot_source(&workspace), Some("/repo"));

    // The note stays within what a card can hold, and only a managed worktree counts.
    let long = snapshot_note(Path::new(&"/é".repeat(3000)));
    let read: WorkspaceNote = serde_json::from_value(serde_json::json!(long)).unwrap();
    assert_eq!(read, long);
    workspace.managed = false;
    assert!(!is_snapshot(&workspace));
}
