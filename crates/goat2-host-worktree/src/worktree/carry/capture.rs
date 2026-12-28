//! Strict fork snapshot, adapted from v1 `ThreadForkWorkspace.ts:258-323` and
//! `GitVcsDriver.ts:862-1489`. Objects are written directly to the shared object store;
//! unlike v1's private object publication, failed captures can leave unreachable objects.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::super::git::{Git, GitCommandError, GitFailureReason, GitOptions, GitOutput, complete};

const OP: &str = "capture snapshot";
const PATH_CAP: usize = 16 * 1024 * 1024;

fn invalid(cwd: &Path, detail: impl Into<String>) -> GitCommandError {
    GitCommandError::new(OP, cwd, GitFailureReason::InvalidInput, detail)
}

async fn run(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    mut opts: GitOptions<'_>,
) -> Result<GitOutput, GitCommandError> {
    opts.max_stdout = Some(PATH_CAP);
    opts.raw_stdout = true;
    let out = git.run(OP, cwd, args, opts).await?;
    complete(OP, cwd, &out)?;
    Ok(out)
}

fn line(cwd: &Path, out: &GitOutput) -> Result<String, GitCommandError> {
    let bytes = out
        .stdout_bytes
        .strip_suffix(b"\n")
        .unwrap_or(&out.stdout_bytes);
    let s =
        std::str::from_utf8(bytes).map_err(|_| invalid(cwd, "Git returned non-UTF-8 output"))?;
    if s.is_empty() || s.contains(['\0', '\n', '\r']) {
        return Err(invalid(cwd, "Git returned an invalid result"));
    }
    Ok(s.to_owned())
}

fn records(cwd: &Path, bytes: &[u8]) -> Result<Vec<String>, GitCommandError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.last() != Some(&0) {
        return Err(invalid(cwd, "Git returned an incomplete path list"));
    }
    bytes[..bytes.len() - 1]
        .split(|b| *b == 0)
        .map(|p| {
            let p =
                std::str::from_utf8(p).map_err(|_| invalid(cwd, "Non-UTF-8 path in snapshot"))?;
            if p.is_empty() {
                return Err(invalid(cwd, "Empty path in snapshot"));
            }
            Ok(p.to_owned())
        })
        .collect()
}

struct TempIndex(PathBuf);
impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.as_os_str().to_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock));
    }
}

/// Owns the ref until explicit cleanup or best-effort cleanup on drop.
pub struct Snapshot {
    pub base_commit: String,
    pub commit_oid: String,
    pub ref_name: String,
    git: Git,
    root: PathBuf,
    armed: bool,
}

impl Snapshot {
    /// Keep the published ref owned by its durable launch across cancellation.
    pub fn retain(&mut self) {
        self.armed = false;
    }
    /// Transfer cleanup responsibility to the launch preparation that receives this ref.
    pub fn into_published(mut self) -> String {
        self.armed = false;
        self.ref_name.clone()
    }

