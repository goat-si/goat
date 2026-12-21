//! A project's repository identity (P1:281, GOAT 1 #3236 / P0-01.4): what the phone's project picker
//! and the sidebar group projects by (`origin.canonicalKey ?? canonicalKey`).
//!
//! Ported from GOAT v1 at `origin/dev` f61f7f93a5: `apps/server/src/project/RepositoryIdentityResolver.ts`
//! (remote choice and identity), `packages/shared/src/git.ts` (`parseGitRemoteRepository`,
//! `normalizeGitRemoteUrl`, `canonicalRepositoryPath`), `packages/shared/src/sourceControl.ts:5-10`
//! (`userlessScpRemoteHost`), `packages/source-control-core/src/shared/definition.ts:453-497` (`parseGitRemoteHost`)
//! and `:740-760` (registry `recognizeRemote` / `repositoryKeyFromRemote`),
//! `packages/source-control-core/src/server/SourceControlProvider.ts:106-121` (`repositoryPathFromRemoteUrl`), and the
//! hosts' `recognizeRemote` / `repositoryKeyFromRemote` (`packages/source-control-*/src/shared/definition.ts`, recognition
//! order from `packages/source-control-definitions/src/registry.ts`).
//!
//! GOAT 2 differences:
//! - GOAT 1 #3236: `git remote -v` prints URLs after `url.<base>.insteadOf` rewrites, which can put a credential
//!   (`https://x-access-token:<token>@host/`) into the identity every client receives. GOAT 2 builds the identity from
//!   the configured `remote.<name>.url` only and never keeps a printed URL: a remote whose configured URL is an insteadOf
//!   shorthand (`github:o/r`; v1 took the rewrite, which can carry a secret anywhere in the URL) or that has no
//!   configured URL gives no identity. Every URL kept loses its userinfo (an SSH login name too: it cannot be told apart
//!   from a token), query and fragment, in every remote syntax.
//! - Not ported yet: `ssh -G` host alias keys (v1 `sshResolvedRemoteUrl`) and bare repositories; both only change
//!   which key a repository gets, never what it exposes.

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use goat2_contracts::RepositoryIdentity;
use goat2_host_worktree::git::{Git, GitOptions, NON_INTERACTIVE_ENV};

/// v1 `DEFAULT_POSITIVE_CACHE_TTL` (RepositoryIdentityResolver.ts:23): how long a found identity is kept before
/// the remote is read again.
pub const POSITIVE_TTL: Duration = Duration::from_secs(15 * 60);
/// v1 `DEFAULT_NEGATIVE_CACHE_TTL` (:24): how long "no identity" (or a failed read) is kept.
pub const NEGATIVE_TTL: Duration = Duration::from_secs(60);
/// v1 ProjectEnrichmentService `DEFAULT_CONCURRENCY` (:20).
pub const CONCURRENCY: usize = 4;
/// How long the folder existence check of a read may take before the read fails.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// At most this many existence checks may be outstanding in the process: a check that never returns
/// keeps its slot until it does. Above the two readers' CONCURRENCY together, so healthy reads never wait.
pub const MAX_OUTSTANDING_PROBES: usize = 8;

/// The existence checks still running, one per folder ([probe_dir]).
pub(crate) struct ProbeSlots {
    max: usize,
    outstanding: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>>,
}

impl ProbeSlots {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            max,
            outstanding: Default::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn outstanding(&self) -> usize {
        self.outstanding.lock().unwrap().len()
    }
}

static PROBES: LazyLock<ProbeSlots> = LazyLock::new(|| ProbeSlots::new(MAX_OUTSTANDING_PROBES));

/// Whether `path` is a folder, checked on a thread of its own and bounded by [PROBE_TIMEOUT]. A
/// filesystem call cannot be interrupted, so a check that never returns (a volume waiting for a
/// macOS permission prompt, P0 2026-12-05) keeps its thread and its slot until it does: a folder
/// with a check still running is not checked again, and with every slot taken a read fails at once.
/// The thread is a plain detached one, so stuck checks never take Tokio's blocking pool from other
/// work nor hold a runtime's shutdown.
#[cfg(test)]
pub(crate) async fn probe_dir(slots: &ProbeSlots, path: &Path) -> Result<bool, ResolveFailed> {
    probe_workspace(slots, path)
        .await
        .map(|w| !matches!(w, Workspace::Missing))
}

enum Workspace {
    Missing,
    GitOrPlain,
    Jujutsu(std::path::PathBuf),
}

fn marker(path: &Path) -> Result<Option<std::fs::FileType>, ResolveFailed> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta.file_type())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(ResolveFailed),
    }
}

