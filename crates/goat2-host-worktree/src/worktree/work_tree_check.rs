//! Whether a project's folder is in a git work tree, for the new-thread options of every project.
//!
//! Git decides. Its answer is kept while the `.git` it was decided from stays as it was, so asking for
//! the options again starts no git. This only chooses what a picker offers; it guards nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use goat2_host_kit::coalesce::Coalescer;

use super::git::{Git, GitOptions};

/// Bounds what the evidence does not show (a changed include file, a repository further up).
const KEPT_FOR: Duration = Duration::from_secs(60);
const KEPT_MAX: usize = 256;

/// The folder as it really is, and the nearest `.git` at or above it.
#[derive(Clone, PartialEq, Eq)]
struct Evidence {
    folder: PathBuf,
    dot_git: Option<(PathBuf, DotGit)>,
}

#[derive(Clone, PartialEq, Eq)]
enum DotGit {
    /// Whether it has a `HEAD` (git passes over a folder without one), and its config's time and size.
    Folder(bool, Option<(Option<SystemTime>, u64)>),
    File(String),
    Link(PathBuf),
    Unreadable,
}

struct Kept {
    at: Instant,
    evidence: Evidence,
    inside: bool,
}

static KEPT: LazyLock<Mutex<HashMap<PathBuf, Kept>>> = LazyLock::new(Default::default);
static CHECKS: LazyLock<Coalescer<PathBuf, bool>> = LazyLock::new(Default::default);

fn dot_git(path: &Path) -> Option<DotGit> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let read = if meta.is_symlink() {
        std::fs::read_link(path).ok().map(DotGit::Link)
    } else if meta.is_dir() {
        let config = std::fs::metadata(path.join("config"));
        Some(DotGit::Folder(
            path.join("HEAD").exists(),
            config.ok().map(|c| (c.modified().ok(), c.len())),
        ))
    } else {
        super::git_link_file::read(path).ok().map(DotGit::File)
    };
    Some(read.unwrap_or(DotGit::Unreadable))
}

/// `None` when the folder is gone.
fn evidence(root: &Path) -> Option<Evidence> {
    let folder = std::fs::canonicalize(root).ok()?;
    let dot_git = folder.ancestors().find_map(|dir| {
        let path = dir.join(".git");
        dot_git(&path).map(|found| (path, found))
    });
    Some(Evidence { folder, dot_git })
}

/// Whether `root` is in a git work tree. A folder that cannot be checked (removed, unmounted, not
/// answering) is in none.
pub async fn in_work_tree(root: &Path) -> bool {
    let root = root.to_path_buf();
    CHECKS
        .run(root.clone(), move || async move { check(&root).await })
        .await
}

async fn check(root: &Path) -> bool {
    let probed = root.to_path_buf();
    let Ok(Some(evidence)) = super::fs_gate::probe(root, move || evidence(&probed)).await else {
        return false;
    };
    if let Some(kept) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).get(root)
        && kept.at.elapsed() < KEPT_FOR
        && kept.evidence == evidence
    {
        return kept.inside;
    }
    let answer = Git::default()
        .run(
            "new_thread_options",
            root,
            &["rev-parse", "--is-inside-work-tree"],
            GitOptions {
                allow_non_zero_exit: true,
                timeout: Some(Duration::from_secs(10)),
                ..Default::default()
            },
        )
        .await;
    let Ok(out) = answer else {
        return false;
    };
    let inside = out.success() && out.stdout.trim() == "true";
    // A refusal although there is a `.git` (not trusted, damaged) can end without a change to it.
    if out.success() || evidence.dot_git.is_none() {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if kept.len() >= KEPT_MAX {
            kept.retain(|_, k| k.at.elapsed() < KEPT_FOR);
            if kept.len() >= KEPT_MAX {
                kept.clear();
            }
        }
        let at = Instant::now();
        kept.insert(
            root.to_path_buf(),
            Kept {
                at,
                evidence,
                inside,
            },
        );
    }
    inside
}

#[cfg(test)]
mod tests {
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

    /// The answer for `root` and how many git processes it took.
    async fn ask(root: &Path) -> (bool, usize) {
        let before = spawn_log::under(root).len();
        let inside = in_work_tree(root).await;
        (inside, spawn_log::under(root).len() - before)
    }

    #[tokio::test]
    async fn an_unchanged_folder_is_checked_once_and_a_changed_one_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let sub = root.join("packages/app");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(ask(&sub).await, (false, 1));
        assert_eq!(ask(&sub).await, (false, 0));
        // A repository above the folder appears.
        sh(&root, &["init", "-q"]);
        assert_eq!(ask(&sub).await, (true, 1));
        assert_eq!(ask(&sub).await, (true, 0));
        // Its config says it has no work tree.
        sh(&root, &["config", "core.bare", "true"]);
        assert_eq!(ask(&sub).await, (false, 1));
        std::fs::remove_dir_all(root.join(".git")).unwrap();
        assert_eq!(ask(&sub).await, (false, 1));
    }

    #[tokio::test]
    async fn a_linked_worktree_is_kept_and_a_damaged_one_is_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let (main, linked) = (dir.path().join("main"), dir.path().join("linked"));
        std::fs::create_dir(&main).unwrap();
        sh(&main, &["init", "-q"]);
        sh(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let path = linked.to_str().unwrap();
        sh(&main, &["worktree", "add", "-q", "--detach", path]);
        assert_eq!(ask(&linked).await, (true, 1));
        assert_eq!(ask(&linked).await, (true, 0));
        std::fs::write(linked.join(".git"), "gitdir: ../gone\n").unwrap();
        assert_eq!(ask(&linked).await, (false, 1));
        assert_eq!(ask(&linked).await, (false, 1));
    }

    #[tokio::test]
    async fn a_missing_folder_is_in_no_work_tree() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(ask(&dir.path().join("gone")).await, (false, 0));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_named_pipe_is_never_waited_on() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join(".git");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: a valid path inside this test's own folder.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(matches!(dot_git(&pipe), Some(DotGit::Unreadable)));
        let answer = ask(dir.path()).await;
        // Opened for both directions, a pipe opens at once and lets a stuck reader go.
        drop(std::fs::File::options().read(true).write(true).open(&pipe));
        // Neither dot_git() nor Git::run waits on the FIFO, and git_admin_guard refuses it before
        // spawning git.
        assert_eq!(answer, (false, 0));
    }

    #[tokio::test]
    async fn callers_at_the_same_time_share_one_check() {
        let dir = tempfile::tempdir().unwrap();
        sh(dir.path(), &["init", "-q"]);
        let answers = futures_util::future::join_all((0..8).map(|_| in_work_tree(dir.path())));
        assert_eq!(answers.await, [true; 8]);
        assert_eq!(spawn_log::under(dir.path()).len(), 1);
    }
}
