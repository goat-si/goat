//! The restore safety gate (part 2-02 §3.2): a checkpoint file restore or redo rewrites a whole
//! working tree, so it runs only in a git worktree the thread owns alone. GOAT 1 checks the same at
//! admission and again inside the rollback (`apps/server/src/orchestration-v2/CheckpointRestoreSafety.ts:12-90`
//! `isCheckpointRestoreIsolated`, `CheckpointRollbackService.ts:248,333,343` @ 916b5ccc1b2): the
//! thread needs a worktree that is its folder, and no other thread's folder may hold it or sit
//! inside it. The host glue gathers the facts from the thread store and calls [check_isolation]
//! when the request arrives; the service calls it again under the restore's locks, then checks the
//! folder itself with git ([check_linked_worktree_top]).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use goat2_contracts::{
    CheckpointRestoreAlternative, CheckpointRestoreRefusal, CheckpointRestoreRefusalReason,
    ThreadId,
};

use super::git::{Git, GitError};
use super::overlaps;

/// Conflicting threads named in one refusal.
pub const CONFLICTING_THREADS_MAX: usize = 20;
/// Conflicting paths named in one refusal.
pub const CONFLICTING_PATHS_MAX: usize = 50;

/// The gate a restore re-runs under its locks (the host's [check_isolation] over fresh cards plus
/// its busy check). `Err` refuses before any workspace file changes.
pub type RestoreGate = Box<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<(), CheckpointRestoreRefusal>> + Send>>
        + Send
        + Sync,
>;

/// The restoring thread, from its card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreSubject {
    pub thread_id: ThreadId,
    /// The worktree the thread owns (worktree mode, a worktree path, preparation ready); `None`
    /// for a local folder.
    pub worktree: Option<PathBuf>,
    /// The folder the thread works in (its resolved folder).
    pub cwd: PathBuf,
}

/// Another thread's folders (its worktree, workspace root, resolved and engine folders).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherThreadFolders {
    pub thread_id: ThreadId,
    /// Workspace or live-runtime folders: conflict when equal, ancestor, or descendant of the
    /// restoring worktree.
    pub folders: Vec<PathBuf>,
    /// Engine folders of an idle card without a workspace binding: conflict when equal to or
    /// inside the restoring worktree, without letting an idle home-folder thread block every
    /// worktree nested under `$HOME`.
    pub descendant_only_folders: Vec<PathBuf>,
}

/// The folder's canonical path; a folder that does not exist resolves through its nearest
/// existing parent (so `/tmp/x` and `/private/tmp/x` compare equal on macOS). `None` when the
/// folder does not answer in time (fail closed: it may be any folder).
pub async fn canonical_folder(path: &Path) -> Option<PathBuf> {
    let probe = path.to_path_buf();
    goat2_engine_api::fs_gate::probe(path, move || nearest_canonical(&probe))
        .await
        .ok()
}

