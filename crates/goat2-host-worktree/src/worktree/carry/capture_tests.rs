use super::*;

fn git(dir: &Path, args: &[&str]) -> Vec<u8> {
    let out = goat2_host_testkit::git()
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}
fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["config", "user.name", "test"]);
    git(
        dir.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    std::fs::write(dir.path().join("tracked"), b"base").unwrap();
    std::fs::write(dir.path().join("deleted"), b"delete").unwrap();
    std::fs::write(dir.path().join(".gitignore"), b"ignored\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "base"]);
    dir
}
#[tokio::test]
async fn capture_refuses_tracked_edits_during_capture() {
    let dir = repo();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let pause = std::sync::Arc::new(super::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    super::test_hooks::AFTER_ADD
        .lock()
        .unwrap()
        .insert(root.clone(), pause.clone());
    let running = {
        let root = root.clone();
        tokio::spawn(async move { capture_snapshot(&Git::default(), &root).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), pause.ready.notified())
        .await
        .expect("capture reached the post-add boundary");
    std::fs::write(root.join("tracked"), b"edited during capture").unwrap();
    std::fs::remove_file(root.join("deleted")).unwrap();
    let status_before = git(&root, &["status", "--porcelain=v2", "-z"]);
    pause.release.notify_one();
    let error = running
        .await
        .unwrap()
        .err()
        .expect("concurrent edits must be refused");
    assert_eq!(
        error.detail,
        "The uncommitted changes changed during snapshot capture. Retry the fork."
    );
    assert_eq!(
        git(&root, &["status", "--porcelain=v2", "-z"]),
        status_before
    );
    assert_eq!(
        std::fs::read(root.join("tracked")).unwrap(),
        b"edited during capture"
    );
    assert!(!root.join("deleted").exists());
    assert!(
        git(
            &root,
            &["for-each-ref", "--format=%(refname)", "refs/goat/snapshots"]
        )
        .is_empty()
    );
}
#[cfg(unix)]
#[tokio::test]
async fn skips_untracked_nested_repository_and_socket() {
    let dir = repo();
    let root = dir.path();
    let nested = root.join("inner");
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-q"]);
    let _socket = std::os::unix::net::UnixListener::bind(root.join("socket")).unwrap();
    std::fs::write(root.join("keep"), "included").unwrap();
    let mut snapshot = capture_snapshot(&Git::default(), root).await.unwrap();
    let tree = git(root, &["ls-tree", "--name-only", &snapshot.commit_oid]);
    let tree = String::from_utf8(tree).unwrap();
    assert!(tree.contains("keep") && !tree.contains("inner") && !tree.contains("socket"));
    snapshot.cleanup().await.unwrap();
}

#[tokio::test]
async fn snapshot_overrides_local_diff_configuration() {
    let dir = repo();
    for (key, value) in [
        ("core.pager", "cat"),
        ("diff.external", ""),
        ("diff.noprefix", "false"),
        ("diff.mnemonicPrefix", "false"),
        ("diff.submodule", "short"),
        ("core.longpaths", "true"),
    ] {
        git(dir.path(), &["config", key, "local"]);
        let got = run(
            &Git::default(),
            dir.path(),
            &["config", "--get", key],
            GitOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(got.stdout_bytes, format!("{value}\n").as_bytes(), "{key}");
    }
}

#[tokio::test]
async fn captures_disk_state_without_changing_source() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("tracked"), b"staged").unwrap();
    git(root, &["add", "tracked"]);
    std::fs::write(root.join("tracked"), b"final").unwrap();
    std::fs::remove_file(root.join("deleted")).unwrap();
    std::fs::write(root.join("untracked"), [0, 255, 1]).unwrap();
    std::fs::write(root.join("ignored"), b"ignored").unwrap();
    std::fs::write(root.join("ignored-staged"), b"initial").unwrap();
    std::fs::write(root.join(".gitignore"), b"ignored*\n").unwrap();
    git(root, &["add", "-f", "ignored-staged"]);
    std::fs::write(root.join("ignored-staged"), b"final ignored").unwrap();
    let index = std::fs::read(root.join(".git/index")).unwrap();
    let head = git(root, &["rev-parse", "HEAD"]);
    let mut snap = capture_snapshot(&Git::default(), root).await.unwrap();
    assert_eq!(
        git(root, &["show", &format!("{}:tracked", snap.commit_oid)]),
        b"final"
    );
    assert_eq!(
        git(root, &["show", &format!("{}:untracked", snap.commit_oid)]),
        [0, 255, 1]
    );
    assert_eq!(
        git(
            root,
            &["show", &format!("{}:ignored-staged", snap.commit_oid)]
        ),
        b"final ignored"
    );
    let names = git(root, &["ls-tree", "-r", "--name-only", &snap.commit_oid]);
    assert!(
        !names
            .split(|b| *b == b'\n')
            .any(|p| p == b"deleted" || p == b"ignored")
    );
    assert_eq!(std::fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    snap.cleanup().await.unwrap();
    assert!(
        !goat2_host_testkit::git()
            .current_dir(root)
            .args(["show-ref", "--verify", "--quiet", &snap.ref_name])
            .status()
            .unwrap()
            .success()
    );
}
#[tokio::test]
async fn clean_snapshot_and_compare_and_swap_cleanup() {
    let dir = repo();
    let root = dir.path();
    let mut snap = capture_snapshot(&Git::default(), root).await.unwrap();
    assert_eq!(
        git(
            root,
            &["rev-parse", &format!("{}^{{tree}}", snap.commit_oid)]
        ),
        git(root, &["rev-parse", "HEAD^{tree}"])
    );
    git(
        root,
        &[
            "update-ref",
            &snap.ref_name,
            &snap.base_commit,
            &snap.commit_oid,
        ],
    );
    assert!(snap.cleanup().await.is_err());
    assert_eq!(
        git(root, &["rev-parse", &snap.ref_name]),
        git(root, &["rev-parse", "HEAD"])
    );
}
#[tokio::test]
async fn published_snapshot_handoff_validates_ref_and_parent() {
    let dir = repo();
    let root = dir.path();
    let runner = Git::default();
    let snapshot = capture_snapshot(&runner, root).await.unwrap();
    let base = snapshot.base_commit.clone();
    let oid = snapshot.commit_oid.clone();
    let name = snapshot.into_published();
    let mut loaded = Snapshot::load_published(&runner, root, &name, &oid)
        .await
        .unwrap();
    assert_eq!(loaded.base_commit, base);
    assert_eq!(loaded.commit_oid, oid);
    loaded.cleanup().await.unwrap();
    assert!(
        Snapshot::load_published(&runner, root, &name, &oid)
            .await
            .is_err()
    );
    assert!(
        Snapshot::load_published(&runner, root, "refs/heads/main", &oid)
            .await
            .is_err()
    );

    // The initial commit has no parent; loading it must refuse without deleting the ref.
    let invalid_ref = "refs/goat/snapshots/fork-invalid-parent";
    let head = String::from_utf8(git(root, &["rev-parse", "HEAD"])).unwrap();
    git(root, &["update-ref", invalid_ref, head.trim()]);
    assert!(
        Snapshot::load_published(&runner, root, invalid_ref, head.trim())
            .await
            .is_err()
    );
    assert!(
        goat2_host_testkit::git()
            .current_dir(root)
            .args(["show-ref", "--verify", "--quiet", invalid_ref])
            .status()
            .unwrap()
            .success()
    );
    git(root, &["update-ref", "-d", invalid_ref, head.trim()]);
}
#[cfg(unix)]
#[tokio::test]
async fn refuses_non_utf8_paths() {
    use std::os::unix::ffi::OsStrExt;
    let dir = repo();
    // APFS (macOS) refuses non-UTF-8 file names itself (EILSEQ, os error 92), so such a path cannot
    // exist there and there is nothing to refuse; the case is real on Linux filesystems.
    match std::fs::write(
        dir.path().join(std::ffi::OsStr::from_bytes(b"invalid\xff")),
        b"x",
    ) {
        Ok(()) => {}
        Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(92) => return,
        Err(e) => panic!("fixture write failed: {e}"),
    }
    assert!(capture_snapshot(&Git::default(), dir.path()).await.is_err());
}
