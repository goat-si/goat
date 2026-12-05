//! Preparing a thread's workspace before its first run.
//!
//! Ported from v1 `orchestration-v2/ThreadLaunchService.ts:383-459` (branch, start from origin,
//! fetch), `:740-822` (setup script, sync vs async), `launchBranch.ts`,
//! `packages/shared/src/git.ts:19,108-127` (`goat/<hex>` branch names) and the v1 setting default
//! `newWorktreesStartFromOrigin: true` (`settings.ts:1307-1309`). PRD part5/worktree §3-4: the
//! send is accepted first; preparation runs before `run.started`, so a failure is "not sent yet"
//! (an `item.completed` of kind `workspace_preparation` with Retry), never "maybe sent".
//!
//! The setup script uses the unified resolution shared with restore and approval seeding:
//! stored `project.scripts` (`runOnWorktreeCreate`) in `<data_dir>/projects.json`, falling back
//! to the new worktree's `goat.json` (or legacy `t3.json`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    PreparationFailureReason, ThreadEnvMode, ThreadWorkspace, WorkspaceNote, WorkspaceStrategy,
    WorktreePreparation, WorktreeSubmodulesKnown,
};

use super::attach::check_worktree_path;
use super::create::{
    CreateWorktreeInput, SubmoduleMode, create_worktree_cancellable, fetch_worktree_base_commit,
    finish_submodules, inspect_existing_branch, release_worktree, resolve_worktree_base_remote,
};
use super::directory::{managed_worktrees_directories, resolve_worktree_scratch_dir};
use super::git::{Git, GitFailureReason};
use super::preflight::{PreflightError, WorktreeLaunch, check_worktree_base};
use super::prep_log::PreparationLog;
use super::setup_script::{
    ApprovedScriptDigests, SetupScriptApproval, SetupScriptEnvOptions,
    resolve_project_setup_with_source, run_setup_script_guarded,
    run_setup_script_guarded_with_started, setup_script_digest_enforcement_env_enabled,
    verify_setup_script_digest_for_project,
};

/// v1 `newWorktreesStartFromOrigin` default (`settings.ts:1307-1309`).
pub const START_FROM_ORIGIN_DEFAULT: bool = true;

/// Where and how a thread's workspace is prepared.
#[derive(Debug, Clone)]
pub struct PrepareRequest {
    pub project_title: String,
    pub project_root: PathBuf,
    pub strategy: WorkspaceStrategy,
    /// `<data dir>/worktrees`.
    pub default_dir: PathBuf,
    /// The `worktreesDirectory` setting as typed.
    pub worktrees_directory: String,
    pub home: Option<PathBuf>,
    pub shell: PathBuf,
    pub extras: PrepareExtras,
    /// A Retry after a setup failure: the worktree that attempt made (from the card).
    pub resume: Option<CreatedCheckout>,
    /// The branch an earlier attempt recorded before it asked git for the worktree (saved
    /// launch): when that attempt stopped before its checkout was recorded, Retry finds the
    /// checkout by this branch.
    pub planned_branch: Option<String>,
}

/// What a start adds that the contract's [`WorkspaceStrategy`] does not carry.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareExtras {
    /// In-memory choice for one preparation attempt; never persisted across a restart.
    #[serde(skip)]
    pub skip_setup: bool,
    /// A fork's pinned snapshot of the source's uncommitted changes
    /// (`refs/goat/snapshots/fork-<uuid>`, P5-K), applied in the new worktree under the creation
    /// lock.
    pub carry_snapshot: Option<String>,
    #[serde(default)]
    pub carry_snapshot_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparationFailure {
    pub error: String,
    pub can_retry: bool,
    pub reason: PreparationFailureReason,
    pub log: Option<String>,
    /// The worktree this attempt created before it failed (the setup script failed): kept on
    /// the card so a Retry continues in it instead of making another.
    pub created: Option<Box<CreatedCheckout>>,
    pub setup_script_approval: Option<Box<goat2_contracts::SetupScriptApproval>>,
}

/// A worktree a preparation made: where it is and the branch checked out in it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreatedCheckout {
    pub path: String,
    pub branch: String,
}

/// What a preparation records as it goes, before the step that could leave something behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrepareProgress {
    /// The branch is chosen; git is asked for the worktree next. Must be durable before that.
    Planned { branch: String },
    /// Git made the worktree.
    Created(CreatedCheckout),
    /// The carried snapshot ref was consumed after the checkout was durably recorded.
    SnapshotConsumed { reference: String, oid: String },
}

/// Records [`PrepareProgress`] durably; an error stops a `Planned` step before git runs.
pub type OnProgress<'a> = &'a (dyn Fn(PrepareProgress) -> std::io::Result<()> + Send + Sync);

/// The ready workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub workspace: ThreadWorkspace,
}

