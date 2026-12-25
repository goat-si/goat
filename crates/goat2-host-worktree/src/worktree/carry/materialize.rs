//! Materialize and verify a captured worktree snapshot (v1 `GitWorkspaceSnapshotMaterialize.ts`).

use std::path::{Component, Path};

use super::super::blocking::{self, Stop};
use super::super::git::{Git, GitCommandError, GitFailureReason, GitOptions, STDOUT_CAP, complete};
use super::capture::Snapshot;

const OP: &str = "materialize snapshot";
const HASH_BATCH: usize = 200;

/// One changed path of a raw diff: its new mode and object (`000000` and zeros when deleted).
pub(super) struct Entry {
    pub(super) path: String,
    pub(super) mode: String,
    pub(super) oid: String,
    /// The path did not exist on the old side.
    pub(super) added: bool,
    /// The old side's mode (`000000` when added).
    pub(super) old_mode: String,
}

fn invalid(cwd: &Path, detail: impl Into<String>) -> GitCommandError {
    GitCommandError::new(OP, cwd, GitFailureReason::InvalidInput, detail)
}

fn oid_valid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64)
        && oid
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Parses `git diff --raw -z --no-renames --no-abbrev` (or `diff-tree` with the same options).
/// Gitlinks, renames, copies and paths that are not plain relative components are refused.
pub(super) fn parse_diff(cwd: &Path, bytes: &[u8]) -> Result<Vec<Entry>, GitCommandError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.last() != Some(&0) {
        return Err(invalid(cwd, "Incomplete snapshot diff"));
    }
    let text =
        std::str::from_utf8(bytes).map_err(|_| invalid(cwd, "Snapshot diff is not UTF-8"))?;
    let mut fields = text[..text.len() - 1].split('\0');
    let mut entries = Vec::new();
    while let Some(header) = fields.next() {
        let path = fields
            .next()
            .ok_or_else(|| invalid(cwd, "Incomplete snapshot diff record"))?;
        let parts: Vec<_> = header.strip_prefix(':').unwrap_or("").split(' ').collect();
        if parts.len() != 5
            || !matches!(
                parts[0],
                "000000" | "100644" | "100755" | "120000" | "160000"
            )
            || !matches!(
                parts[1],
                "000000" | "100644" | "100755" | "120000" | "160000"
            )
            || !oid_valid(parts[2])
            || !oid_valid(parts[3])
            || parts[2].len() != parts[3].len()
            || !matches!(parts[4], "A" | "M" | "D" | "T")
            || (parts[0] == "000000") != parts[2].bytes().all(|b| b == b'0')
            || (parts[1] == "000000") != parts[3].bytes().all(|b| b == b'0')
            || (parts[4] == "A") != (parts[0] == "000000")
            || (parts[4] == "D") != (parts[1] == "000000")
            || path.is_empty()
            || !Path::new(path)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(invalid(cwd, "Invalid snapshot diff record"));
        }
        if parts[1] == "160000" || parts[0] == "160000" {
            return Err(invalid(
                cwd,
                format!("Unsupported snapshot mode for {path}"),
            ));
        }
        entries.push(Entry {
            path: path.into(),
            mode: parts[1].into(),
            oid: parts[3].into(),
            added: parts[4] == "A",
            old_mode: parts[0].into(),
        });
    }
    Ok(entries)
}

async fn read_git(git: &Git, cwd: &Path, args: &[&str]) -> Result<Vec<u8>, GitCommandError> {
    let out = git
        .run(
            OP,
            cwd,
            args,
            GitOptions {
                raw_stdout: true,
                ..Default::default()
            },
        )
        .await?;
    complete(OP, cwd, &out)?;
    Ok(out.stdout_bytes)
}

pub async fn materialize_snapshot(
    git: &Git,
    destination: &Path,
    snapshot: &Snapshot,
) -> Result<(), GitCommandError> {
    materialize_commit(
        git,
        destination,
        &snapshot.base_commit,
        &snapshot.commit_oid,
    )
    .await
}

