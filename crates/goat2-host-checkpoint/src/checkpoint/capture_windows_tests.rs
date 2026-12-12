use std::fs;
use std::path::Path;

use super::{CaptureInput, capture};

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=GOAT QA",
            "-c",
            "user.email=qa@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.quotepath=false",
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
    String::from_utf8(out.stdout).unwrap()
}

#[tokio::test]
async fn combined_snapshot_keeps_staged_case_only_rename_and_unstaged_content() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cwd = root.join("Project 한글 [QA]");
    fs::create_dir(&cwd).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "core.ignoreCase", "true"]);
    git(root, &["config", "core.autocrlf", "false"]);
    fs::write(cwd.join("가 [QA].txt"), "original\n").unwrap();
    fs::write(cwd.join("deleted.txt"), "delete me\n").unwrap();
    fs::write(root.join("sibling.txt"), "outside the snapshot\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "base"]);

    git(&cwd, &["mv", "--", "가 [QA].txt", "intermediate.txt"]);
    git(&cwd, &["mv", "--", "intermediate.txt", "가 [qa].txt"]);
    fs::write(cwd.join("가 [qa].txt"), "unstaged edit\n").unwrap();
    fs::remove_file(cwd.join("deleted.txt")).unwrap();
    fs::write(cwd.join("new.txt"), "untracked\n").unwrap();
    fs::write(root.join("sibling.txt"), "outside edit\n").unwrap();
    let index_before = fs::read(root.join(".git/index")).unwrap();

    let snapshot = capture(CaptureInput {
        cwd: &cwd,
        publish_ref: None,
        message_ref: "uncommitted",
        previous_checkpoint_ref: None,
        run_id: None,
        start_turn: None,
    })
    .await
    .unwrap();

    let names = git(&cwd, &["ls-tree", "-z", "--name-only", &snapshot.tree]);
    let names: Vec<_> = names.split_terminator('\0').collect();
    assert_eq!(names, ["new.txt", "가 [qa].txt"]);
    assert_eq!(
        git(&cwd, &["show", &format!("{}:./가 [qa].txt", snapshot.tree)]),
        "unstaged edit\n"
    );
    assert_eq!(
        git(root, &["show", &format!("{}:sibling.txt", snapshot.tree)]),
        "outside the snapshot\n"
    );
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index_before);
}