/// A `GitRefName` as text (the contract type serialises as a plain string).
pub fn ref_text(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The workspace a strategy starts with, written by `start_thread` before preparation runs.
pub fn initial_workspace(root: &Path, strategy: &WorkspaceStrategy) -> ThreadWorkspace {
    let root_s = root.to_string_lossy().into_owned();
    let (mode, worktree_path, branch, base_ref, preparation) = match strategy {
        WorkspaceStrategy::Root { branch } => (
            ThreadEnvMode::Local,
            None,
            branch.as_ref().map(ref_text),
            None,
            None,
        ),
        WorkspaceStrategy::Worktree {
            base_ref, branch, ..
        } => (
            ThreadEnvMode::Worktree,
            None,
            branch.as_ref().map(ref_text),
            Some(ref_text(base_ref)),
            Some(WorktreePreparation::Preparing),
        ),
        WorkspaceStrategy::ExistingWorktree {
            worktree_path,
            branch,
        } => (
            ThreadEnvMode::Worktree,
            Some(worktree_path.clone()),
            branch.as_ref().map(ref_text),
            None,
            Some(WorktreePreparation::Preparing),
        ),
    };
    ThreadWorkspace {
        mode,
        root: root_s,
        worktree_path,
        branch,
        base_ref,
        managed: matches!(strategy, WorkspaceStrategy::Worktree { .. }),
        preparation,
        note: None,
        repository: None,
        same_repository: None,
    }
}

/// The strategy a stored workspace stands for, for Retry: what the card keeps (base, branch,
/// path); options it does not keep take their defaults.
pub fn strategy_of(workspace: &ThreadWorkspace) -> Option<WorkspaceStrategy> {
    let value = match (
        &workspace.mode,
        &workspace.base_ref,
        &workspace.worktree_path,
    ) {
        (ThreadEnvMode::Worktree, Some(base), _) => serde_json::json!({
            "type": "worktree", "baseRef": base, "branch": workspace.branch,
        }),
        (ThreadEnvMode::Worktree, None, Some(path)) => serde_json::json!({
            "type": "existing_worktree", "worktreePath": path, "branch": workspace.branch,
        }),
        _ => return None,
    };
    let mut value = value;
    if let Some(obj) = value.as_object_mut() {
        obj.retain(|_, v| !v.is_null());
    }
    serde_json::from_value(value).ok()
}

/// v1 `buildTemporaryWorktreeBranchName` (`git.ts:108-117`).
fn temporary_branch() -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string();
    format!("goat/{}", &hex[..8])
}

struct Log(Arc<Mutex<PreparationLog>>);

impl Log {
    fn note(&self, line: &str) {
        self.0.lock().unwrap().append(line);
    }
    fn render(&self) -> Option<String> {
        self.0.lock().unwrap().render()
    }
}

fn fail(
    log: &Log,
    reason: PreparationFailureReason,
    can_retry: bool,
    error: String,
) -> PreparationFailure {
    log.note(&error);
    PreparationFailure {
        error: clip(&error, 2000),
        can_retry,
        reason,
        log: log.render(),
        created: None,
        setup_script_approval: None,
    }
}

fn clip(text: &str, units: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        used += c.len_utf16();
        if used > units.saturating_sub(1) {
            out.push('…');
            return out;
        }
        out.push(c);
    }
    out
}

fn git_reason(reason: GitFailureReason) -> (PreparationFailureReason, bool) {
    match reason {
        GitFailureReason::DiskSpace => (PreparationFailureReason::DiskSpace, true),
        GitFailureReason::BranchAlreadyExists => (PreparationFailureReason::BranchConflict, true),
        // The snapshot ref stays available so Retry can carry the same changes again.
        GitFailureReason::Carry => (PreparationFailureReason::Add, true),
        GitFailureReason::InvalidInput => (PreparationFailureReason::InvalidInput, false),
        _ => (PreparationFailureReason::Add, true),
    }
}

/// Prepares the workspace. Never retries by itself (PRD §4): a failure waits for Retry.
pub async fn prepare(git: &Git, req: &PrepareRequest) -> Result<Prepared, PreparationFailure> {
    prepare_with(git, req, &|_| Ok(())).await
}

/// [`prepare`], recording through `on_progress` the branch before git is asked for the worktree
/// and the checkout as soon as git made it (before its setup script): a failed setup, a
/// cancellation, a host stop or a crash leaves the checkout findable, and a Retry continues in
/// it instead of making another.
pub async fn prepare_with(
    git: &Git,
    req: &PrepareRequest,
    on_progress: OnProgress<'_>,
) -> Result<Prepared, PreparationFailure> {
    prepare_with_approval(git, req, &SetupScriptApproval::FromDataDir, on_progress).await
}

