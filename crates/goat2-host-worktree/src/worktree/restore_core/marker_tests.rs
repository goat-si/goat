//! Where a project's restore markers live, and that finding it for a status starts no git.

use super::*;
use crate::worktree::git::spawn_log;

fn sh(cwd: &Path, args: &[&str]) {
    let done = goat2_host_testkit::git()
        .args(args)
        .current_dir(cwd)
        .status()
        .unwrap();
    assert!(done.success(), "git {args:?}");
}

/// A repository and a linked worktree of it.
fn linked(dir: &Path) -> (PathBuf, PathBuf) {
    let (main, linked) = (dir.join("main"), dir.join("linked"));
    std::fs::create_dir(&main).unwrap();
    sh(&main, &["init", "-q", "-b", "main"]);
    sh(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let path = linked.to_str().unwrap();
    sh(&main, &["worktree", "add", "-q", "--detach", path]);
    (main, linked)
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap()
}

#[tokio::test]
async fn a_linked_worktree_status_starts_no_git() {
    let dir = tempfile::tempdir().unwrap();
    let (main, project) = linked(dir.path());
    let (git, data) = (Git::default(), dir.path().join("data"));
    let worktree = dir.path().join("thread");
    let path = worktree.to_str().unwrap();
    sh(&project, &["worktree", "add", "-q", "--detach", path]);

    let pending = pending_marked(&git, &data, &worktree, Some(&project)).await;
    let status = spawn_log::under(dir.path()).len();
    println!("git processes: workspace status of a linked project {status}");
    assert!(!pending);
    assert_eq!(status, 0, "the status started git");

    let state = RestorePendingState {
        restored_from: PendingRestoredFrom::Base,
        head_sha: "a".repeat(40),
        snapshot_sha: None,
        snapshot_ref: None,
        applied: None,
    };
    write_pending(&git, &data, &worktree, Some(&project), &state)
        .await
        .unwrap();
    // The marker is in the repository's own git folder, where the main checkout finds it too.
    let shared = main.join(".git").join(MARKER_FILENAME);
    assert!(shared.join(marker_filename(&worktree)).is_file());
    for root in [&project, &main] {
        assert!(pending_marked(&git, &data, &worktree, Some(root)).await);
    }
    clear_pending(&git, &data, &worktree, Some(&project))
        .await
        .unwrap();
    assert!(!pending_marked(&git, &data, &worktree, Some(&main)).await);
}

#[tokio::test]
async fn the_common_folder_read_from_files_is_the_one_git_names() {
    let dir = tempfile::tempdir().unwrap();
    let (main, project) = linked(dir.path());
    let relative = dir.path().join("relative");
    std::fs::create_dir(&relative).unwrap();
    std::fs::write(
        relative.join(".git"),
        "gitdir: ../main/.git/worktrees/linked\n",
    )
    .unwrap();
    // No commondir file: the folder the .git file names is the whole repository.
    let separate = dir.path().join("separate");
    let store = dir.path().join("store");
    let flag = format!("--separate-git-dir={}", store.display());
    sh(
        dir.path(),
        &["init", "-q", &flag, separate.to_str().unwrap()],
    );
    let git = Git::default();
    for (root, common) in [
        (&project, main.join(".git")),
        (&relative, main.join(".git")),
        (&separate, store),
    ] {
        let asked = git_text(
            &git,
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            QUICK_TIMEOUT,
        )
        .await
        .unwrap();
        assert_eq!(real(Path::new(&asked)), real(&common));
        let before = spawn_log::under(root).len();
        let read = common_git_dir(&git, root, Some(root)).await.unwrap();
        assert_eq!(real(&read), real(&common));
        assert_eq!(spawn_log::under(root).len(), before, "{}", root.display());
    }
}

#[tokio::test]
async fn files_that_name_no_repository_leave_the_answer_to_git() {
    let dir = tempfile::tempdir().unwrap();
    let (_, project) = linked(dir.path());
    let git = Git::default();
    std::fs::create_dir(dir.path().join("empty")).unwrap();
    for text in ["gitdir: ../empty\n", "gitdir: ../gone\n", "gitdir:\n", "x"] {
        std::fs::write(project.join(".git"), text).unwrap();
        let before = spawn_log::under(&project).len();
        assert_eq!(
            common_git_dir(&git, &project, Some(&project)).await,
            None,
            "{text:?}"
        );
        assert_eq!(spawn_log::under(&project).len(), before + 1, "{text:?}");
    }
}

/// Runs `read` on a thread of its own: a named pipe that is opened and waited on would never answer.
/// Then lets a stuck reader of `pipe` go.
#[cfg(unix)]
fn answers<T: Send + 'static>(pipe: &Path, read: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (done, answer) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || done.send(read()));
    let answer = answer.recv_timeout(Duration::from_secs(5)).ok();
    // Opened for both directions, a pipe opens at once and gives the reader its end.
    let writer = std::fs::File::options().read(true).write(true).open(pipe);
    drop(writer);
    let _ = reader.join();
    answer
}

#[cfg(unix)]
#[test]
fn a_named_pipe_is_never_waited_on() {
    let dir = tempfile::tempdir().unwrap();
    let (_, project) = linked(dir.path());
    let admin = dir.path().join("main/.git/worktrees/linked");
    for pipe in [admin.join("commondir"), project.join(".git")] {
        std::fs::remove_file(&pipe).unwrap();
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: a valid path inside this test's own folder.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let root = project.clone();
        let read = answers(&pipe, move || {
            (common_dir_from_files(&root), legacy_marker(&root).is_some())
        });
        let (common, _) = read.unwrap_or_else(|| panic!("{} blocks", pipe.display()));
        assert_eq!(common, None);
    }
}

#[test]
fn an_oversized_link_file_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let (main, project) = linked(dir.path());
    let admin = main.join(".git/worktrees/linked");
    let padded = format!("gitdir: {}{}", admin.display(), "\n".repeat(1 << 20));
    std::fs::write(project.join(".git"), padded).unwrap();
    assert_eq!(common_dir_from_files(&project), None);
}