    /// Reclaim a published snapshot without reading the source worktree again.
    pub async fn load_published(
        git: &Git,
        root: &Path,
        ref_name: &str,
        expected_oid: &str,
    ) -> Result<Self, GitCommandError> {
        if !ref_name.starts_with("refs/goat/snapshots/fork-")
            || ref_name == "refs/goat/snapshots/fork-"
        {
            return Err(invalid(root, "Invalid published snapshot ref"));
        }
        run(
            git,
            root,
            &["check-ref-format", ref_name],
            GitOptions::default(),
        )
        .await?;
        let symbolic = run(
            git,
            root,
            &["symbolic-ref", "--quiet", ref_name],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await?;
        if symbolic.success() || symbolic.exit_code != Some(1) {
            return Err(invalid(root, "Published snapshot ref must be direct"));
        }
        let oid = line(
            root,
            &run(
                git,
                root,
                &["rev-parse", "--verify", "--end-of-options", ref_name],
                GitOptions::default(),
            )
            .await?,
        )?;
        if oid != expected_oid {
            return Err(invalid(
                root,
                "Fork snapshot ref no longer matches its recorded identity.",
            ));
        }
        let kind = line(
            root,
            &run(git, root, &["cat-file", "-t", &oid], GitOptions::default()).await?,
        )?;
        if kind != "commit" {
            return Err(invalid(root, "Published snapshot ref must name a commit"));
        }
        let mut snapshot = Self {
            base_commit: String::new(),
            commit_oid: oid,
            ref_name: ref_name.to_owned(),
            git: git.clone(),
            root: root.to_owned(),
            armed: false,
        };
        let inspected = async {
            let commit = run(
                git,
                root,
                &["cat-file", "-p", &snapshot.commit_oid],
                GitOptions::default(),
            )
            .await?;
            let headers = commit
                .stdout_bytes
                .split(|b| *b == b'\n')
                .take_while(|line| !line.is_empty());
            let parents: Vec<_> = headers
                .filter_map(|line| line.strip_prefix(b"parent "))
                .collect();
            if parents.len() != 1 {
                return Err(invalid(
                    root,
                    "Published snapshot must have exactly one parent",
                ));
            }
            let parent = std::str::from_utf8(parents[0])
                .map_err(|_| invalid(root, "Invalid snapshot parent"))?;
            if !matches!(parent.len(), 40 | 64)
                || !parent
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Err(invalid(root, "Invalid snapshot parent"));
            }
            run(
                git,
                root,
                &["cat-file", "-e", &format!("{parent}^{{commit}}")],
                GitOptions::default(),
            )
            .await?;
            Ok(parent.to_owned())
        }
        .await;
        match inspected {
            Ok(base) => {
                snapshot.base_commit = base;
                snapshot.armed = true;
                Ok(snapshot)
            }
            Err(error) => Err(error),
        }
    }

    pub async fn cleanup(&mut self) -> Result<(), GitCommandError> {
        if self.armed {
            run(
                &self.git,
                &self.root,
                &["update-ref", "-d", &self.ref_name, &self.commit_oid],
                GitOptions::default(),
            )
            .await?;
            self.armed = false;
        }
        Ok(())
    }
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        if self.armed
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let git = self.git.clone();
            let root = self.root.clone();
            let name = self.ref_name.clone();
            let oid = self.commit_oid.clone();
            handle.spawn(async move {
                let _ = run(
                    &git,
                    &root,
                    &["update-ref", "-d", &name, &oid],
                    GitOptions::default(),
                )
                .await;
            });
        }
    }
}

pub async fn capture_snapshot(git: &Git, source: &Path) -> Result<Snapshot, GitCommandError> {
    // Shared hold for the capture (lane E, removal claim ordering): a cleanup never moves the
    // source while it is read, and a capture never starts in a source being removed.
    let _hold = crate::worktree::lease::try_share(source).map_err(|reason| {
        GitCommandError::new(OP, source, GitFailureReason::WorkspaceBusy, reason)
    })?;
    capture_held(git, source).await
}

/// [capture_snapshot] for a caller that already has the source to itself: its lease keeps every other
/// user out, so no shared hold is taken (the lease would refuse it).
pub async fn capture_snapshot_leased(
    git: &Git,
    source: &Path,
    _lease: &crate::worktree::lease::WorkspaceLease,
) -> Result<Snapshot, GitCommandError> {
    capture_held(git, source).await
}

/// A directory record from ls-files can represent an entire embedded checkout.
/// Do not let a directory pathspec recursively stage anything beneath it.
fn carry_file(root: &Path, name: &str) -> Result<bool, GitCommandError> {
    let path = root.join(name);
    let meta = std::fs::symlink_metadata(&path)
        .map_err(|_| invalid(root, "Cannot inspect an untracked entry"))?;
    if !meta.is_file() && !meta.is_symlink() {
        return Ok(false);
    }
    for dir in path.ancestors().skip(1).take_while(|p| *p != root) {
        match std::fs::symlink_metadata(dir.join(".git")) {
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(invalid(root, "Cannot check for a nested repository")),
        }
    }
    Ok(true)
}