fn nearest_canonical(path: &Path) -> PathBuf {
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut at = path;
    loop {
        if let Ok(canonical) = std::fs::canonicalize(at) {
            return rest
                .iter()
                .rev()
                .fold(canonical, |acc, part| acc.join(part));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                at = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// A refusal with the two ways forward every gate refusal names.
pub fn refusal(reason: CheckpointRestoreRefusalReason, message: &str) -> CheckpointRestoreRefusal {
    CheckpointRestoreRefusal {
        reason,
        message: message.to_owned(),
        conflicting_thread_ids: Vec::new(),
        conflicting_paths: Vec::new(),
        alternatives: vec![
            CheckpointRestoreAlternative::TranscriptOnlyRewind,
            CheckpointRestoreAlternative::IsolatedWorktreeFork,
        ],
        expected_plan_hash: None,
        actual_plan_hash: None,
    }
}

pub(crate) const NOT_ISOLATED_MESSAGE: &str = "File restore needs this thread's own isolated worktree. Rewind the conversation without restoring files, or fork into a new worktree and restore there.";
pub(crate) const SHARED_MESSAGE: &str = "File restore needs an isolated worktree, and another thread uses this folder or a folder around it. Rewind the conversation without restoring files, or fork into a new worktree and restore there.";
pub(crate) const UNRESPONSIVE_MESSAGE: &str = "A workspace folder did not answer, so this restore cannot tell whether another thread shares this worktree. Try again, or rewind the conversation without restoring files.";

/// The gate: refuses unless `subject` owns a worktree that is its folder and no other thread's
/// folder is that worktree, holds it or sits inside it. A folder that does not answer refuses.
pub async fn check_isolation(
    subject: &RestoreSubject,
    others: &[OtherThreadFolders],
) -> Result<(), CheckpointRestoreRefusal> {
    let not_isolated = || {
        refusal(
            CheckpointRestoreRefusalReason::NotIsolatedWorktree,
            NOT_ISOLATED_MESSAGE,
        )
    };
    let Some(worktree) = subject.worktree.as_deref() else {
        return Err(not_isolated());
    };
    if worktree.as_os_str().is_empty() || subject.cwd.as_os_str().is_empty() {
        return Err(not_isolated());
    }
    let (Some(worktree), Some(cwd)) = (
        canonical_folder(worktree).await,
        canonical_folder(&subject.cwd).await,
    ) else {
        return Err(refusal(
            CheckpointRestoreRefusalReason::SharedWorkspace,
            UNRESPONSIVE_MESSAGE,
        ));
    };
    if worktree != cwd {
        return Err(not_isolated());
    }
    let mut conflicting: Vec<ThreadId> = Vec::new();
    let mut unresponsive = false;
    for other in others {
        if other.thread_id == subject.thread_id {
            continue;
        }
        let mut hit = false;
        for folder in &other.folders {
            if folder.as_os_str().is_empty() {
                continue;
            }
            match canonical_folder(folder).await {
                Some(key) if !overlaps(&key, &worktree) => {}
                Some(_) => {
                    conflicting.push(other.thread_id.clone());
                    hit = true;
                    break;
                }
                None => {
                    unresponsive = true;
                    conflicting.push(other.thread_id.clone());
                    hit = true;
                    break;
                }
            }
        }
        if !hit {
            for folder in &other.descendant_only_folders {
                if folder.as_os_str().is_empty() {
                    continue;
                }
                match canonical_folder(folder).await {
                    Some(key) if !key.starts_with(&worktree) => {}
                    Some(_) => {
                        conflicting.push(other.thread_id.clone());
                        break;
                    }
                    None => {
                        unresponsive = true;
                        conflicting.push(other.thread_id.clone());
                        break;
                    }
                }
            }
        }
    }
    if conflicting.is_empty() {
        return Ok(());
    }
    conflicting.sort();
    conflicting.dedup();
    conflicting.truncate(CONFLICTING_THREADS_MAX);
    let message = if unresponsive {
        UNRESPONSIVE_MESSAGE
    } else {
        SHARED_MESSAGE
    };
    let mut shared = refusal(CheckpointRestoreRefusalReason::SharedWorkspace, message);
    shared.conflicting_thread_ids = conflicting;
    Err(shared)
}

/// The execution half of the gate that needs no thread store: `cwd` is the top level of a linked
/// git worktree (its git dir is not the common dir), not a main checkout or a folder inside one.
pub async fn check_linked_worktree_top(cwd: &Path) -> Result<(), CheckpointRestoreRefusal> {
    let not_isolated = || {
        refusal(
            CheckpointRestoreRefusalReason::NotIsolatedWorktree,
            NOT_ISOLATED_MESSAGE,
        )
    };
    let out = match Git::new(
        cwd,
        [
            "-c",
            "core.fsmonitor=false",
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
        ],
    )
    .env("GIT_OPTIONAL_LOCKS", "0")
    .allow_nonzero()
    .run()
    .await
    {
        Ok(out) if out.code == 0 => out,
        Ok(_) | Err(GitError::Exit { .. }) => return Err(not_isolated()),
        Err(_) => {
            return Err(refusal(
                CheckpointRestoreRefusalReason::SharedWorkspace,
                UNRESPONSIVE_MESSAGE,
            ));
        }
    };
    let text = out.text();
    let lines: Vec<&str> = text.lines().collect();
    let [top, git_dir, common_dir] = lines.as_slice() else {
        return Err(not_isolated());
    };
    let (Some(top), Some(cwd), Some(git_dir), Some(common_dir)) = (
        canonical_folder(Path::new(top)).await,
        canonical_folder(cwd).await,
        canonical_folder(Path::new(git_dir)).await,
        canonical_folder(Path::new(common_dir)).await,
    ) else {
        return Err(refusal(
            CheckpointRestoreRefusalReason::SharedWorkspace,
            UNRESPONSIVE_MESSAGE,
        ));
    };
    if top != cwd || git_dir == common_dir {
        return Err(not_isolated());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subject(worktree: Option<&Path>, cwd: &Path) -> RestoreSubject {
        RestoreSubject {
            thread_id: ThreadId::from("me"),
            worktree: worktree.map(Path::to_path_buf),
            cwd: cwd.to_path_buf(),
        }
    }

    fn other(id: &str, folders: &[&Path]) -> OtherThreadFolders {
        OtherThreadFolders {
            thread_id: ThreadId::from(id),
            folders: folders.iter().map(|f| f.to_path_buf()).collect(),
            descendant_only_folders: Vec::new(),
        }
    }

    #[tokio::test]
    async fn a_local_folder_or_a_worktree_that_is_not_the_folder_is_not_isolated() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        let refused = check_isolation(&subject(None, &wt), &[]).await.unwrap_err();
        assert_eq!(
            refused.reason,
            CheckpointRestoreRefusalReason::NotIsolatedWorktree
        );
        assert_eq!(
            refused.alternatives,
            vec![
                CheckpointRestoreAlternative::TranscriptOnlyRewind,
                CheckpointRestoreAlternative::IsolatedWorktreeFork
            ]
        );
        let refused = check_isolation(&subject(Some(&wt), &wt.join("sub")), &[])
            .await
            .unwrap_err();
        assert_eq!(
            refused.reason,
            CheckpointRestoreRefusalReason::NotIsolatedWorktree
        );
        check_isolation(&subject(Some(&wt), &wt), &[])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_same_folder_a_parent_or_a_child_of_another_thread_shares_and_a_sibling_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("repo").join("wt");
        std::fs::create_dir_all(wt.join("inner")).unwrap();
        std::fs::create_dir_all(dir.path().join("repo").join("sibling")).unwrap();
        let me = subject(Some(&wt), &wt);
        let cases: [(&Path, bool); 5] = [
            (&wt, true),
            (&dir.path().join("repo"), true),
            (&wt.join("inner"), true),
            (&wt.join("not-created-yet"), true),
            (&dir.path().join("repo").join("sibling"), false),
        ];
        for (folder, shares) in cases {
            let result = check_isolation(&me, &[other("t2", &[folder])]).await;
            assert_eq!(result.is_err(), shares, "{}", folder.display());
            if let Err(refused) = result {
                assert_eq!(
                    refused.reason,
                    CheckpointRestoreRefusalReason::SharedWorkspace
                );
                assert_eq!(refused.conflicting_thread_ids, vec![ThreadId::from("t2")]);
            }
        }
        // The thread itself and empty folders never conflict.
        check_isolation(&me, &[other("me", &[&wt]), other("t3", &[Path::new("")])])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_symlinked_path_to_the_worktree_is_the_same_folder() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let link = dir.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&wt, &link).unwrap();
        #[cfg(windows)]
        crate::checkpoint::restore_plan_tests::junction(&wt, &link);
        let refused = check_isolation(&subject(Some(&wt), &wt), &[other("t2", &[&link.join("x")])])
            .await
            .unwrap_err();
        assert_eq!(
            refused.reason,
            CheckpointRestoreRefusalReason::SharedWorkspace
        );
    }
}