// Nearest marker wins. A colocated workspace uses Git. Never follow .jj metadata links,
// invoke jj (which may snapshot), or borrow an enclosing Git repository's remote.
fn workspace(path: &Path) -> Result<Workspace, ResolveFailed> {
    if !path.is_dir() {
        return Ok(Workspace::Missing);
    }
    let real = std::fs::canonicalize(path).map_err(|_| ResolveFailed)?;
    for (depth, dir) in real.ancestors().enumerate() {
        if depth >= 128 {
            return Err(ResolveFailed);
        }
        if marker(&dir.join(".git"))?.is_some() {
            break;
        }
        let jj = dir.join(".jj");
        if marker(&jj)?.is_some_and(|t| t.is_dir())
            && marker(&jj.join("repo"))?.is_some_and(|t| t.is_dir() || t.is_file())
        {
            return Ok(Workspace::Jujutsu(
                goat2_engine_api::verbatim::plain_path(dir).into_owned(),
            ));
        }
    }
    Ok(Workspace::GitOrPlain)
}

async fn probe_workspace(slots: &ProbeSlots, path: &Path) -> Result<Workspace, ResolveFailed> {
    {
        let mut outstanding = slots.outstanding.lock().unwrap_or_else(|e| e.into_inner());
        if outstanding.len() >= slots.max || !outstanding.insert(path.to_path_buf()) {
            return Err(ResolveFailed);
        }
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let probe = path.to_path_buf();
    let outstanding = slots.outstanding.clone();
    let spawned = std::thread::Builder::new()
        .name("goat2-dir-probe".into())
        .spawn(move || {
            #[cfg(test)]
            stuck_probe::wait(&probe);
            let result = workspace(&probe);
            outstanding
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&probe);
            let _ = tx.send(result);
        });
    if spawned.is_err() {
        slots
            .outstanding
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(path);
        return Err(ResolveFailed);
    }
    match tokio::time::timeout(PROBE_TIMEOUT, rx).await {
        Ok(Ok(result)) => result,
        _ => Err(ResolveFailed),
    }
}