/// [`prepare_with`] with an explicit setup-script SHA-256 approval policy.
pub async fn prepare_with_approval(
    git: &Git,
    req: &PrepareRequest,
    approval: &SetupScriptApproval,
    on_progress: OnProgress<'_>,
) -> Result<Prepared, PreparationFailure> {
    Box::pin(prepare_with_approval_inner(
        git,
        req,
        approval,
        on_progress,
        None,
    ))
    .await
}

/// [`prepare_with`] that a Stop can end (`cancel` set to true). Checkout creation is never cut
/// short: a stop during `git worktree add` lets it finish, record the checkout and release its
/// lock, and the attempt then fails with Retry carrying that checkout. A running setup script is
/// killed with its process group. A stop after a successful setup (or after an async setup was
/// handed off) leaves the preparation ready; the held input then waits for resume.
pub async fn prepare_cancellable(
    git: &Git,
    req: &PrepareRequest,
    on_progress: OnProgress<'_>,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<Prepared, PreparationFailure> {
    Box::pin(prepare_with_approval_inner(
        git,
        req,
        &SetupScriptApproval::FromDataDir,
        on_progress,
        Some(cancel),
    ))
    .await
}

type Cancel = Option<tokio::sync::watch::Receiver<bool>>;

fn stop_requested(cancel: &Cancel) -> bool {
    cancel.as_ref().is_some_and(|c| *c.borrow())
}

/// Resolves once a stop is requested; never without a cancel channel (or once its sender is gone).
async fn stop_signal(cancel: Cancel) {
    if let Some(mut c) = cancel
        && c.wait_for(|stop| *stop).await.is_ok()
    {
        return;
    }
    std::future::pending::<()>().await;
}

/// The launch's submodule choice as `create_worktree` takes it (`None`: the project's file).
fn submodule_mode(choice: Option<WorktreeSubmodulesKnown>) -> Option<SubmoduleMode> {
    choice.map(|m| match m {
        WorktreeSubmodulesKnown::Recursive => SubmoduleMode::Recursive,
        WorktreeSubmodulesKnown::TopLevel => SubmoduleMode::TopLevel,
        WorktreeSubmodulesKnown::None => SubmoduleMode::None,
    })
}

const STOPPED: &str = "Workspace preparation stopped.";

fn stopped(log: &Log, reason: PreparationFailureReason) -> PreparationFailure {
    fail(log, reason, true, STOPPED.into())
}