async fn stage_worktree(
    git: &Git,
    root: &Path,
    cfg: &[&str],
    env: &[(String, String)],
) -> Result<(), GitCommandError> {
    let opts = || GitOptions {
        env: env.to_vec(),
        ..Default::default()
    };
    let mut update = cfg.to_vec();
    update.extend(["add", "-u", "--", "."]);
    run(git, root, &update, opts()).await?;
    let others = run(
        git,
        root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        opts(),
    )
    .await?;
    let mut stdin = String::new();
    for name in records(root, &others.stdout_bytes)? {
        if carry_file(root, &name)? {
            stdin.push_str(&name);
            stdin.push('\0');
        } else {
            tracing::warn!("Skipping nested repository or special file during snapshot capture");
        }
    }
    if !stdin.is_empty() {
        let mut add = vec!["--literal-pathspecs"];
        add.extend(cfg);
        add.extend(["add", "--pathspec-from-file=-", "--pathspec-file-nul"]);
        run(
            git,
            root,
            &add,
            GitOptions {
                stdin: Some(stdin),
                ..opts()
            },
        )
        .await?;
    }
    Ok(())
}

async fn capture_held(git: &Git, source: &Path) -> Result<Snapshot, GitCommandError> {
    let root = line(
        source,
        &run(
            git,
            source,
            &["rev-parse", "--show-toplevel"],
            GitOptions::default(),
        )
        .await?,
    )?;
    let root = std::fs::canonicalize(&root)
        .map_err(|e| invalid(source, format!("Cannot resolve repository root: {e}")))?;
    let head = line(
        &root,
        &run(
            git,
            &root,
            &["rev-parse", "--verify", "HEAD^{commit}"],
            GitOptions::default(),
        )
        .await?,
    )?;
    let common = line(
        &root,
        &run(
            git,
            &root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            GitOptions::default(),
        )
        .await?,
    )?;
    let sparse = run(
        git,
        &root,
        &["config", "--bool", "core.sparseCheckout"],
        GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )
    .await?;
    if sparse.success() && line(&root, &sparse)? == "true" {
        return Err(invalid(
            &root,
            "Sparse checkouts are not supported for snapshots",
        ));
    }
    if !sparse.success() && sparse.exit_code != Some(1) {
        return Err(invalid(
            &root,
            "Cannot determine sparse checkout configuration",
        ));
    }
    let unmerged = run(git, &root, &["ls-files", "-u", "-z"], GitOptions::default()).await?;
    if !records(&root, &unmerged.stdout_bytes)?.is_empty() {
        return Err(invalid(&root, "Unmerged index entries cannot be captured"));
    }
    let indexed = run(
        git,
        &root,
        &["ls-files", "--stage", "-z"],
        GitOptions::default(),
    )
    .await?;
    for entry in records(&root, &indexed.stdout_bytes)? {
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| invalid(&root, "Invalid index entry"))?;
        if path.is_empty() || meta.starts_with("160000 ") {
            return Err(invalid(&root, "Gitlinks cannot be captured"));
        }
    }
    let additions = run(
        git,
        &root,
        &[
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "--diff-filter=A",
            "-z",
            &head,
            "--",
        ],
        GitOptions::default(),
    )
    .await?;
    let deleted = run(
        git,
        &root,
        &["ls-files", "--deleted", "-z"],
        GitOptions::default(),
    )
    .await?;
    let deleted: HashSet<_> = records(&root, &deleted.stdout_bytes)?.into_iter().collect();
    let additions: Vec<_> = records(&root, &additions.stdout_bytes)?
        .into_iter()
        .filter(|p| !deleted.contains(p))
        .collect();
    let temp =
        TempIndex(Path::new(&common).join(format!("goat-fork-index-{}", uuid::Uuid::new_v4())));
    let index = temp
        .0
        .to_str()
        .ok_or_else(|| invalid(&root, "Non-UTF-8 temporary index path"))?
        .to_owned();
    let env = vec![
        ("GIT_INDEX_FILE".into(), index),
        ("GIT_AUTHOR_NAME".into(), "GOAT".into()),
        ("GIT_AUTHOR_EMAIL".into(), "checkpoint@goat.invalid".into()),
        ("GIT_COMMITTER_NAME".into(), "GOAT".into()),
        (
            "GIT_COMMITTER_EMAIL".into(),
            "checkpoint@goat.invalid".into(),
        ),
    ];
    let cfg = [
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.splitIndex=false",
        "-c",
        "splitIndex.sharedIndexExpire=never",
    ];
    let mut args = cfg.to_vec();
    args.extend(["read-tree", "--reset", &head]);
    run(
        git,
        &root,
        &args,
        GitOptions {
            env: env.clone(),
            ..Default::default()
        },
    )
    .await?;
    if !additions.is_empty() {
        let mut args = vec!["--literal-pathspecs"];
        args.extend(cfg);
        args.extend(["add", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"]);
        run(
            git,
            &root,
            &args,
            GitOptions {
                env: env.clone(),
                stdin: Some(format!("{}\0", additions.join("\0"))),
                ..Default::default()
            },
        )
        .await?;
    }
    stage_worktree(git, &root, &cfg, &env).await?;
    #[cfg(test)]
    {
        let pause = test_hooks::AFTER_ADD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&root);
        if let Some(pause) = pause {
            pause.ready.notify_one();
            pause.release.notified().await;
        }
    }
    let mut args = cfg.to_vec();
    args.push("write-tree");
    let tree = line(
        &root,
        &run(
            git,
            &root,
            &args,
            GitOptions {
                env: env.clone(),
                ..Default::default()
            },
        )
        .await?,
    )?;
    let listing = run(
        git,
        &root,
        &["ls-tree", "-r", "-z", &tree],
        GitOptions::default(),
    )
    .await?;
    let mut paths = HashSet::new();
    for entry in records(&root, &listing.stdout_bytes)? {
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| invalid(&root, "Invalid tree entry"))?;
        if !meta.starts_with("100644 blob ")
            && !meta.starts_with("100755 blob ")
            && !meta.starts_with("120000 blob ")
        {
            return Err(invalid(
                &root,
                "Gitlinks or invalid tree entries cannot be captured",
            ));
        }
        if path.is_empty() {
            return Err(invalid(&root, "Empty tree path"));
        }
        paths.insert(path.to_owned());
    }
    let ref_name = format!("refs/goat/snapshots/fork-{}", uuid::Uuid::new_v4());
    let message = format!("goat snapshot ref={ref_name}");
    let commit = line(
        &root,
        &run(
            git,
            &root,
            &["commit-tree", &tree, "-p", &head, "-m", &message],
            GitOptions {
                env: env.clone(),
                ..Default::default()
            },
        )
        .await?,
    )?;
    let current = line(
        &root,
        &run(
            git,
            &root,
            &["rev-parse", "--verify", "HEAD^{commit}"],
            GitOptions::default(),
        )
        .await?,
    )?;
    if current != head {
        return Err(invalid(&root, "HEAD changed during snapshot"));
    }
    let mut snapshot = Snapshot {
        base_commit: head.clone(),
        commit_oid: commit.clone(),
        ref_name,
        git: git.clone(),
        root: root.clone(),
        armed: true,
    };
    let transaction = format!(
        "start\nverify HEAD {head}\ncreate {} {commit}\nprepare\ncommit\n",
        snapshot.ref_name
    );
    run(
        git,
        &root,
        &["update-ref", "--stdin"],
        GitOptions {
            stdin: Some(transaction),
            ..Default::default()
        },
    )
    .await?;
    let after = run(
        git,
        &root,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
        ],
        GitOptions::default(),
    )
    .await?;
    if records(&root, &after.stdout_bytes)?
        .iter()
        .any(|p| !paths.contains(p) && carry_file(&root, p).unwrap_or(true))
    {
        snapshot.cleanup().await?;
        return Err(invalid(
            &root,
            "The uncommitted changes changed during snapshot capture. Retry the fork.",
        ));
    }
    let verified = verify_source_tree(git, &root, &head, &tree, &env).await;
    match verified {
        Ok(true) => {}
        Ok(false) => {
            snapshot.cleanup().await?;
            return Err(invalid(
                &root,
                "The uncommitted changes changed during snapshot capture. Retry the fork.",
            ));
        }
        Err(mut error) => {
            if snapshot.cleanup().await.is_err() {
                error
                    .detail
                    .push_str(" Snapshot cleanup failed; cleanup will be retried.");
            }
            return Err(error);
        }
    }
    Ok(snapshot)
}