/// Writes the difference between `base` (the destination's clean `HEAD`) and `commit` into the
/// destination's files, leaving the index alone, then checks every written path.
pub async fn materialize_commit(
    git: &Git,
    destination: &Path,
    base: &str,
    commit: &str,
) -> Result<(), GitCommandError> {
    if !oid_valid(base) || !oid_valid(commit) || base.len() != commit.len() {
        return Err(invalid(destination, "Invalid snapshot commit OID"));
    }
    let head = read_git(git, destination, &["rev-parse", "--verify", "HEAD"]).await?;
    if head != format!("{base}\n").as_bytes() {
        return Err(invalid(
            destination,
            "Destination HEAD does not match snapshot base",
        ));
    }
    let status = read_git(
        git,
        destination,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
        ],
    )
    .await?;
    if !status.is_empty() {
        return Err(invalid(destination, "Destination has existing changes"));
    }
    let entries = diff_entries(git, destination, base, commit).await?;
    if entries.is_empty() {
        return Ok(());
    }
    let mut stdin = String::new();
    for entry in &entries {
        stdin.push_str(&entry.path);
        stdin.push('\0');
    }
    let source = format!("--source={commit}");
    let restored = git
        .run(
            OP,
            destination,
            &[
                "--literal-pathspecs",
                "restore",
                &source,
                "--worktree",
                "--ignore-skip-worktree-bits",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            GitOptions {
                stdin: Some(stdin),
                ..Default::default()
            },
        )
        .await?;
    complete(OP, destination, &restored)?;
    verify(git, destination, &entries).await
}

/// The paths `commit` changes against `base`, read in `cwd`'s repository.
pub(super) async fn diff_entries(
    git: &Git,
    cwd: &Path,
    base: &str,
    commit: &str,
) -> Result<Vec<Entry>, GitCommandError> {
    let diff = git
        .run(
            OP,
            cwd,
            &[
                "diff",
                "--raw",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                "--no-abbrev",
                base,
                commit,
                "--",
            ],
            GitOptions {
                max_stdout: Some(STDOUT_CAP),
                raw_stdout: true,
                ..Default::default()
            },
        )
        .await?;
    complete(OP, cwd, &diff)?;
    parse_diff(cwd, &diff.stdout_bytes)
}

/// What an entry of a snapshot is on disk.
enum Found {
    File { executable: bool },
    Link(std::io::Result<std::path::PathBuf>),
    Other,
    Missing(std::io::Error),
    Unreadable(std::io::Error),
}

fn look_at(cwd: &Path, paths: &[String], stop: &Stop) -> std::io::Result<Vec<Found>> {
    #[cfg(test)]
    blocking::step_probe::hit("carried files", cwd);
    let look = |path: &String| {
        let path = cwd.join(path);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => Found::File {
                // Unix exposes executable bits; other platforms cannot reliably check them.
                #[cfg(unix)]
                executable: {
                    use std::os::unix::fs::PermissionsExt;
                    meta.permissions().mode() & 0o111 != 0
                },
                #[cfg(not(unix))]
                executable: false,
            },
            Ok(meta) if meta.file_type().is_symlink() => Found::Link(std::fs::read_link(&path)),
            Ok(_) => Found::Other,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Missing(e),
            Err(e) => Found::Unreadable(e),
        }
    };
    paths
        .iter()
        .map(|path| stop.check().map(|()| look(path)))
        .collect()
}

async fn look(cwd: &Path, paths: Vec<String>) -> Result<Vec<Found>, GitCommandError> {
    let folder = cwd.to_path_buf();
    blocking::bulk(move |stop| look_at(&folder, &paths, stop))
        .await
        .and_then(std::convert::identity)
        .map_err(|e| invalid(cwd, format!("Cannot inspect the snapshot files: {e}")))
}