async fn prepare_with_approval_inner(
    git: &Git,
    req: &PrepareRequest,
    approval: &SetupScriptApproval,
    on_progress: OnProgress<'_>,
    cancel: Cancel,
) -> Result<Prepared, PreparationFailure> {
    let log = Log(Arc::new(Mutex::new(PreparationLog::new())));
    if req.extras.carry_snapshot.is_some()
        && !matches!(req.strategy, WorkspaceStrategy::Worktree { .. })
    {
        return Err(PreparationFailure {
            error: "Carrying uncommitted changes requires a new worktree.".into(),
            can_retry: false,
            reason: PreparationFailureReason::InvalidInput,
            log: None,
            created: None,
            setup_script_approval: None,
        });
    }
    if req.extras.carry_snapshot.is_some() && req.extras.carry_snapshot_oid.is_none() {
        return Err(PreparationFailure {
            error: "This fork's snapshot identity is missing; its ref was kept.".into(),
            can_retry: false,
            reason: PreparationFailureReason::InvalidInput,
            log: None,
            created: None,
            setup_script_approval: None,
        });
    }
    match &req.strategy {
        WorkspaceStrategy::Root { .. } => Ok(Prepared {
            workspace: initial_workspace(&req.project_root, &req.strategy),
        }),
        WorkspaceStrategy::ExistingWorktree {
            worktree_path,
            branch,
        } => {
            let roots = managed_worktrees_directories(
                &req.worktrees_directory,
                &[],
                &req.default_dir,
                req.home.as_deref(),
            );
            let check =
                check_worktree_path(git, &req.project_root, Path::new(worktree_path), &roots)
                    .await
                    .map_err(|e| {
                        fail(
                            &log,
                            PreparationFailureReason::InvalidInput,
                            false,
                            e.detail,
                        )
                    })?;
            let mut workspace = initial_workspace(&req.project_root, &req.strategy);
            workspace.worktree_path = Some(check.worktree_root.to_string_lossy().into_owned());
            workspace.branch = branch.as_ref().map(ref_text).or(check.branch.clone());
            workspace.managed = !check.outside_managed_root;
            workspace.preparation = Some(WorktreePreparation::Ready);
            workspace.note = check.note.clone().map(|n| WorkspaceNote(clip(&n, 2000)));
            if !check.same_repository {
                workspace.repository = Some(check.repository.to_string_lossy().into_owned());
                workspace.same_repository = Some(false);
            }
            Ok(Prepared { workspace })
        }
        WorkspaceStrategy::Worktree {
            base_ref,
            branch,
            start_from_origin,
            submodules,
        } => {
            let base_ref = ref_text(base_ref);
            let start_from_origin = start_from_origin.unwrap_or(START_FROM_ORIGIN_DEFAULT);
            let mut requested_branch = branch.as_ref().map(ref_text);
            // An attempt that stopped between asking git and recording the checkout: the branch
            // it planned leads to the checkout (a creation lock its dead process left is
            // recovered); without one the same branch is made again.
            //
            // Only a checkout recorded as created (after create_worktree returned: .worktreeinclude
            // and scratch done, and known to be this thread's; a stopped or failed submodule
            // update is finished below) is continued. A checkout found only by the planned branch
            // may be unfinished or another process's: it is never adopted; the Retry fails with
            // where it is.
            let resume = req.resume.clone();
            // inspect_existing_branch recovers a creation lock a dead process left (a crash
            // between recording the checkout and releasing its lock) and refuses a live one.
            let branch_to_inspect = resume
                .as_ref()
                .map(|r| r.branch.clone())
                .or_else(|| req.planned_branch.clone());
            if let Some(inspect) = &branch_to_inspect {
                // A recorded checkout is inspected against its own branch: only its lock and
                // checkout matter, so a base renamed or deleted since does not block it.
                let against = if resume.is_some() {
                    format!("refs/heads/{inspect}")
                } else {
                    base_ref.clone()
                };
                let state = inspect_existing_branch(git, &req.project_root, inspect, &against)
                    .await
                    .map_err(|e| {
                        let (reason, can_retry) = git_reason(e.reason);
                        fail(&log, reason, can_retry, e.detail)
                    })?;
                if resume.is_none()
                    && let Some(path) = state.and_then(|s| s.worktree_path)
                {
                    return Err(fail(
                        &log,
                        PreparationFailureReason::BranchConflict,
                        true,
                        format!(
                            "An earlier attempt stopped while it was making the worktree for {inspect}; {inspect} is now checked out at {}, which GOAT did not finish preparing. Remove that worktree (git worktree remove) or open it as an existing worktree, then Retry.",
                            path.display()
                        ),
                    ));
                }
                if resume.is_none() {
                    requested_branch = Some(inspect.clone());
                }
            }
            // A Retry after a failed setup continues in the worktree that attempt made, when it
            // is still there on its branch; otherwise the same branch is made again, never a new
            // generated one.
            if let Some(resume) = &resume {
                if resumable(git, req, resume).await {
                    if let (Some(reference), Some(oid)) =
                        (&req.extras.carry_snapshot, &req.extras.carry_snapshot_oid)
                    {
                        // The checkout can come from the failure card when the previous Created
                        // write failed. Persist it before consuming the snapshot ref.
                        on_progress(PrepareProgress::Created(resume.clone())).map_err(|e| {
                            let mut f = fail(
                                &log,
                                PreparationFailureReason::Add,
                                true,
                                format!("Could not record the existing worktree: {e}"),
                            );
                            f.created = Some(Box::new(resume.clone()));
                            f
                        })?;
                        cleanup_carried_snapshot(git, &req.project_root, reference, oid, true)
                            .await
                            .map_err(|e| {
                                let mut f =
                                    fail(&log, PreparationFailureReason::Add, true, e.detail);
                                f.created = Some(Box::new(resume.clone()));
                                f
                            })?;
                        on_progress(PrepareProgress::SnapshotConsumed {
                            reference: reference.clone(),
                            oid: oid.clone(),
                        })
                        .map_err(|e| {
                            let mut f = fail(
                                &log,
                                PreparationFailureReason::Add,
                                true,
                                format!("Could not record snapshot consumption: {e}"),
                            );
                            f.created = Some(Box::new(resume.clone()));
                            f
                        })?;
                    }
                    log.note(&format!(
                        "Continuing in the worktree {} made earlier.",
                        resume.path
                    ));
                    let path = PathBuf::from(&resume.path);
                    // An earlier attempt stopped (or failed) during the submodule update: finish
                    // it before setup, so the thread does not start with empty submodules.
                    let sink = |l: &str| log.note(l);
                    finish_submodules(
                        git,
                        &path,
                        submodule_mode(*submodules),
                        &sink,
                        cancel.clone(),
                    )
                    .await;
                    if stop_requested(&cancel) {
                        let mut failure = stopped(&log, PreparationFailureReason::Add);
                        failure.created = Some(Box::new(resume.clone()));
                        return Err(failure);
                    }
                    run_setup(&path, req, None, approval, &log, cancel.clone())
                        .await
                        .map_err(|mut f| {
                            f.created = Some(Box::new(resume.clone()));
                            f
                        })?;
                    let mut workspace = initial_workspace(&req.project_root, &req.strategy);
                    workspace.worktree_path = Some(resume.path.clone());
                    workspace.branch = Some(resume.branch.clone());
                    workspace.preparation = Some(WorktreePreparation::Ready);
                    return Ok(Prepared { workspace });
                }
                requested_branch = Some(resume.branch.clone());
            }
            if req.extras.skip_setup {
                return Err(fail(&log, PreparationFailureReason::Add, true,
                    "The failed setup worktree is no longer available on its recorded branch; retry without skipping.".into()));
            }
            // The branch of an earlier attempt exists by design: only a person's own branch goes
            // through the existing-branch check.
            let checked_branch = if resume.is_some() || req.planned_branch.is_some() {
                None
            } else {
                requested_branch.clone()
            };
            log.note(&format!("Preparing a worktree from {base_ref}."));
            // The checks v1 runs before acceptance run here, after it (preflight.rs).
            if let Err(e) = check_worktree_base(
                git,
                &WorktreeLaunch {
                    project_title: &req.project_title,
                    workspace_root: &req.project_root,
                    base_ref: &base_ref,
                    branch: checked_branch.as_deref(),
                    start_from_origin,
                },
            )
            .await
            {
                let (reason, can_retry) = match &e {
                    PreflightError::NotRepository {
                        check_failed: None, ..
                    } => (PreparationFailureReason::InvalidInput, false),
                    PreflightError::NotRepository { .. } => (PreparationFailureReason::Add, true),
                    PreflightError::BranchConflict { .. } | PreflightError::Branch { .. } => {
                        (PreparationFailureReason::BranchConflict, true)
                    }
                    PreflightError::BaseRef { .. } => (PreparationFailureReason::Fetch, true),
                };
                return Err(fail(&log, reason, can_retry, e.to_string()));
            }
            // v1 ThreadLaunchService.ts:383-104: a generated name; flat when a parent ref exists.
            let mut branch = requested_branch.clone().unwrap_or_else(temporary_branch);
            if requested_branch.is_none()
                && let Some((parent, token)) = branch.split_once('/')
                && git
                    .lenient(
                        "worktree.prepare",
                        &req.project_root,
                        &[
                            "rev-parse",
                            "--verify",
                            "--quiet",
                            &format!("refs/heads/{parent}"),
                        ],
                    )
                    .await
                    .is_ok_and(|s| !s.is_empty())
            {
                branch = format!("{parent}-{token}");
            }
            let mut start_ref = base_ref.clone();
            let mut base_ref_name = base_ref.clone();
            if start_from_origin {
                let remote = resolve_worktree_base_remote(git, &req.project_root, &base_ref)
                    .await
                    .map_err(|e| fail(&log, PreparationFailureReason::Fetch, true, e.detail))?;
                if let Some(remote) = remote {
                    log.note(&format!("Fetching {base_ref} from its remote."));
                    let sink = |l: &str| log.note(l);
                    let fetch =
                        fetch_worktree_base_commit(git, &req.project_root, &remote, Some(&sink));
                    // A stop drops the fetch, which kills git's process group; nothing was made.
                    let fetched = tokio::select! {
                        biased;
                        () = stop_signal(cancel.clone()) => {
                            return Err(stopped(&log, PreparationFailureReason::Fetch));
                        }
                        fetched = fetch => fetched,
                    };
                    match fetched {
                        Ok(Some(fetched)) => {
                            log.note(&format!(
                                "Fetched {} at {}.",
                                fetched.remote_ref_name,
                                &fetched.commit_sha[..fetched.commit_sha.len().min(12)]
                            ));
                            start_ref = fetched.commit_sha;
                            base_ref_name = format!("refs/remotes/{}", fetched.remote_ref_name);
                        }
                        Ok(None) => log.note(&format!(
                            "{}/{} is not on the remote; starting from the local {base_ref}.",
                            remote.remote_name, remote.branch_name
                        )),
                        Err(e) => {
                            return Err(fail(
                                &log,
                                PreparationFailureReason::Fetch,
                                true,
                                format!("Could not fetch {base_ref}: {}", e.detail),
                            ));
                        }
                    }
                }
            }
            let input = CreateWorktreeInput {
                cwd: req.project_root.clone(),
                ref_name: start_ref,
                new_branch: Some(branch.clone()),
                base_ref_name: Some(base_ref_name),
                path: None,
                worktrees_directory: req.worktrees_directory.clone(),
                default_dir: req.default_dir.clone(),
                home: req.home.clone(),
                submodules: submodule_mode(*submodules),
                // GOAT runs the setup step itself (v1 skipSetupHook for thread launches).
                skip_setup_hook: true,
                // A Retry continues what an earlier attempt left when that loses nothing.
                reuse_existing_branch: true,
                // ...but never a checkout of it: only one recorded as made is continued (above).
                adopt_existing_checkout: false,
                carry_snapshot: req.extras.carry_snapshot.clone(),
                carry_snapshot_oid: req.extras.carry_snapshot_oid.clone(),
            };
            let sink = |l: &str| log.note(l);
            // Durable before git runs: a stop from here on leaves a branch Retry can find.
            on_progress(PrepareProgress::Planned {
                branch: branch.clone(),
            })
            .map_err(|e| {
                fail(
                    &log,
                    PreparationFailureReason::Add,
                    true,
                    format!("Could not record the new worktree before making it: {e}"),
                )
            })?;
            if stop_requested(&cancel) {
                return Err(stopped(&log, PreparationFailureReason::Add));
            }
            let created = create_worktree_cancellable(git, &input, &sink, cancel.clone())
                .await
                .map_err(|e| {
                    let (reason, can_retry) = git_reason(e.reason);
                    fail(&log, reason, can_retry, e.detail)
                })?;
            let checkout = CreatedCheckout {
                path: created.path.to_string_lossy().into_owned(),
                branch: branch.clone(),
            };
            // Recorded before the lock goes, so the checkout is never unowned; the creation lock
            // is released before the setup script, so cancelling a long setup leaves no lock.
            let recorded = on_progress(PrepareProgress::Created(checkout.clone()));
            release_worktree(git, &req.project_root, &created).await;
            if let Err(e) = recorded {
                // Not continued unrecorded: the failure carries the checkout to the card, where
                // a Retry finds it.
                let mut f = fail(
                    &log,
                    PreparationFailureReason::Add,
                    true,
                    format!("Could not record the new worktree {}: {e}", checkout.path),
                );
                f.created = Some(Box::new(checkout));
                return Err(f);
            }
            // A stop during creation took effect only now, with the checkout recorded and
            // unlocked: Retry continues in it. Setup never ran.
            if stop_requested(&cancel) {
                let mut failure = stopped(&log, PreparationFailureReason::Add);
                failure.created = Some(Box::new(checkout));
                return Err(failure);
            }
            if let (Some(reference), Some(oid)) =
                (&req.extras.carry_snapshot, &created.carry_snapshot_oid)
            {
                cleanup_carried_snapshot(git, &req.project_root, reference, oid, false)
                    .await
                    .map_err(|e| {
                        let mut f = fail(&log, PreparationFailureReason::Add, true, e.detail);
                        f.created = Some(Box::new(checkout.clone()));
                        f
                    })?;
                #[cfg(any(test, feature = "test-support"))]
                {
                    let pause = test_hooks::AFTER_DELETE.lock().unwrap().remove(reference);
                    if let Some(pause) = pause {
                        pause.ready.notify_one();
                        pause.release.notified().await;
                    }
                }
                on_progress(PrepareProgress::SnapshotConsumed {
                    reference: reference.clone(),
                    oid: oid.clone(),
                })
                .map_err(|e| {
                    let mut f = fail(
                        &log,
                        PreparationFailureReason::Add,
                        true,
                        format!("Could not record snapshot consumption: {e}"),
                    );
                    f.created = Some(Box::new(checkout.clone()));
                    f
                })?;
            }
            run_setup(
                &created.path,
                req,
                created.scratch.as_deref(),
                approval,
                &log,
                cancel.clone(),
            )
            .await
            .map_err(|mut f| {
                f.created = Some(Box::new(checkout));
                f
            })?;
            let mut workspace = initial_workspace(&req.project_root, &req.strategy);
            workspace.worktree_path = Some(created.path.to_string_lossy().into_owned());
            workspace.branch = Some(branch);
            workspace.managed = !created.outside_managed_root;
            workspace.preparation = Some(WorktreePreparation::Ready);
            Ok(Prepared { workspace })
        }
    }
}

