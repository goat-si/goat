//! The destination side of a pack handoff. The pack is indexed and checked in a quarantine object
//! folder (the repository's own store is only read), and only the objects of the checked range
//! enter the repository. Then the carried work is checked out in a fresh worktree or a clean
//! checkout; what a failed restore created (worktree, branch, files) is taken back, and every git
//! command that runs after `HEAD` or the files moved uses a profile read after the move.

use std::path::{Path, PathBuf};

use super::{
    HANDOFF_STAGING_TTL, HandoffError, HandoffManifest, HandoffRefusal, MAX_HANDOFF_PACK_BYTES, OP,
    PACK_TIMEOUT, SensitivePathPolicy, VerifiedPack, commit_exists, git_answer, hardening, invalid,
    run_git, single_line, validate,
};
use crate::worktree::carry::materialize;
use crate::worktree::git::{Git, GitOptions, WORKTREE_ADD_STALL, complete};

/// The checked range packs again to about the size it arrived in; this bounds what enters the
/// repository's store (deltas may come out a little differently).
const MAX_ADMITTED_PACK_BYTES: usize = 2 * MAX_HANDOFF_PACK_BYTES;
const QUARANTINE_PREFIX: &str = "incoming-handoff-";

/// Where the carried work lands on the destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreTarget {
    /// A new worktree of `repository` at `path` (absolute, not existing yet) on a new branch;
    /// the repository's own checkouts are not touched, whatever their state.
    FreshWorktree {
        repository: PathBuf,
        path: PathBuf,
        branch: String,
    },
    /// The checkout itself switches to a new branch at the carried tip: refused with
    /// [`HandoffRefusal::DestinationDirty`] when it has any change.
    InPlace { worktree: PathBuf, branch: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReceipt {
    pub worktree: PathBuf,
    pub branch: String,
    pub tip: String,
    pub snapshot: String,
}

fn slow<'a>() -> GitOptions<'a> {
    GitOptions {
        stall: Some(WORKTREE_ADD_STALL),
        ..Default::default()
    }
}

/// Unpacks a verified pack into the destination repository and checks out the carried work.
pub async fn restore_pack(
    git: &Git,
    pack: &VerifiedPack,
    target: RestoreTarget,
    policy: &SensitivePathPolicy,
) -> Result<RestoreReceipt, HandoffError> {
    let manifest = pack.manifest();
    manifest.validate()?;
    let whole = pack.clone();
    crate::worktree::blocking::off_worker(move || whole.verify())
        .await
        .map_err(|e| HandoffError::new(HandoffRefusal::Failed, e.to_string()))??;
    let (cwd, branch, checkout) = match &target {
        RestoreTarget::FreshWorktree {
            repository,
            path,
            branch,
        } => (repository.as_path(), branch.as_str(), path.as_path()),
        RestoreTarget::InPlace { worktree, branch } => {
            (worktree.as_path(), branch.as_str(), worktree.as_path())
        }
    };
    let hardened = hardening::harden(git, cwd, &[]).await?;
    let run = &hardened.run;
    let object_format = single_line(run, cwd, &["rev-parse", "--show-object-format"]).await?;
    if object_format != manifest.object_format {
        return Err(invalid(format!(
            "The destination repository uses {object_format} object ids; the pack uses {}.",
            manifest.object_format
        )));
    }
    for prerequisite in &manifest.prerequisites {
        if !commit_exists(run, cwd, prerequisite).await? {
            return Err(HandoffError::new(
                HandoffRefusal::NoCommonAncestor,
                format!(
                    "The destination repository lacks commit {prerequisite} the carried work starts from; fetch the project first."
                ),
            ));
        }
    }
    check_new_branch(run, cwd, branch).await?;
    hardening::refuse_includes_inside(run, cwd, checkout).await?;
    let hold: Box<dyn std::any::Any + Send> = match &target {
        RestoreTarget::FreshWorktree { path, .. } => {
            if !path.is_absolute() || path.to_str().is_none() {
                return Err(invalid("The new worktree path must be absolute UTF-8."));
            }
            if std::fs::symlink_metadata(path).is_ok() {
                return Err(invalid(format!("{} already exists.", path.display())));
            }
            Box::new(crate::worktree::lease::try_lease(path).ok_or_else(|| {
                HandoffError::new(
                    HandoffRefusal::WorkspaceBusy,
                    "Another worktree is being created or removed there.",
                )
            })?)
        }
        RestoreTarget::InPlace { worktree, .. } => {
            let hold = crate::worktree::lease::try_restore(worktree)
                .map_err(|reason| HandoffError::new(HandoffRefusal::WorkspaceBusy, reason))?;
            ensure_clean_checkout(run, worktree).await?;
            Box::new(hold)
        }
    };
    {
        let quarantine = Quarantine::create(run, cwd).await?;
        let checked = hardening::harden(git, cwd, &quarantine.env()).await?;
        unpack(&checked, cwd, pack, policy).await?;
        admit(&checked, &hardened, cwd, manifest).await?;
    }
    let restored = match &target {
        RestoreTarget::FreshWorktree {
            repository, path, ..
        } => restore_fresh(git, run, repository, path, branch, manifest).await,
        RestoreTarget::InPlace { worktree, .. } => {
            restore_in_place(git, run, worktree, branch, manifest).await
        }
    };
    drop(hold);
    let worktree = restored?;
    Ok(RestoreReceipt {
        worktree,
        branch: branch.to_owned(),
        tip: manifest.tip.clone(),
        snapshot: manifest.snapshot.clone(),
    })
}

/// A folder for the pack's objects while they are checked, inside the repository's object store
/// (which stays readable to git as an alternate), removed with everything in it when dropped.
/// `GIT_QUARANTINE_PATH` makes git refuse ref updates meanwhile.
struct Quarantine {
    dir: String,
    objects: String,
}

impl Quarantine {
    async fn create(run: &Git, cwd: &Path) -> Result<Self, HandoffError> {
        let common = single_line(
            run,
            cwd,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await?;
        let objects = format!("{common}/objects");
        let separator = if cfg!(windows) { ';' } else { ':' };
        if objects.contains([separator, '"', '\n']) {
            return Err(invalid(
                "The repository's object folder cannot hold a quarantine.",
            ));
        }
        sweep_quarantines(Path::new(&objects));
        let dir = format!("{objects}/{QUARANTINE_PREFIX}{}", uuid::Uuid::new_v4());
        std::fs::create_dir(&dir).map_err(|e| {
            HandoffError::new(
                HandoffRefusal::Failed,
                format!("Cannot create a quarantine object folder: {e}"),
            )
        })?;
        Ok(Self { dir, objects })
    }

    fn env(&self) -> Vec<(String, String)> {
        vec![
            ("GIT_OBJECT_DIRECTORY".to_owned(), self.dir.clone()),
            (
                "GIT_ALTERNATE_OBJECT_DIRECTORIES".to_owned(),
                self.objects.clone(),
            ),
            ("GIT_QUARANTINE_PATH".to_owned(), self.dir.clone()),
        ]
    }
}

impl Drop for Quarantine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Removes quarantine folders a crashed restore left (older than the staging TTL, so one in use
/// by another restore is left alone).
fn sweep_quarantines(objects: &Path) {
    let Ok(entries) = std::fs::read_dir(objects) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let stale = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(QUARANTINE_PREFIX))
            && entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| {
                now.duration_since(at)
                    .is_ok_and(|age| age > HANDOFF_STAGING_TTL)
            });
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Indexes the pack into the quarantine (checked by git's fsck) and checks the carried commits:
/// their shape, their tie to the prerequisites, secret paths and symlinks.
async fn unpack(
    checked: &hardening::Hardened,
    cwd: &Path,
    pack: &VerifiedPack,
    policy: &SensitivePathPolicy,
) -> Result<(), HandoffError> {
    let manifest = pack.manifest();
    let max_input = format!("--max-input-size={MAX_HANDOFF_PACK_BYTES}");
    run_git(
        &checked.validate,
        cwd,
        &[
            "index-pack",
            "--stdin",
            "--fix-thin",
            "--strict",
            &max_input,
        ],
        GitOptions {
            stdin_bytes: Some(pack.bytes().to_vec()),
            timeout: Some(PACK_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .map_err(|e| invalid(format!("The pack was refused: {}", e.detail)))?;
    for oid in [&manifest.tip, &manifest.snapshot] {
        if single_line(&checked.validate, cwd, &["cat-file", "-t", oid]).await? != "commit" {
            return Err(invalid("The pack's tip or snapshot is not a commit."));
        }
    }
    if commit_parents(&checked.validate, cwd, &manifest.snapshot).await? != [manifest.tip.clone()] {
        return Err(invalid(
            "The snapshot commit must have the tip as its only parent.",
        ));
    }
    for prerequisite in &manifest.prerequisites {
        if !git_answer(
            &checked.validate,
            cwd,
            &["merge-base", "--is-ancestor", prerequisite, &manifest.tip],
        )
        .await?
        {
            return Err(invalid(
                "A prerequisite is not part of the carried history.",
            ));
        }
    }
    let links = validate::check_range(
        &checked.validate,
        cwd,
        &manifest.snapshot,
        &manifest.prerequisites,
        policy,
    )
    .await?;
    validate::check_symlinks(
        &checked.validate,
        cwd,
        &[&manifest.tip, &manifest.snapshot],
        &links,
    )
    .await
}

/// Moves the objects of the checked range (the snapshot's history minus the prerequisites) from
/// the quarantine into the repository: packed again there (thin, against the repository's own
/// objects) and indexed into the store. Anything else the sender put in the pack stays behind.
async fn admit(
    checked: &hardening::Hardened,
    hardened: &hardening::Hardened,
    cwd: &Path,
    manifest: &HandoffManifest,
) -> Result<(), HandoffError> {
    let mut revs = format!("{}\n", manifest.snapshot);
    for prerequisite in &manifest.prerequisites {
        revs.push_str(&format!("^{prerequisite}\n"));
    }
    let out = checked
        .validate
        .run(
            OP,
            cwd,
            &[
                "pack-objects",
                "--stdout",
                "--revs",
                "--thin",
                "--delta-base-offset",
                "-q",
            ],
            GitOptions {
                stdin: Some(revs),
                raw_stdout: true,
                max_stdout: Some(MAX_ADMITTED_PACK_BYTES),
                timeout: Some(PACK_TIMEOUT),
                ..Default::default()
            },
        )
        .await?;
    if out.stdout_truncated {
        return Err(HandoffError::new(
            HandoffRefusal::PackTooLarge,
            format!("The carried history packs to more than {MAX_ADMITTED_PACK_BYTES} bytes here."),
        ));
    }
    complete(OP, cwd, &out)?;
    let max_input = format!("--max-input-size={MAX_ADMITTED_PACK_BYTES}");
    run_git(
        &hardened.validate,
        cwd,
        &[
            "index-pack",
            "--stdin",
            "--fix-thin",
            "--strict",
            &max_input,
        ],
        GitOptions {
            stdin_bytes: Some(out.stdout_bytes),
            timeout: Some(PACK_TIMEOUT),
            ..Default::default()
        },
    )
    .await?;
    Ok(())
}

async fn check_new_branch(git: &Git, cwd: &Path, branch: &str) -> Result<(), HandoffError> {
    if branch.starts_with('-')
        || !git_answer(git, cwd, &["check-ref-format", "--branch", branch]).await?
    {
        return Err(invalid(format!("{branch:?} is not a valid branch name.")));
    }
    let full = format!("refs/heads/{branch}");
    if git_answer(git, cwd, &["show-ref", "--verify", "--quiet", &full]).await? {
        return Err(invalid(format!("Branch {branch} already exists.")));
    }
    Ok(())
}

async fn ensure_clean_checkout(git: &Git, worktree: &Path) -> Result<(), HandoffError> {
    let top = single_line(git, worktree, &["rev-parse", "--show-toplevel"]).await?;
    if std::fs::canonicalize(&top).ok() != std::fs::canonicalize(worktree).ok() {
        return Err(invalid("Restore in place needs the checkout's top folder."));
    }
    let status = run_git(
        git,
        worktree,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
        ],
        GitOptions::default(),
    )
    .await?;
    if !status.stdout.is_empty() {
        return Err(HandoffError::new(
            HandoffRefusal::DestinationDirty,
            "The destination checkout has changes; commit or stash them, or restore into a fresh worktree.",
        ));
    }
    Ok(())
}

async fn commit_parents(git: &Git, cwd: &Path, oid: &str) -> Result<Vec<String>, HandoffError> {
    let out = run_git(
        git,
        cwd,
        &["cat-file", "commit", oid],
        GitOptions::default(),
    )
    .await?;
    Ok(out
        .stdout
        .lines()
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.strip_prefix("parent "))
        .map(str::to_owned)
        .collect())
}

/// Deletes the handoff branch if it still points at the tip.
async fn delete_branch(run: &Git, cwd: &Path, branch: &str, tip: &str) -> Result<(), HandoffError> {
    let full = format!("refs/heads/{branch}");
    run_git(
        run,
        cwd,
        &["update-ref", "-d", &full, tip],
        GitOptions::default(),
    )
    .await?;
    Ok(())
}

async fn restore_fresh(
    git: &Git,
    run: &Git,
    repository: &Path,
    path: &Path,
    branch: &str,
    manifest: &HandoffManifest,
) -> Result<PathBuf, HandoffError> {
    let path_arg = path
        .to_str()
        .ok_or_else(|| invalid("Non-UTF-8 worktree path."))?;
    let added = {
        let _admin = crate::worktree::admin::lock(run, repository).await?;
        // No checkout here: the files are written below by a runner hardened against the new
        // branch's own configuration (an `includeIf "onbranch:..."` may name more filter drivers).
        run_git(
            run,
            repository,
            &[
                "worktree",
                "add",
                "--no-checkout",
                "-b",
                branch,
                path_arg,
                &manifest.tip,
            ],
            slow(),
        )
        .await
    };
    if let Err(error) = added {
        // `worktree add -b` may have made the branch before it failed.
        let _ = delete_branch(run, repository, branch, &manifest.tip).await;
        return Err(error);
    }
    let written = async {
        let inner = hardening::harden(git, path, &[]).await?;
        run_git(
            &inner.run,
            path,
            &["reset", "--quiet", "--hard", "HEAD"],
            slow(),
        )
        .await?;
        write_snapshot(&inner.run, path, manifest, &mut Vec::new()).await
    }
    .await;
    if let Err(mut error) = written {
        let admin = crate::worktree::admin::lock(run, repository).await;
        let removed = run_git(
            run,
            repository,
            &["worktree", "remove", "--force", path_arg],
            GitOptions::default(),
        )
        .await;
        drop(admin);
        // A branch still checked out in a worktree that could not be removed stays with it.
        let note = match removed {
            Ok(_) => delete_branch(run, repository, branch, &manifest.tip)
                .await
                .err()
                .map(|_| format!(" Branch {branch} could not be removed.")),
            Err(_) => Some(format!(
                " The new worktree {} and its branch {branch} could not be removed.",
                path.display()
            )),
        };
        if let Some(note) = note {
            error.detail.push_str(&note);
        }
        return Err(error);
    }
    Ok(path.to_owned())
}

async fn restore_in_place(
    git: &Git,
    run: &Git,
    worktree: &Path,
    branch: &str,
    manifest: &HandoffManifest,
) -> Result<PathBuf, HandoffError> {
    let current = run_git(
        run,
        worktree,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )
    .await?;
    let previous = if current.success() {
        vec![current.stdout.trim().to_owned()]
    } else {
        let head = single_line(run, worktree, &["rev-parse", "--verify", "HEAD^{commit}"]).await?;
        vec!["--detach".to_owned(), head]
    };
    run_git(
        run,
        worktree,
        &[
            "switch",
            "--no-overwrite-ignore",
            "--no-track",
            "-c",
            branch,
            &manifest.tip,
        ],
        slow(),
    )
    .await?;
    let mut added = Vec::new();
    let written = async {
        let inner = hardening::harden(git, worktree, &[]).await?;
        write_snapshot(&inner.run, worktree, manifest, &mut added).await
    }
    .await;
    if let Err(mut error) = written {
        if let Err(note) =
            rollback_in_place(git, run, worktree, branch, manifest, &previous, &added).await
        {
            error.detail.push_str(&note);
        }
        return Err(error);
    }
    Ok(worktree.to_owned())
}

/// Takes an in-place restore back: the files the handoff wrote, the switch, then the branch.
async fn rollback_in_place(
    git: &Git,
    run: &Git,
    worktree: &Path,
    branch: &str,
    manifest: &HandoffManifest,
    previous: &[String],
    added: &[String],
) -> Result<(), String> {
    // None of these existed before the handoff wrote them (`write_snapshot`).
    for path in added {
        let _ = std::fs::remove_file(worktree.join(path));
    }
    // The switch back starts on the handoff branch with the carried files on disk, so what it may
    // run is read now; without a profile it does not run.
    let now = hardening::harden(git, worktree, &[])
        .await
        .map_err(|e| format!(" The checkout stays on branch {branch}: {}", e.detail))?;
    let mut args = vec!["switch", "--discard-changes"];
    args.extend(previous.iter().map(String::as_str));
    run_git(&now.run, worktree, &args, slow())
        .await
        .map_err(|e| format!(" The checkout stays on branch {branch}: {}", e.detail))?;
    let full = format!("refs/heads/{branch}");
    let head = run_git(
        run,
        worktree,
        &["symbolic-ref", "--quiet", "HEAD"],
        GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )
    .await
    .map_err(|e| format!(" {}", e.detail))?;
    if head.stdout.trim() == full {
        return Err(format!(" The checkout stays on branch {branch}."));
    }
    delete_branch(run, worktree, branch, &manifest.tip)
        .await
        .map_err(|_| format!(" Branch {branch} could not be removed."))
}

/// Writes the snapshot's uncommitted changes over the tip checkout. A path it adds must not exist
/// yet, nor may any folder on its way be a file or a symlink (an ignored file the handoff would
/// replace). `added` receives the paths it is about to create.
async fn write_snapshot(
    run: &Git,
    worktree: &Path,
    manifest: &HandoffManifest,
    added: &mut Vec<String>,
) -> Result<(), HandoffError> {
    let entries =
        materialize::diff_entries(run, worktree, &manifest.tip, &manifest.snapshot).await?;
    for entry in entries.iter().filter(|e| e.added) {
        let parts: Vec<&str> = entry.path.split('/').collect();
        let mut at = worktree.to_path_buf();
        for (i, part) in parts.iter().enumerate() {
            at.push(part);
            match std::fs::symlink_metadata(&at) {
                Ok(meta) if i + 1 == parts.len() || !meta.is_dir() => {
                    return Err(HandoffError::new(
                        HandoffRefusal::DestinationDirty,
                        format!(
                            "{} already exists in the destination (an ignored file); the handoff does not overwrite it.",
                            parts[..=i].join("/")
                        ),
                    ));
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    added.extend(entries.iter().filter(|e| e.added).map(|e| e.path.clone()));
    materialize::materialize_commit(run, worktree, &manifest.tip, &manifest.snapshot).await?;
    Ok(())
}