/// Test-only: a folder whose existence check blocks, as on a volume that waits for a permission
/// prompt, until the test lets it go.
#[cfg(test)]
pub(crate) mod stuck_probe {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    pub(crate) static STUCK: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    pub(crate) fn wait(path: &Path) {
        let until = Instant::now() + Duration::from_secs(60);
        while STUCK.lock().unwrap().iter().any(|p| p == path) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

mod remote;

pub use remote::{identity_from_git_output, repository_key_from_remote, strip_remote_credentials};

/// Why a read could not tell whether the folder has an identity (git missing, a timeout); the stored identity
/// stays as it is.
#[derive(Debug)]
pub struct ResolveFailed;

async fn canonicalize_on_probe(
    probe: std::path::PathBuf,
    resolve_root: impl FnOnce(std::path::PathBuf) -> std::path::PathBuf + Send + 'static,
) -> Result<std::path::PathBuf, ResolveFailed> {
    // Share the bounded detached-probe slots with directory checks: a stalled filesystem
    // cannot accumulate an unbounded number of canonicalization threads.
    {
        let mut outstanding = PROBES.outstanding.lock().unwrap_or_else(|e| e.into_inner());
        if outstanding.len() >= PROBES.max || !outstanding.insert(probe.clone()) {
            return Err(ResolveFailed);
        }
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let key = probe.clone();
    let outstanding = PROBES.outstanding.clone();
    if std::thread::Builder::new()
        .name("goat2-checkout-probe".into())
        .spawn(move || {
            let common = std::fs::canonicalize(&key).unwrap_or_else(|_| key.clone());
            let root = resolve_root(common);
            let result = std::fs::canonicalize(&root).unwrap_or(root);
            outstanding
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&key);
            let _ = tx.send(result);
        })
        .is_err()
    {
        PROBES
            .outstanding
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&probe);
        return Err(ResolveFailed);
    }
    tokio::time::timeout(PROBE_TIMEOUT, rx)
        .await
        .map_err(|_| ResolveFailed)?
        .map_err(|_| ResolveFailed)
}

/// Read a folder's main checkout; None means the folder does not exist.
pub async fn resolve_main_checkout(
    git: &Git,
    cwd: &Path,
) -> Result<Option<goat2_contracts::CardCheckout>, ResolveFailed> {
    match probe_workspace(&PROBES, cwd).await? {
        Workspace::Missing => return Ok(None),
        Workspace::Jujutsu(root) => {
            return Ok(Some(goat2_contracts::CardCheckout {
                main_root: Some(root.to_str().ok_or(ResolveFailed)?.to_owned()),
            }));
        }
        Workspace::GitOrPlain => {}
    }
    let git_env = || {
        NON_INTERACTIVE_ENV
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .chain(std::iter::once(("LC_ALL".into(), "C".into())))
            .collect()
    };
    let out = git
        .run(
            "repository_identity.checkout",
            cwd,
            &["rev-parse", "--show-toplevel", "--git-common-dir"],
            GitOptions {
                allow_non_zero_exit: true,
                env: git_env(),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| ResolveFailed)?;
    if !out.success() {
        if (out.stderr.contains("must be run in a work tree")
            || out.stderr.contains("cannot use bare repository"))
            && git.allows_explicit_bare_root(cwd)
        {
            let bare_out = git
                .run(
                    "repository_identity.bare_checkout",
                    cwd,
                    &["rev-parse", "--is-bare-repository", "--git-common-dir"],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: git_env(),
                        ..Default::default()
                    },
                )
                .await
                .map_err(|_| ResolveFailed)?;
            if bare_out.success() && !bare_out.stdout_truncated && !bare_out.stdout_unfinished {
                let mut lines = bare_out.stdout.lines();
                let is_bare = lines.next() == Some("true");
                if is_bare && let Some(common) = lines.next().filter(|s| !s.is_empty()) {
                    let root = canonicalize_on_probe(cwd.join(common), |common| common).await?;
                    let root = goat2_engine_api::verbatim::plain_path(&root).into_owned();
                    return Ok(Some(goat2_contracts::CardCheckout {
                        main_root: Some(root.to_str().ok_or(ResolveFailed)?.to_owned()),
                    }));
                }
            }
        }
        if out.stderr.contains("not a git repository")
            || out.stderr.contains("must be run in a work tree")
            || out.stderr.contains("cannot use bare repository")
        {
            return Ok(Some(goat2_contracts::CardCheckout { main_root: None }));
        }
        return Err(ResolveFailed);
    }
    if out.stdout_truncated || out.stdout_unfinished {
        return Err(ResolveFailed);
    }
    let mut lines = out.stdout.lines();
    let top = lines
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(ResolveFailed)?
        .to_owned();
    let common = lines
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(ResolveFailed)?
        .to_owned();
    let top = std::path::PathBuf::from(top);
    let root = canonicalize_on_probe(cwd.join(common), move |common| {
        if common.file_name().is_some_and(|name| name == ".git") {
            common.parent().map(Path::to_path_buf).unwrap_or(top)
        } else {
            top
        }
    })
    .await?;
    // Plain on Windows (canonicalize-verbatim-path): clients compare it with stored project roots and show it.
    let root = goat2_engine_api::verbatim::plain_path(&root).into_owned();
    Ok(Some(goat2_contracts::CardCheckout {
        main_root: Some(root.to_str().ok_or(ResolveFailed)?.to_owned()),
    }))
}

/// The repository identity of the folder `cwd` (v1 `RepositoryIdentityResolver.resolve`): Ok(None) for a folder
/// that is not a git work tree or has no usable remote.
pub async fn resolve_repository_identity(
    git: &Git,
    cwd: &Path,
) -> Result<Option<RepositoryIdentity>, ResolveFailed> {
    // The existence check is a filesystem call: never on an async worker, bounded, and a folder
    // that does not answer fails this read instead of holding the host ([probe_dir]).
    resolve_repository_identity_probed(git, cwd).await
}

/// Recheck the workspace boundary before running Git, including after checkout resolution.
pub async fn resolve_repository_identity_probed(
    git: &Git,
    cwd: &Path,
) -> Result<Option<RepositoryIdentity>, ResolveFailed> {
    if !matches!(probe_workspace(&PROBES, cwd).await?, Workspace::GitOrPlain) {
        return Ok(None);
    }
    let run = |operation: &'static str, dir: &Path, args: &'static [&'static str]| {
        let dir = dir.to_path_buf();
        async move {
            git.run(
                operation,
                &dir,
                args,
                GitOptions {
                    allow_non_zero_exit: true,
                    env: NON_INTERACTIVE_ENV
                        .iter()
                        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                        .collect(),
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| ResolveFailed)
        }
    };
    let top = run(
        "repository_identity.toplevel",
        cwd,
        &["rev-parse", "--show-toplevel"],
    )
    .await?;
    let (git_cwd, root): (std::path::PathBuf, String) = if top.success() {
        // Git appends LF on every platform; a preceding CR belongs to the path.
        let root = top
            .stdout
            .strip_suffix('\n')
            .unwrap_or(&top.stdout)
            .to_owned();
        if root.is_empty() {
            return Ok(None);
        }
        (std::path::PathBuf::from(&root), root)
    } else if top.stderr.contains("must be run in a work tree")
        && git.allows_explicit_bare_root(cwd)
    {
        let bare = run(
            "repository_identity.bare",
            cwd,
            &["rev-parse", "--is-bare-repository", "--git-common-dir"],
        )
        .await?;
        if !bare.success() {
            return Ok(None);
        }
        let mut lines = bare.stdout.lines();
        let is_bare = lines.next() == Some("true");
        let Some(common) = lines.next().filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        if !is_bare {
            return Ok(None);
        }
        let bare_root = canonicalize_on_probe(cwd.join(common), |common| common).await?;
        let bare_root = goat2_engine_api::verbatim::plain_path(&bare_root).into_owned();
        let root = bare_root.to_str().ok_or(ResolveFailed)?.to_owned();
        // Run remote/config probes in `cwd` so `bare_git_dir_for` keeps explicit `GIT_DIR`.
        (cwd.to_path_buf(), root)
    } else {
        return Ok(None);
    };
    let remotes = run("repository_identity.remotes", &git_cwd, &["remote", "-v"]).await?;
    if !remotes.success() {
        return Ok(None);
    }
    let config = run(
        "repository_identity.config",
        &git_cwd,
        &["config", "--get-regexp", r"^remote\..*\.(url|gh-resolved)$"],
    )
    .await?;
    // Exits 1 when no key matches.
    let config = if config.success() {
        config.stdout
    } else {
        String::new()
    };
    Ok(identity_from_git_output(
        &remotes.stdout,
        &config,
        Some(&root),
    ))
}
/// Keeps the repository identity of every live project filled while the host runs (v1
/// `ProjectEnrichmentService`, which kept it in memory; GOAT 2 keeps it in `projects.json` so phones and peers read
/// it with the project). A project is read when it appears or its root moves, again after [POSITIVE_TTL] (or
/// [NEGATIVE_TTL] without an identity or after a failed read), at most [CONCURRENCY] at once. Ends when the
/// projects are gone.
pub async fn sync_repository_identities(
    projects: std::sync::Weak<super::Projects>,
    mut rows: tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>,
) {
    use std::collections::HashMap;
    use tokio::time::Instant;

    let git = Git::default();
    let mut due: HashMap<(goat2_contracts::ProjectId, String), Instant> = HashMap::new();
    loop {
        let live: Vec<(goat2_contracts::ProjectId, String)> = rows
            .borrow_and_update()
            .iter()
            .filter(|p| p.deleted_at.is_none())
            .map(|p| (p.id.clone(), p.workspace_root.as_str().to_owned()))
            .collect();
        due.retain(|key, _| live.contains(key));
        let now = Instant::now();
        let pending: Vec<_> = live
            .into_iter()
            .filter(|key| due.get(key).is_none_or(|at| *at <= now))
            .collect();
        let mut pending = pending.into_iter();
        let mut reads = tokio::task::JoinSet::new();
        let mut reading = HashMap::new();
        loop {
            while reads.len() < CONCURRENCY {
                let Some((id, root)) = pending.next() else {
                    break;
                };
                let git = git.clone();
                let key = (id.clone(), root.clone());
                let task = reads.spawn(async move {
                    let read = resolve_repository_identity(&git, Path::new(&root)).await;
                    (id, root, read)
                });
                reading.insert(task.id(), key);
            }
            let Some(joined) = reads.join_next_with_id().await else {
                break;
            };
            let (id, root, read) = match joined {
                Ok((task, read)) => {
                    reading.remove(&task);
                    read
                }
                // A read that panicked is retried like a failed one, never at once.
                Err(error) => {
                    if let Some(key) = reading.remove(&error.id()) {
                        due.insert(key, Instant::now() + NEGATIVE_TTL);
                    }
                    continue;
                }
            };
            let next = match read {
                Ok(identity) => {
                    let ttl = if identity.is_some() {
                        POSITIVE_TTL
                    } else {
                        NEGATIVE_TTL
                    };
                    let Some(projects) = projects.upgrade() else {
                        return;
                    };
                    let (project_id, workspace_root) = (id.clone(), root.clone());
                    let stored = tokio::task::spawn_blocking(move || {
                        projects.set_repository_identity(&project_id, &workspace_root, identity)
                    })
                    .await;
                    match stored {
                        Ok(Ok(_)) => ttl,
                        _ => NEGATIVE_TTL,
                    }
                }
                Err(ResolveFailed) => NEGATIVE_TTL,
            };
            due.insert((id, root), Instant::now() + next);
        }
        let wake = due
            .values()
            .min()
            .copied()
            .unwrap_or_else(|| Instant::now() + POSITIVE_TTL);
        tokio::select! {
            changed = rows.changed() => if changed.is_err() { return },
            () = tokio::time::sleep_until(wake) => {}
        }
    }
}

#[cfg(test)]
mod checkout_tests;