async fn cleanup_carried_snapshot(
    git: &Git,
    root: &Path,
    reference: &str,
    oid: &str,
    allow_missing: bool,
) -> Result<(), super::git::GitCommandError> {
    #[cfg(any(test, feature = "test-support"))]
    if test_hooks::FAIL_CLEANUP.lock().unwrap().remove(reference) {
        return Err(super::git::GitCommandError::new(
            "fork snapshot cleanup",
            root,
            GitFailureReason::Carry,
            "Injected snapshot cleanup failure",
        ));
    }
    let result = git
        .run(
            "fork snapshot cleanup",
            root,
            &["update-ref", "-d", reference, oid],
            super::git::GitOptions::default(),
        )
        .await;
    match result {
        Ok(_) => Ok(()),
        Err(error) if allow_missing => {
            let symbolic = git
                .run(
                    "fork snapshot inspection",
                    root,
                    &["symbolic-ref", "--quiet", reference],
                    super::git::GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await?;
            if symbolic.exit_code != Some(1) {
                return Err(error);
            }
            let exists = git
                .run(
                    "fork snapshot inspection",
                    root,
                    &["show-ref", "--verify", "--quiet", reference],
                    super::git::GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await?;
            if exists.exit_code == Some(1) {
                Ok(())
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

/// Whether a Retry can continue in the worktree an earlier attempt made: it is still a checkout
/// of this project's repository at that path, on that branch.
async fn resumable(git: &Git, req: &PrepareRequest, resume: &CreatedCheckout) -> bool {
    let roots = managed_worktrees_directories(
        &req.worktrees_directory,
        &[],
        &req.default_dir,
        req.home.as_deref(),
    );
    let path = Path::new(&resume.path);
    let Ok(check) = check_worktree_path(git, &req.project_root, path, &roots).await else {
        return false;
    };
    let same_path = match (path.canonicalize(), check.worktree_root.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    same_path && check.same_repository && check.branch.as_deref() == Some(resume.branch.as_str())
}

/// Runs the worktree's setup script after checking the SHA-256 approval policy and wiring
/// `GOAT_SCRATCH` plus the shared `pnpm` store into its environment.
async fn run_setup(
    worktree: &Path,
    req: &PrepareRequest,
    scratch: Option<&Path>,
    approval: &SetupScriptApproval,
    log: &Log,
    cancel: Cancel,
) -> Result<(), PreparationFailure> {
    // Stopped before setup began: not a setup failure.
    if stop_requested(&cancel) {
        return Err(stopped(log, PreparationFailureReason::Add));
    }
    if req.extras.skip_setup {
        return Ok(());
    }
    let data_dir = req.default_dir.parent().unwrap_or(&req.default_dir);
    let Some((script, file_origin)) =
        resolve_project_setup_with_source(data_dir, &req.project_root, worktree).map_err(|e| {
            fail(
                log,
                PreparationFailureReason::SetupScript,
                true,
                format!("Could not read repository action policy: {e}"),
            )
        })?
    else {
        return Ok(());
    };
    let gate_err = |mut err| {
        // Script names are untrusted too: only a plain label reaches the error, log, or
        // persisted approval item.
        let safe_name = super::redact::setup_name_preview(&script.name);
        match &mut err {
            super::setup_script::ScriptDigestError::Unapproved { script_name, .. }
            | super::setup_script::ScriptDigestError::DigestMismatch { script_name, .. } => {
                *script_name = safe_name.to_string();
            }
            _ => {}
        }
        let approval_digest = match &err {
            super::setup_script::ScriptDigestError::Unapproved { digest, .. } => {
                Some(digest.clone())
            }
            super::setup_script::ScriptDigestError::DigestMismatch { actual, .. } => {
                Some(actual.clone())
            }
            _ => None,
        };
        let mut failure = fail(
            log,
            PreparationFailureReason::SetupScript,
            approval_digest.is_some(),
            super::redact::redact_preview(&format!(
                "Setup script refused by SHA-256 verification gate: {err}"
            )),
        );
        failure.setup_script_approval = approval_digest.map(|digest| {
            Box::new(goat2_contracts::SetupScriptApproval {
                name: safe_name.to_string(),
                command: super::redact::setup_command_preview(&script.command).to_string(),
                digest,
            })
        });
        failure
    };
    let verified_digest = match approval {
        SetupScriptApproval::FromDataDir => {
            if !setup_script_digest_enforcement_env_enabled() {
                None
            } else {
                let approved =
                    ApprovedScriptDigests::load_from_data_dir(data_dir).map_err(gate_err)?;
                Some(
                    verify_setup_script_digest_for_project(
                        &req.project_root,
                        worktree,
                        &script,
                        &approved,
                    )
                    .map_err(gate_err)?,
                )
            }
        }
        SetupScriptApproval::StrictFromDataDir => {
            let approved = ApprovedScriptDigests::load_from_data_dir(data_dir).map_err(gate_err)?;
            Some(
                verify_setup_script_digest_for_project(
                    &req.project_root,
                    worktree,
                    &script,
                    &approved,
                )
                .map_err(gate_err)?,
            )
        }
        SetupScriptApproval::Explicit(approved) => Some(
            verify_setup_script_digest_for_project(&req.project_root, worktree, &script, approved)
                .map_err(gate_err)?,
        ),
    };
    let resolved_scratch = match scratch {
        Some(existing) => Some(existing.to_path_buf()),
        None => resolve_worktree_scratch_dir(req.home.as_deref(), &req.default_dir, worktree).ok(),
    };
    // The setup script uses the checkout: a cleanup removing it holds it exclusively, so the
    // script never runs in a folder that is being moved.
    let hold = super::lease::try_share(worktree).map_err(|reason| {
        fail(
            log,
            PreparationFailureReason::SetupScript,
            true,
            reason.to_string(),
        )
    })?;
    if let Some(digest) = verified_digest {
        log.note(&format!(
            "Running verified setup script \"{}\" (sha256:{}): {}",
            super::redact::setup_name_preview(&script.name),
            &digest[..12],
            super::redact::setup_command_preview(&script.command)
        ));
    } else {
        log.note(&format!(
            "Running setup script \"{}\": {}",
            super::redact::setup_name_preview(&script.name),
            super::redact::setup_command_preview(&script.command)
        ));
    }
    let lines = log.0.clone();
    let on_line: Arc<dyn Fn(&str) + Send + Sync> =
        Arc::new(move |l: &str| lines.lock().unwrap().append(l));
    #[cfg(any(test, feature = "test-support"))]
    if let Some(contents) = test_hooks::REPLACE_SETUP_BEFORE_SPAWN
        .lock()
        .unwrap()
        .remove(&req.project_root)
    {
        std::fs::write(worktree.join("goat.json"), contents).unwrap();
    }
    if script.is_async() {
        // Last point a stop prevents it: once handed off, an async script runs on its own.
        if stop_requested(&cancel) {
            return Err(stopped(log, PreparationFailureReason::SetupScript));
        }
        let (shell, script, root, wt, home, scratch_dir) = (
            req.shell.clone(),
            script.clone(),
            req.project_root.clone(),
            worktree.to_path_buf(),
            req.home.clone(),
            resolved_scratch,
        );
        let policy_dir = file_origin.then(|| data_dir.to_path_buf());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            // Held for as long as the script runs.
            let _hold = hold;
            let env_opts = SetupScriptEnvOptions {
                scratch_dir: scratch_dir.as_deref(),
                home: home.as_deref(),
            };
            match run_setup_script_guarded_with_started(
                &shell,
                &script,
                &root,
                &wt,
                &env_opts,
                on_line,
                None,
                policy_dir.as_deref(),
                Some(started_tx),
            )
            .await
            {
                Ok(done) if done.exit_code == Some(0) => {}
                Ok(done) => {
                    tracing::warn!(worktree = %wt.display(), exit = ?done.exit_code, "async setup script failed")
                }
                Err(e) => {
                    tracing::warn!(worktree = %wt.display(), error = %e, "async setup script did not start")
                }
            }
        });
        match tokio::time::timeout(std::time::Duration::from_secs(30), started_rx).await {
            Ok(Ok(Ok(()))) => return Ok(()),
            Ok(Ok(Err(e)))
                if file_origin
                    && e.kind() == std::io::ErrorKind::PermissionDenied
                    && e.to_string()
                        == "Repository setup action disabled or changed before execution" =>
            {
                return Ok(());
            }
            Ok(Ok(Err(e))) => {
                return Err(fail(
                    log,
                    PreparationFailureReason::SetupScript,
                    true,
                    format!("Setup script did not start: {e}"),
                ));
            }
            Ok(Err(_)) => {
                return Err(fail(
                    log,
                    PreparationFailureReason::SetupScript,
                    true,
                    "Setup script did not start".to_owned(),
                ));
            }
            Err(_) => {
                task.abort();
                return Err(fail(
                    log,
                    PreparationFailureReason::SetupScript,
                    true,
                    "Setup script start timed out".to_owned(),
                ));
            }
        }
    }
    let _hold = hold;
    let env_opts = SetupScriptEnvOptions {
        scratch_dir: resolved_scratch.as_deref(),
        home: req.home.as_deref(),
    };
    let stop = cancel.clone();
    match run_setup_script_guarded(
        &req.shell,
        &script,
        &req.project_root,
        worktree,
        &env_opts,
        on_line,
        cancel,
        file_origin.then_some(data_dir),
    )
    .await
    {
        Ok(done) if done.exit_code == Some(0) => {
            log.note("Setup script exited with 0.");
            Ok(())
        }
        Ok(done) => {
            let code = done
                .exit_code
                .map_or_else(|| "no exit code".to_owned(), |c| c.to_string());
            Err(fail(
                log,
                PreparationFailureReason::SetupScript,
                true,
                format!("Setup script exited with {code}."),
            ))
        }
        Err(e)
            if file_origin
                && e.kind() == std::io::ErrorKind::PermissionDenied
                && e.to_string()
                    == "Repository setup action disabled or changed before execution" =>
        {
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted && stop_requested(&stop) => {
            Err(stopped(log, PreparationFailureReason::SetupScript))
        }
        Err(e) => Err(fail(
            log,
            PreparationFailureReason::SetupScript,
            true,
            format!("Setup script did not start: {e}"),
        )),
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    pub static REPLACE_SETUP_BEFORE_SPAWN: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, String>>,
    > = std::sync::LazyLock::new(Default::default);
    pub static FAIL_CLEANUP: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashSet<String>>,
    > = std::sync::LazyLock::new(Default::default);
    pub struct Pause {
        pub ready: tokio::sync::Notify,
        pub release: tokio::sync::Notify,
    }
    pub static AFTER_DELETE: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<Pause>>>,
    > = std::sync::LazyLock::new(Default::default);
}