async fn verify(git: &Git, cwd: &Path, entries: &[Entry]) -> Result<(), GitCommandError> {
    let files: Vec<_> = entries
        .iter()
        .filter(|e| e.mode == "100644" || e.mode == "100755")
        .collect();
    for batch in files.chunks(HASH_BATCH) {
        let mut args = vec!["hash-object", "--"];
        args.extend(batch.iter().map(|e| e.path.as_str()));
        let output = read_git(git, cwd, &args).await?;
        let text = std::str::from_utf8(&output).map_err(|_| invalid(cwd, "Invalid hash output"))?;
        if !text.ends_with('\n') {
            return Err(invalid(cwd, "Incomplete hash output"));
        }
        let hashes: Vec<_> = text.lines().collect();
        if hashes.len() != batch.len() {
            return Err(invalid(cwd, "Unexpected hash output count"));
        }
        let found = look(cwd, batch.iter().map(|e| e.path.clone()).collect()).await?;
        for ((entry, hash), found) in batch.iter().zip(hashes).zip(found) {
            let executable = match found {
                Found::File { executable } => Some(executable),
                Found::Link(_) | Found::Other => None,
                Found::Missing(e) | Found::Unreadable(e) => {
                    return Err(invalid(cwd, format!("Cannot inspect {}: {e}", entry.path)));
                }
            };
            if executable.is_none() || hash != entry.oid {
                return Err(invalid(
                    cwd,
                    format!("{} does not match snapshot", entry.path),
                ));
            }
            if cfg!(unix) && executable != Some(entry.mode == "100755") {
                return Err(invalid(
                    cwd,
                    format!("{} has the wrong executable bits", entry.path),
                ));
            }
        }
    }
    let others: Vec<_> = entries
        .iter()
        .filter(|e| e.mode != "100644" && e.mode != "100755")
        .collect();
    let found = look(cwd, others.iter().map(|e| e.path.clone()).collect()).await?;
    for (entry, found) in others.into_iter().zip(found) {
        match entry.mode.as_str() {
            "000000" => match found {
                Found::Missing(_) => {}
                Found::Unreadable(e) => {
                    return Err(invalid(cwd, format!("Cannot inspect {}: {e}", entry.path)));
                }
                _ => return Err(invalid(cwd, format!("{} should be deleted", entry.path))),
            },
            "120000" => {
                let link = match found {
                    Found::Link(link) => link,
                    Found::Missing(e) | Found::Unreadable(e) => Err(e),
                    // No link: the system says so.
                    Found::File { .. } | Found::Other => std::fs::read_link(cwd.join(&entry.path)),
                }
                .map_err(|e| invalid(cwd, format!("Cannot read link {}: {e}", entry.path)))?;
                let expected = read_git(git, cwd, &["cat-file", "blob", &entry.oid]).await?;
                #[cfg(unix)]
                let actual = {
                    use std::os::unix::ffi::OsStrExt;
                    link.as_os_str().as_bytes().to_vec()
                };
                #[cfg(not(unix))]
                let actual = link
                    .to_str()
                    .ok_or_else(|| invalid(cwd, "Invalid symlink target"))?
                    .as_bytes()
                    .to_vec();
                if actual != expected {
                    return Err(invalid(
                        cwd,
                        format!("{} has the wrong link target", entry.path),
                    ));
                }
            }
            _ => {
                return Err(invalid(
                    cwd,
                    format!("Unsupported snapshot mode for {}", entry.path),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::carry::capture::capture_snapshot;
    use std::fs;

    async fn git(cwd: &Path, args: &[&str]) -> Vec<u8> {
        read_git(&Git::default(), cwd, args).await.unwrap()
    }

    async fn repo() -> tempfile::TempDir {
        let scratch = std::env::home_dir()
            .unwrap()
            .join(".cache/goat2/scratch/materialize");
        fs::create_dir_all(&scratch).unwrap();
        let dir = tempfile::Builder::new()
            .prefix("repo-")
            .tempdir_in(scratch)
            .unwrap();
        git(dir.path(), &["init", "-q"]).await;
        git(dir.path(), &["config", "user.name", "test"]).await;
        git(
            dir.path(),
            &["config", "user.email", "test@example.invalid"],
        )
        .await;
        fs::write(dir.path().join("modified"), b"base").unwrap();
        fs::write(dir.path().join("deleted"), b"base").unwrap();
        git(dir.path(), &["add", "."]).await;
        git(dir.path(), &["commit", "-qm", "base"]).await;
        dir
    }

    async fn destination(root: &Path, parent: &Path, base: &str) -> std::path::PathBuf {
        let dest = parent.join("destination");
        git(
            root,
            &["worktree", "add", "--detach", dest.to_str().unwrap(), base],
        )
        .await;
        dest
    }

    #[tokio::test]
    async fn materialize_changes_and_preserves_source() {
        let dir = repo().await;
        let root = dir.path();
        fs::write(root.join("modified"), b"changed").unwrap();
        git(root, &["add", "modified"]).await;
        fs::write(root.join("modified"), b"final").unwrap();
        fs::remove_file(root.join("deleted")).unwrap();
        fs::write(root.join("added"), b"new").unwrap();
        fs::write(root.join("binary"), [0, 255, 1]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            fs::write(root.join("executable"), b"#!/bin/sh\n").unwrap();
            fs::set_permissions(root.join("executable"), fs::Permissions::from_mode(0o755))
                .unwrap();
            symlink("modified", root.join("link")).unwrap();
        }
        let status = git(
            root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        )
        .await;
        let index = fs::read(root.join(".git/index")).unwrap();
        let head = git(root, &["rev-parse", "HEAD"]).await;
        let mut snapshot = capture_snapshot(&Git::default(), root).await.unwrap();
        // Keep the worktree outside the source so it does not change source status.
        let dest_parent = tempfile::Builder::new()
            .prefix("dest-")
            .tempdir_in(root.parent().unwrap())
            .unwrap();
        let dest = destination(root, dest_parent.path(), &snapshot.base_commit).await;
        materialize_snapshot(&Git::default(), &dest, &snapshot)
            .await
            .unwrap();
        blocking::step_probe::assert_off_this_thread("carried files", &dest);
        assert_eq!(fs::read(dest.join("modified")).unwrap(), b"final");
        assert_eq!(fs::read(dest.join("added")).unwrap(), b"new");
        assert_eq!(fs::read(dest.join("binary")).unwrap(), [0, 255, 1]);
        assert!(!dest.join("deleted").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(
                fs::metadata(dest.join("executable"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o111,
                0
            );
            assert_eq!(
                fs::read_link(dest.join("link")).unwrap(),
                Path::new("modified")
            );
        }
        assert_eq!(
            git(
                root,
                &["status", "--porcelain=v1", "-z", "--untracked-files=all"]
            )
            .await,
            status
        );
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
        assert_eq!(git(root, &["rev-parse", "HEAD"]).await, head);
        assert_eq!(fs::read(root.join("modified")).unwrap(), b"final");
        snapshot.cleanup().await.unwrap();
    }

    #[tokio::test]
    async fn materialize_clean_snapshot_is_noop() {
        let dir = repo().await;
        let mut snapshot = capture_snapshot(&Git::default(), dir.path()).await.unwrap();
        let dest_parent = tempfile::Builder::new()
            .prefix("dest-")
            .tempdir_in(dir.path().parent().unwrap())
            .unwrap();
        let dest = dest_parent.path().join("destination");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                "--detach",
                dest.to_str().unwrap(),
                &snapshot.base_commit,
            ],
        )
        .await;
        let before = git(&dest, &["status", "--porcelain=v1", "-z"]).await;
        materialize_snapshot(&Git::default(), &dest, &snapshot)
            .await
            .unwrap();
        assert_eq!(
            git(&dest, &["status", "--porcelain=v1", "-z"]).await,
            before
        );
        assert_eq!(fs::read(dest.join("modified")).unwrap(), b"base");
        snapshot.cleanup().await.unwrap();
    }

    #[tokio::test]
    async fn materialize_refuses_dirty_destination() {
        let dir = repo().await;
        fs::write(dir.path().join("modified"), b"snapshot").unwrap();
        let mut snapshot = capture_snapshot(&Git::default(), dir.path()).await.unwrap();
        let dest_parent = tempfile::Builder::new()
            .prefix("dest-")
            .tempdir_in(dir.path().parent().unwrap())
            .unwrap();
        let dest = dest_parent.path().join("destination");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                "--detach",
                dest.to_str().unwrap(),
                &snapshot.base_commit,
            ],
        )
        .await;
        fs::write(dest.join("modified"), b"keep me").unwrap();
        let error = materialize_snapshot(&Git::default(), &dest, &snapshot)
            .await
            .unwrap_err();
        assert_eq!(error.reason, GitFailureReason::InvalidInput);
        assert_eq!(fs::read(dest.join("modified")).unwrap(), b"keep me");
        snapshot.cleanup().await.unwrap();
    }

    #[tokio::test]
    async fn materialize_verify_rejects_mismatched_content_and_deletion() {
        let dir = repo().await;
        let oid = String::from_utf8(git(dir.path(), &["hash-object", "modified"]).await).unwrap();
        let entry = Entry {
            path: "modified".into(),
            mode: "100644".into(),
            oid: oid.trim().into(),
            added: false,
            old_mode: "100644".into(),
        };
        verify(&Git::default(), dir.path(), &[entry]).await.unwrap();
        fs::write(dir.path().join("modified"), b"wrong").unwrap();
        let entry = Entry {
            path: "modified".into(),
            mode: "100644".into(),
            oid: oid.trim().into(),
            added: false,
            old_mode: "100644".into(),
        };
        assert!(verify(&Git::default(), dir.path(), &[entry]).await.is_err());
        let deleted = Entry {
            path: "modified".into(),
            mode: "000000".into(),
            oid: "0".repeat(40),
            added: false,
            old_mode: "100644".into(),
        };
        assert!(
            verify(&Git::default(), dir.path(), &[deleted])
                .await
                .is_err()
        );
    }
}