/// Rebuild the captured tree from a fresh view of the source in the private index. Status on
/// both sides detects index or path-set changes while the tree pass checks file contents, modes
/// and deletions. Git's optional index writes are disabled by the runner.
async fn verify_source_tree(
    git: &Git,
    root: &Path,
    head: &str,
    expected_tree: &str,
    env: &[(String, String)],
) -> Result<bool, GitCommandError> {
    let status_args = [
        "-c",
        "core.fsmonitor=false",
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=all",
    ];
    let before = run(git, root, &status_args, GitOptions::default())
        .await?
        .stdout_bytes;
    let added = run(
        git,
        root,
        &[
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "--diff-filter=A",
            "-z",
            head,
            "--",
        ],
        GitOptions::default(),
    )
    .await?;
    let deleted = run(
        git,
        root,
        &["ls-files", "--deleted", "-z"],
        GitOptions::default(),
    )
    .await?;
    let deleted: HashSet<_> = records(root, &deleted.stdout_bytes)?.into_iter().collect();
    let added: Vec<_> = records(root, &added.stdout_bytes)?
        .into_iter()
        .filter(|p| !deleted.contains(p))
        .collect();
    let cfg = [
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.splitIndex=false",
        "-c",
        "splitIndex.sharedIndexExpire=never",
    ];
    let mut reset = cfg.to_vec();
    reset.extend(["read-tree", "--reset", head]);
    run(
        git,
        root,
        &reset,
        GitOptions {
            env: env.to_vec(),
            ..Default::default()
        },
    )
    .await?;
    if !added.is_empty() {
        let mut add = vec!["--literal-pathspecs"];
        add.extend(cfg);
        add.extend(["add", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"]);
        run(
            git,
            root,
            &add,
            GitOptions {
                env: env.to_vec(),
                stdin: Some(format!("{}\0", added.join("\0"))),
                ..Default::default()
            },
        )
        .await?;
    }
    stage_worktree(git, root, &cfg, env).await?;
    let mut write = cfg.to_vec();
    write.push("write-tree");
    let tree = line(
        root,
        &run(
            git,
            root,
            &write,
            GitOptions {
                env: env.to_vec(),
                ..Default::default()
            },
        )
        .await?,
    )?;
    let after = run(git, root, &status_args, GitOptions::default())
        .await?
        .stdout_bytes;
    let actual_head = line(
        root,
        &run(
            git,
            root,
            &["rev-parse", "--verify", "HEAD^{commit}"],
            GitOptions::default(),
        )
        .await?,
    )?;
    Ok(before == after && tree == expected_tree && actual_head == head)
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::{
        collections::HashMap,
        path::PathBuf,
        sync::{Arc, LazyLock, Mutex},
    };
    pub(crate) struct Pause {
        pub ready: tokio::sync::Notify,
        pub release: tokio::sync::Notify,
    }
    pub(crate) static AFTER_ADD: LazyLock<Mutex<HashMap<PathBuf, Arc<Pause>>>> =
        LazyLock::new(Default::default);
}

#[cfg(test)]
mod tests {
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
}

#[cfg(test)]
mod isolation_tests {
    use super::*;
    #[tokio::test]
    async fn snapshot_apply_uses_explicit_whitespace_policy() {
        let dir = tempfile::tempdir().unwrap();
        let git = Git::default();
        for args in [
            &["init", "-q"][..],
            &["config", "apply.whitespace", "error"],
        ] {
            git.run(OP, dir.path(), args, GitOptions::default())
                .await
                .unwrap();
        }
        let patch = "diff --git a/name b/name\nnew file mode 100644\n--- /dev/null\n+++ b/name\n@@ -0,0 +1 @@\n+trailing \n";
        run(
            &git,
            dir.path(),
            &["apply", "-"],
            GitOptions {
                stdin: Some(patch.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("name")).unwrap(),
            b"trailing \n"
        );
    }
}
