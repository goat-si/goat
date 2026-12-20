//! WebSocket handlers for forge & Git status reads (`git_status`, `forge_providers`,
//! `pull_request_get`, `thread_pull_request`) and the `subscribe_pull_request` visibility-lease
//! polling subscription (Part 3, lane P3-G).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, HostFrame,
    PullRequestCheckStatus, PullRequestChecksState, PullRequestDetail, PullRequestState, ThreadId,
    ThreadKind,
};
use serde_json::Value;

use super::PullRequestRef;
use super::github_app::GithubAppError;
use super::host::{
    ForgeHost, ForgeHostError, ForgePollCadence, GitRunActionError, GitStatusReadOptions,
    PullRequestListError, PullRequestListInput, PullRequestSearchInput,
};
use crate::api::{Reason, WsHost, command_error};
use crate::worktree::fs_gate::{self, FsGateError};
use crate::worktree::wiring::WorktreeCwdError;
use crate::ws::remote_panel::validate::{fs_gate_error, thread_cwd_error};

pub mod apply_patch;
mod pr_reads;
pub mod pr_writes;

/// Map [`ForgeHostError`] to a wire [`CommandError`] (v1 `AgentSurfaceError` shape).
pub fn map_forge_error(err: ForgeHostError) -> CommandError {
    match err {
        ForgeHostError::InvalidRequest(msg) => command_error(Reason::InvalidRequest, msg),
        ForgeHostError::Precondition(msg) => CommandError {
            code: AgentSurfaceErrorCode::FailedPrecondition,
            reason: "failed_precondition".to_owned(),
            message: msg,
            retryable: false,
            details: None,
        },
        ForgeHostError::RetryablePrecondition(msg) => CommandError {
            code: AgentSurfaceErrorCode::FailedPrecondition,
            reason: "failed_precondition".to_owned(),
            message: msg,
            retryable: true,
            details: None,
        },
        ForgeHostError::NotFound(msg) => CommandError {
            code: AgentSurfaceErrorCode::NotFound,
            reason: "not_found".to_owned(),
            message: msg,
            retryable: false,
            details: None,
        },
        ForgeHostError::NotAllowed(msg) => command_error(Reason::NotAllowed, msg),
        ForgeHostError::Unavailable(msg) => command_error(Reason::NotAvailable, msg),
        ForgeHostError::Disabled(msg) => {
            let mut error = command_error(Reason::NotAvailable, msg);
            error.reason = "forge_disabled".into();
            error
        }
        ForgeHostError::RateLimited { retry_at } => CommandError {
            code: AgentSurfaceErrorCode::ResourceExhausted,
            reason: "rate_limited".into(),
            message: "Forge rate limit reached".into(),
            retryable: true,
            details: retry_at.map(|n| serde_json::json!({"retryAt":n})),
        },
        ForgeHostError::Busy(msg) => CommandError {
            code: AgentSurfaceErrorCode::ResourceExhausted,
            reason: "busy".to_owned(),
            message: msg,
            retryable: true,
            details: None,
        },
        ForgeHostError::Timeout(msg) => CommandError {
            code: AgentSurfaceErrorCode::Timeout,
            reason: "timeout".to_owned(),
            message: msg,
            retryable: true,
            details: None,
        },
        ForgeHostError::Failed(msg) => command_error(Reason::Internal, msg),
        ForgeHostError::PartialRerunUnknown { accepted_runs } => {
            let mut error = command_error(Reason::UnknownOutcome, "The rerun outcome is unknown.");
            error.retryable = false;
            error.details = Some(serde_json::json!({"acceptedRuns": accepted_runs}));
            error
        }
        ForgeHostError::Partial { message, recovery } => CommandError {
            code: AgentSurfaceErrorCode::FailedPrecondition,
            reason: "partial_checkout".into(),
            message: if recovery.is_empty() {
                message
            } else {
                format!("{message} {}", recovery.join(" "))
            },
            retryable: false,
            details: Some(serde_json::json!({"partial": true, "recovery": recovery})),
        },
    }
}

fn map_list_error(err: PullRequestListError) -> CommandError {
    let err = match err {
        PullRequestListError::ChosenAccount(message) => {
            return CommandError {
                code: AgentSurfaceErrorCode::Unauthenticated,
                reason: "authentication_required".into(),
                message,
                retryable: false,
                details: None,
            };
        }
        PullRequestListError::Forge(error) => error,
    };
    match err {
        super::ForgeError::PayloadTooLarge => CommandError {
            code: AgentSurfaceErrorCode::InvalidRequest,
            reason: "payload_too_large".into(),
            message: "Pull request list is too large; narrow it with filters.".into(),
            retryable: false,
            details: None,
        },
        super::ForgeError::BadRequest => CommandError {
            code: AgentSurfaceErrorCode::InvalidRequest,
            reason: "bad_request".into(),
            message: "Invalid pull request list request.".into(),
            retryable: false,
            details: None,
        },
        super::ForgeError::Unauthenticated => CommandError {
            code: AgentSurfaceErrorCode::Unauthenticated,
            reason: "authentication_required".into(),
            message: "Forge authentication required. Sign in with `gh auth login` on this host (or set GH_TOKEN), then retry.".into(),
            retryable: false,
            details: None,
        },
        super::ForgeError::Forbidden => CommandError {
            code: AgentSurfaceErrorCode::PermissionDenied,
            reason: "forbidden".into(),
            message: "Forge access forbidden".into(),
            retryable: false,
            details: None,
        },
        super::ForgeError::NoRepository => CommandError {
            code: AgentSurfaceErrorCode::Unavailable,
            reason: "no_repository".into(),
            message: "No supported repository origin found.".into(),
            retryable: false,
            details: None,
        },
        other => map_forge_error(other.into()),
    }
}

/// Map [`GitRunActionError`] to a wire [`CommandError`], preserving `completed` step details on
/// partial failure after repository mutation.
pub fn map_git_action_error(err: GitRunActionError) -> CommandError {
    let mut mapped = map_forge_error(err.error);
    if err.completed.is_some() {
        mapped.details = err.completed;
    }
    mapped
}

/// The disk probes the confinement scan runs at once for roots that do not lexically hold the cwd.
const KNOWN_ROOT_PROBES: usize = 8;

/// One root a cwd may lie in: a live thread's folder (from its card; it counts only once
/// [resolve_thread_cwd] confirms it on disk) or a live registered project's root.
struct KnownRoot {
    path: PathBuf,
    card: Option<goat2_contracts::ThreadCard>,
}

/// Every known workspace root on this host from the cards and projects alone, without touching
/// the disk (live user threads, live thread worktrees and live registered projects; mirrors v1
/// `KnownWorkspaces` and `core/commands.rs` P3-F).
fn known_roots(host: &dyn WsHost) -> Vec<KnownRoot> {
    let mut known: Vec<KnownRoot> = host
        .store()
        .cards()
        .into_iter()
        .filter(|card| {
            card.archived_at.is_none()
                && (card.kind == ThreadKind::User || card.workspace.is_some())
        })
        .filter_map(|card| {
            let path = crate::worktree::wiring::thread_cwd_candidate(&card)?;
            (!path.trim().is_empty()).then(|| KnownRoot {
                path: PathBuf::from(path),
                card: Some(card),
            })
        })
        .collect();
    if let Ok(projects_rx) = host.watch_projects() {
        for project in projects_rx.borrow().iter() {
            if project.archived_at.is_none() && !project.workspace_root.as_str().is_empty() {
                known.push(KnownRoot {
                    path: PathBuf::from(project.workspace_root.as_str()),
                    card: None,
                });
            }
        }
    }
    known
}

/// The root as `known_workspace` compares it (canonical, else lexical), after confirming a thread's
/// folder as [resolve_thread_cwd] does: `Ok(None)` when it does not count, `Err` when its folder
/// does not answer. Every disk touch is bounded (fs_gate).
async fn confirmed_root(root: KnownRoot) -> Result<Option<PathBuf>, FsGateError> {
    let path = match &root.card {
        Some(card) => match crate::worktree::wiring::resolve_thread_cwd(card).await {
            Ok(path) if !path.trim().is_empty() => PathBuf::from(path),
            Ok(_) => return Ok(None),
            Err(WorktreeCwdError::NotResponding(err)) => return Err(err),
            Err(_) => return Ok(None),
        },
        None => root.path,
    };
    let probe_path = path.clone();
    fs_gate::probe(path, move || {
        crate::files::file_io::canonical_known_root(&probe_path)
    })
    .await
}

/// Whether the canonical `real` lies inside one of `roots` (v1 `KnownWorkspaces.contains`). The
/// roots that lexically hold `cwd` go first (the usual match, found without probing unrelated
/// folders), then the rest a few at a time within a bound. A root whose folder does not answer is
/// skipped; when nothing matched and one was skipped, the answer is "not responding" (the skipped
/// one might have held it).
async fn inside_known_roots(
    cwd: &Path,
    real: &Path,
    roots: Vec<KnownRoot>,
) -> Result<bool, FsGateError> {
    let (near, far): (Vec<KnownRoot>, Vec<KnownRoot>) = roots
        .into_iter()
        .partition(|root| cwd.starts_with(&root.path));
    let mut skipped: Option<FsGateError> = None;
    let matches = |resolved: &PathBuf| {
        crate::files::file_io::inside_known_root(real, std::slice::from_ref(resolved))
    };
    for root in near {
        match confirmed_root(root).await {
            Ok(Some(resolved)) if matches(&resolved) => return Ok(true),
            Ok(_) => {}
            Err(err) => {
                skipped.get_or_insert(err);
            }
        }
    }
    let mut pending = far.into_iter();
    let mut running = tokio::task::JoinSet::new();
    let deadline = tokio::time::Instant::now() + 2 * fs_gate::PROBE_TIMEOUT;
    loop {
        while running.len() < KNOWN_ROOT_PROBES
            && let Some(root) = pending.next()
        {
            running.spawn(confirmed_root(root));
        }
        let next = match tokio::time::timeout_at(deadline, running.join_next()).await {
            Ok(Some(next)) => next,
            Ok(None) => break,
            Err(_) => {
                return Err(FsGateError::Busy {
                    path: cwd.display().to_string(),
                });
            }
        };
        match next {
            Ok(Ok(Some(resolved))) if matches(&resolved) => return Ok(true),
            Ok(Ok(_)) => {}
            Ok(Err(err)) => {
                skipped.get_or_insert(err);
            }
            Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
            Err(_) => {}
        }
    }
    match skipped {
        Some(err) => Err(err),
        None => Ok(false),
    }
}

/// Whether `path` lies inside a known workspace root on this host (live thread folders and live
/// registered project roots; v1 `KnownWorkspaces.contains`). Every disk touch is bounded and off
/// the runtime workers (fs_gate): a folder that does not answer gives `workspace_not_responding`.
/// A path that does not resolve on disk is not inside any root.
#[allow(clippy::result_large_err)]
pub async fn inside_known_workspace(host: &dyn WsHost, path: &Path) -> Result<bool, CommandError> {
    if !path.is_absolute() {
        return Ok(false);
    }
    let probe_path = path.to_path_buf();
    let Ok(Some(real)) = fs_gate::probe(path.to_path_buf(), move || {
        if !std::fs::metadata(&probe_path)?.is_dir() {
            return Ok::<_, std::io::Error>(None);
        }
        std::fs::canonicalize(&probe_path).map(Some)
    })
    .await
    .map_err(fs_gate_error)?
    else {
        return Ok(false);
    };
    inside_known_roots(path, &real, known_roots(host))
        .await
        .map_err(fs_gate_error)
}

/// Whether `cwd` is exactly a registered root (a live project root, or a live thread's folder
/// that still resolves to it).
async fn registered_root(host: &dyn WsHost, cwd: &Path) -> Result<bool, FsGateError> {
    for root in known_roots(host)
        .into_iter()
        .filter(|root| root.path == cwd)
    {
        let Some(card) = root.card else {
            return Ok(true);
        };
        match crate::worktree::wiring::resolve_thread_cwd(&card).await {
            Ok(path) if Path::new(&path) == cwd => return Ok(true),
            Err(WorktreeCwdError::NotResponding(err)) => return Err(err),
            _ => {}
        }
    }
    Ok(false)
}

/// Resolve the thread's primary workspace path (preferring worktree, then workspace root, then
/// user thread engine cwd). `Ok(None)` when a worktree thread's directory is missing or
/// unreadable on disk; `workspace_not_responding` when its disk does not answer in time.
#[allow(clippy::result_large_err)]
pub async fn thread_cwd_for_card(
    card: &goat2_contracts::ThreadCard,
) -> Result<Option<PathBuf>, CommandError> {
    let has_workspace = card.workspace.as_ref().is_some_and(|w| {
        w.worktree_path
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
            || !w.root.trim().is_empty()
    });
    if !(has_workspace || card.kind == ThreadKind::User) {
        return Ok(None);
    }
    match crate::worktree::wiring::resolve_thread_cwd(card).await {
        Ok(cwd) => Ok((!cwd.trim().is_empty()).then(|| PathBuf::from(cwd))),
        Err(WorktreeCwdError::NotResponding(err)) => Err(fs_gate_error(err)),
        Err(_) => Ok(None),
    }
}

/// Enforce workspace confinement (`known_workspace`) and optional thread workspace binding on
/// `cwd` before running any git/forge operation or opening a PR surface lease. Every disk touch is
/// bounded and off the runtime workers (fs_gate): a folder that does not answer gives
/// `workspace_not_responding`.
#[allow(clippy::result_large_err)]
pub async fn validate_cwd_and_thread(
    host: &dyn WsHost,
    cwd: PathBuf,
    thread_id: Option<&ThreadId>,
) -> Result<(), CommandError> {
    if !cwd.is_absolute() {
        return Err(command_error(
            Reason::InvalidRequest,
            "cwd must be an absolute path.",
        ));
    }
    let Some(cwd_str) = cwd.to_str().map(str::to_owned) else {
        return Err(command_error(
            Reason::InvalidRequest,
            "cwd must be valid UTF-8.",
        ));
    };

    // `Some(root)` when a thread is named: its folder, or `None` when it has none to bind to.
    let thread_root: Option<Option<PathBuf>> = match thread_id {
        Some(tid) => {
            let Some(card) = host.store().card(tid) else {
                return Err(command_error(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(command_error(Reason::NotAllowed, "thread is archived"));
            }
            let resolved = crate::worktree::wiring::resolve_thread_cwd(&card)
                .await
                .map_err(thread_cwd_error)?;
            Some(
                ((card.kind == ThreadKind::User || card.workspace.is_some())
                    && !resolved.trim().is_empty())
                .then(|| PathBuf::from(resolved)),
            )
        }
        None => None,
    };

    let probe_cwd = cwd_str.clone();
    let real = fs_gate::probe(cwd.clone(), move || {
        crate::files::file_io::canonical_workspace_cwd(&probe_cwd)
    })
    .await
    .map_err(fs_gate_error)?;
    let known = match &real {
        Some(real) => inside_known_roots(&cwd, real, known_roots(host))
            .await
            .map_err(fs_gate_error)?,
        None => false,
    };
    if !known {
        // Canonicalization cannot establish confinement for a missing folder. Only classify
        // an exact registered root (and, when supplied, exact thread root) as unavailable;
        // this remains a refusal and never authorizes an operation on a lexical path.
        let bound = thread_root
            .as_ref()
            .is_none_or(|root| root.as_ref() == Some(&cwd));
        if bound && registered_root(host, &cwd).await.map_err(fs_gate_error)? {
            let probe_cwd = cwd.clone();
            let missing = fs_gate::probe(cwd.clone(), move || !probe_cwd.is_dir())
                .await
                .map_err(fs_gate_error)?;
            if missing {
                return Err(command_error(
                    Reason::NotAvailable,
                    "Workspace folder is unavailable.",
                ));
            }
        }
        return Err(command_error(
            Reason::NotAllowed,
            "cwd is outside known workspaces",
        ));
    }
    if let Some(root) = thread_root {
        let inside = match (root, &real) {
            (Some(root), Some(real)) => {
                let probe_root = root.clone();
                fs_gate::probe(root, move || {
                    crate::files::file_io::canonical_known_root(&probe_root)
                })
                .await
                .map_err(fs_gate_error)?
                .is_some_and(|resolved| {
                    crate::files::file_io::inside_known_root(real, std::slice::from_ref(&resolved))
                })
            }
            _ => false,
        };
        if !inside {
            return Err(command_error(
                Reason::NotAllowed,
                "cwd does not belong to the specified thread",
            ));
        }
    }
    Ok(())
}

pub enum ForgeReadRequest {
    PrWriteRead(pr_writes::PrWriteRequest),
    PrRead {
        cwd: PathBuf,
        thread_id: Option<ThreadId>,
        read: pr_reads::PrRead,
    },
    PullRequestList {
        cwd: PathBuf,
        host: Option<String>,
        repository: Option<String>,
        query: Option<String>,
        author: Option<String>,
        draft: Option<bool>,
        review: Option<String>,
        checks: Option<String>,
        labels: Option<Vec<String>>,
        state: goat2_contracts::PullRequestListState,
        involvement: goat2_contracts::PullRequestInvolvement,
        limit: u8,
        cursor: Option<goat2_contracts::PullRequestListCursor>,
        refresh: bool,
    },
    PullRequestSearch {
        cwd: PathBuf,
        input: PullRequestSearchInput,
    },
    GitStatus {
        cwd: PathBuf,
        thread_id: Option<ThreadId>,
        include_pr: bool,
        include_branch_changes: bool,
        refresh_upstream: bool,
        pr_templates_base: Option<String>,
        pr_templates_target_parent: bool,
        include_repository_parent: bool,
    },
    VcsRefreshUpstream {
        cwd: PathBuf,
        thread_id: Option<ThreadId>,
        include_pr: bool,
        include_branch_changes: bool,
    },
    ForgeProviders {
        cwd: Option<PathBuf>,
    },
    /// GitHub App device sign-in (forge lane L2). Local host only.
    GithubApp {
        action: goat2_contracts::ForgeGithubAppAction,
        host: Option<String>,
    },
    PullRequestGet {
        cwd: PathBuf,
        pull_request: goat2_contracts::PullRequestRef,
        include_detail: bool,
        refresh: bool,
    },
    ThreadPullRequest {
        thread_id: ThreadId,
        refresh: bool,
    },
}

/// One forge/git read frame taken apart for execution outside the host command lock.
pub struct TakenRead {
    pub req_id: String,
    key: String,
    args: Value,
    pub request: ForgeReadRequest,
}

impl TakenRead {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn args(&self) -> Value {
        self.args.clone()
    }
}

/// Extract a read-only forge/git frame, or return any other frame untouched.
#[allow(clippy::result_large_err)]
pub fn take_read_frame(frame: ClientFrame) -> Result<TakenRead, ClientFrame> {
    let issue_read =
        matches!(&frame, ClientFrame::IssueWrite { input, .. } if !input.is_mutation());
    if !issue_read
        && !matches!(
            frame,
            ClientFrame::GitStatus { .. }
                | ClientFrame::VcsRefreshUpstream { .. }
                | ClientFrame::ForgeProviders { .. }
                | ClientFrame::ForgeGithubApp { .. }
                | ClientFrame::PullRequestList { .. }
                | ClientFrame::PullRequestSearch { .. }
                | ClientFrame::PullRequestGet { .. }
                | ClientFrame::PullRequestCapabilities { .. }
                | ClientFrame::PullRequestReviewerCandidates { .. }
                | ClientFrame::PullRequestLabelCandidates { .. }
                | ClientFrame::PullRequestBaseCandidates { .. }
                | ClientFrame::PullRequestMilestoneCandidates { .. }
                | ClientFrame::PullRequestAssigneeCandidates { .. }
                | ClientFrame::PullRequestCheckLog { .. }
                | ClientFrame::IssueGet { .. }
                | ClientFrame::IssueComments { .. }
                | ClientFrame::IssueSearch { .. }
                | ClientFrame::PullRequestWorkflowRuns { .. }
                | ClientFrame::PullRequestDeployments { .. }
                | ClientFrame::PullRequestTimeline { .. }
                | ClientFrame::PullRequestViewedFiles { .. }
                | ClientFrame::PullRequestDiff { .. }
                | ClientFrame::PullRequestDiffFileContents { .. }
                | ClientFrame::PullRequestLinkedThreads { .. }
                | ClientFrame::ThreadPullRequest { .. }
        )
    {
        return Err(frame);
    }
    let mut args = serde_json::to_value(&frame).unwrap_or(Value::Null);
    if let Some(obj) = args.as_object_mut() {
        obj.remove("reqId");
    }
    let frame = match pr_writes::take_read(frame, args.clone()) {
        Ok(taken) => return Ok(taken),
        Err(frame) => frame,
    };
    match frame {
        ClientFrame::GitStatus {
            req_id,
            client_request_id,
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            refresh_upstream,
            pr_templates_base,
            pr_templates_target_parent,
            include_repository_parent,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::GitStatus {
                cwd: PathBuf::from(cwd.as_str()),
                thread_id,
                include_pr: include_pr == Some(true),
                include_branch_changes: include_branch_changes == Some(true),
                refresh_upstream: refresh_upstream == Some(true),
                pr_templates_base,
                pr_templates_target_parent: pr_templates_target_parent == Some(true),
                include_repository_parent: include_repository_parent == Some(true),
            },
        }),
        ClientFrame::VcsRefreshUpstream {
            req_id,
            client_request_id,
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::VcsRefreshUpstream {
                cwd: PathBuf::from(cwd.as_str()),
                thread_id,
                include_pr: include_pr == Some(true),
                include_branch_changes: include_branch_changes == Some(true),
            },
        }),
        ClientFrame::ForgeProviders {
            req_id,
            client_request_id,
            cwd,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::ForgeProviders {
                cwd: cwd.map(|c| PathBuf::from(c.as_str())),
            },
        }),
        // `machine` naming another machine is routed there before this (ws remote_settings); one
        // naming this machine runs here.
        ClientFrame::ForgeGithubApp {
            req_id,
            client_request_id,
            action,
            host,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::GithubApp { action, host },
        }),
        ClientFrame::PullRequestList {
            req_id,
            client_request_id,
            cwd,
            host,
            repository,
            query,
            author,
            draft,
            review,
            checks,
            labels,
            state,
            involvement,
            limit,
            cursor,
            refresh,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::PullRequestList {
                cwd: PathBuf::from(cwd.as_str()),
                host,
                repository,
                query,
                author,
                draft,
                review,
                checks,
                labels,
                state,
                involvement,
                limit,
                cursor,
                refresh: refresh == Some(true),
            },
        }),
        ClientFrame::PullRequestSearch {
            req_id,
            client_request_id,
            cwd,
            host,
            relation,
            state,
            repositories,
            organizations,
            query,
            limit,
            cursor,
            refresh,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::PullRequestSearch {
                cwd: PathBuf::from(cwd.as_str()),
                input: PullRequestSearchInput {
                    cwd: PathBuf::from(cwd.as_str()),
                    host,
                    relation,
                    state,
                    repositories,
                    organizations,
                    query,
                    limit,
                    cursor,
                    refresh: refresh == Some(true),
                },
            },
        }),
        ClientFrame::PullRequestGet {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            include_detail,
            refresh,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::PullRequestGet {
                cwd: PathBuf::from(cwd.as_str()),
                pull_request,
                include_detail: include_detail == Some(true),
                refresh: refresh == Some(true),
            },
        }),
        ClientFrame::ThreadPullRequest {
            req_id,
            client_request_id,
            thread_id,
            refresh,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::ThreadPullRequest {
                thread_id,
                refresh: refresh == Some(true),
            },
        }),
        other => pr_reads::take(other, args),
    }
}

/// Reserve `clientRequestId` and execute one forge/git read outside the host command lock.
pub async fn serve_read(host: &dyn WsHost, taken: TakenRead) -> HostFrame {
    if let Err(error) = host.reserve_read(&taken.key, taken.args).await {
        return HostFrame::command_err(taken.req_id, error);
    }
    let Some(forge) = host.forge() else {
        return HostFrame::command_err(taken.req_id, missing_forge_error(&taken.request));
    };
    match execute_read(host, &forge, taken.request).await {
        Ok(value) => HostFrame::command_ok(taken.req_id, value),
        Err(error) => HostFrame::command_err(taken.req_id, error),
    }
}

/// Shared local and peer mapping when no forge coordinator is available.
pub fn missing_forge_error(request: &ForgeReadRequest) -> CommandError {
    if matches!(
        request,
        ForgeReadRequest::PullRequestList { .. }
            | ForgeReadRequest::PullRequestSearch { .. }
            | ForgeReadRequest::PullRequestGet { .. }
            | ForgeReadRequest::PrRead { .. }
            | ForgeReadRequest::PrWriteRead(..)
            | ForgeReadRequest::ThreadPullRequest { .. }
    ) {
        map_forge_error(ForgeHostError::Disabled(
            "forge service is not configured on this host".into(),
        ))
    } else {
        command_error(Reason::NotAvailable, "forge is not available on this host")
    }
}

pub async fn execute_read(
    host: &dyn WsHost,
    forge: &ForgeHost,
    request: ForgeReadRequest,
) -> Result<CommandValue, CommandError> {
    execute_read_scoped(host, forge, request, None).await
}

/// A peer panel read is scoped to the thread authorized by the receiving host.
pub async fn execute_read_scoped(
    host: &dyn WsHost,
    forge: &ForgeHost,
    request: ForgeReadRequest,
    visible_thread: Option<&ThreadId>,
) -> Result<CommandValue, CommandError> {
    match request {
        ForgeReadRequest::PrWriteRead(request) => pr_writes::execute(host, forge, request).await,
        ForgeReadRequest::PrRead {
            cwd,
            thread_id,
            read,
        } => pr_reads::execute(host, forge, cwd, thread_id, read, visible_thread).await,
        ForgeReadRequest::PullRequestList {
            cwd,
            host: requested_host,
            repository,
            query,
            author,
            draft,
            review,
            checks,
            labels,
            state,
            involvement,
            limit,
            cursor,
            refresh,
        } => {
            validate_cwd_and_thread(host, cwd.clone(), None).await?;
            if !forge.serves_forge() {
                return Err(map_forge_error(ForgeHostError::Disabled(
                    "forge service is not configured on this host".into(),
                )));
            }
            let input = PullRequestListInput {
                cwd,
                host: requested_host,
                repository,
                query,
                author,
                draft,
                review,
                checks,
                labels,
                state,
                involvement,
                limit,
                cursor,
            };
            let page = if refresh {
                forge.pull_request_list_refresh(input).await
            } else {
                forge.pull_request_list(input).await
            }
            .map_err(map_list_error)?;
            Ok(CommandValue {
                pull_request_list: Some(Box::new(page)),
                ..Default::default()
            })
        }
        ForgeReadRequest::PullRequestSearch { cwd, input } => {
            validate_cwd_and_thread(host, cwd, None).await?;
            if !forge.serves_forge() {
                return Err(map_forge_error(ForgeHostError::Disabled(
                    "forge service is not configured on this host".into(),
                )));
            }
            let page = forge
                .pull_request_search(input)
                .await
                .map_err(|error| map_list_error(error.into()))?;
            Ok(CommandValue {
                pull_request_search: Some(Box::new(page)),
                ..Default::default()
            })
        }
        ForgeReadRequest::GitStatus {
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            refresh_upstream,
            pr_templates_base,
            pr_templates_target_parent,
            include_repository_parent,
        } => {
            validate_cwd_and_thread(host, cwd.clone(), thread_id.as_ref()).await?;
            let mut status = forge
                .git_status_with_options(
                    &cwd,
                    thread_id.as_ref(),
                    GitStatusReadOptions {
                        include_pr,
                        include_branch_changes,
                        refresh_upstream,
                    },
                )
                .await
                .map_err(map_forge_error)?;
            let parent = if include_repository_parent
                || (pr_templates_target_parent && pr_templates_base.is_some())
            {
                Some(
                    forge
                        .git_repository_parent(&cwd)
                        .await
                        .map_err(map_forge_error)?,
                )
            } else {
                None
            };
            let parent_remote = if let Some(parent) = parent.as_ref() {
                forge
                    .git_repository_parent_remote(&cwd, parent)
                    .await
                    .map_err(map_forge_error)?
            } else {
                None
            };
            if let Some(base) = pr_templates_base {
                let base = (!base.is_empty()).then_some(base.as_str());
                let templates = if pr_templates_target_parent {
                    let remote = parent_remote.as_deref().ok_or_else(|| {
                        map_forge_error(ForgeHostError::Precondition(
                            "Add and fetch a remote for the fork parent before reading its templates."
                                .into(),
                        ))
                    })?;
                    forge.git_pr_templates_from_remote(&cwd, base, remote).await
                } else {
                    forge.git_pr_templates(&cwd, base).await
                };
                status.pr_templates = Some(templates.map_err(map_forge_error)?);
            }
            if include_repository_parent && let Some(parent) = parent {
                status.repository_parent_remote = parent_remote;
                status.repository_parent = Some((parent.repository, parent.parent));
            }
            Ok(CommandValue {
                git_status: Some(Box::new(status)),
                ..Default::default()
            })
        }
        ForgeReadRequest::VcsRefreshUpstream {
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
        } => {
            validate_cwd_and_thread(host, cwd.clone(), thread_id.as_ref()).await?;
            let status = forge
                .vcs_refresh_upstream(&cwd, thread_id.as_ref(), include_pr, include_branch_changes)
                .await
                .map_err(map_forge_error)?;
            Ok(CommandValue {
                git_status: Some(Box::new(status)),
                ..Default::default()
            })
        }
        ForgeReadRequest::ForgeProviders { cwd } => {
            if let Some(ref cwd_path) = cwd {
                validate_cwd_and_thread(host, cwd_path.clone(), None).await?;
            }
            let providers = forge.forge_providers(cwd).await.map_err(map_forge_error)?;
            Ok(CommandValue {
                forge_providers: Some(providers),
                ..Default::default()
            })
        }
        ForgeReadRequest::GithubApp { action, host } => {
            let Some(app) = forge.github_app() else {
                return Err(command_error(
                    Reason::NotAvailable,
                    "GitHub App sign-in is not available on this host",
                ));
            };
            let status = app.handle(action, host.as_deref()).await.map_err(|error| {
                let reason = match error {
                    GithubAppError::InvalidRequest(_) => Reason::InvalidRequest,
                    GithubAppError::NotConfigured(_) | GithubAppError::Unavailable(_) => {
                        Reason::NotAvailable
                    }
                };
                command_error(reason, error.to_string())
            })?;
            Ok(CommandValue {
                forge_github_app: Some(Box::new(status)),
                ..Default::default()
            })
        }
        ForgeReadRequest::PullRequestGet {
            cwd,
            pull_request,
            include_detail,
            refresh,
        } => {
            validate_cwd_and_thread(host, cwd.clone(), None).await?;
            let (summary, detail) = forge
                .pull_request_get(cwd, pull_request, include_detail, refresh)
                .await
                .map_err(map_forge_error)?;
            Ok(CommandValue {
                pull_request: Some(Box::new(summary)),
                pull_request_detail: detail.map(Box::new),
                ..Default::default()
            })
        }
        ForgeReadRequest::ThreadPullRequest { thread_id, refresh } => {
            let Some(card) = host.store().card(&thread_id) else {
                return Err(command_error(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(command_error(Reason::NotAllowed, "thread is archived"));
            }
            let thread_cwd = thread_cwd_for_card(&card).await?;
            let status = forge
                .thread_pull_request(&thread_id, thread_cwd, refresh)
                .await
                .map_err(map_forge_error)?;
            Ok(CommandValue {
                thread_pull_request: Some(Box::new(status)),
                ..Default::default()
            })
        }
    }
}

fn next_poll_interval(detail: Option<&PullRequestDetail>, cadence: ForgePollCadence) -> Duration {
    let Some(detail) = detail else {
        return cadence.open_interval;
    };
    if detail.summary.state == PullRequestState::Merged {
        return cadence.merged_interval;
    }
    let pending_checks = detail.summary.checks_state == Some(PullRequestChecksState::Pending)
        || detail.checks.as_ref().is_some_and(|checks| {
            checks
                .iter()
                .any(|c| c.status == PullRequestCheckStatus::Pending)
        });
    if pending_checks {
        cadence.checks_pending_interval
    } else {
        cadence.open_interval
    }
}

/// Serve one `subscribe_pull_request` subscription until aborted (`unsubscribe` or disconnect).
///
/// Holds a [`super::host::PrSurfaceLease`] for the entire lifetime of the subscription so
/// dropping/aborting the task closes the `ForgeService` surface immediately and guarantees zero
/// background polling once closed.
pub async fn serve_pull_request_subscription(
    host: Arc<dyn WsHost>,
    forge: Arc<ForgeHost>,
    sub_id: String,
    cwd: PathBuf,
    pull_request: goat2_contracts::PullRequestRef,
    thread_id: Option<ThreadId>,
    send_frame: impl Fn(HostFrame) + Send + Sync,
) {
    if let Err(err) = validate_cwd_and_thread(host.as_ref(), cwd.clone(), thread_id.as_ref()).await
    {
        send_frame(HostFrame::Error {
            sub_id: Some(sub_id),
            req_id: None,
            code: err.reason,
            message: err.message,
        });
        return;
    }
    let pr_ref = PullRequestRef {
        cwd,
        host: pull_request.host,
        repository: pull_request.repository,
        number: pull_request.number,
    };
    let lease = match forge.open_pr_surface(pr_ref.clone()).await {
        Ok(lease) => lease,
        Err(err) => {
            let mapped = map_forge_error(err);
            send_frame(HostFrame::Error {
                sub_id: Some(sub_id),
                req_id: None,
                code: mapped.reason,
                message: mapped.message,
            });
            return;
        }
    };
    let mut invalidations = forge.subscribe_invalidations();
    let cadence = forge.poll_cadence();
    let mut last_sent: Option<PullRequestDetail> = None;

    loop {
        match lease.read_detail().await {
            Ok(detail) => {
                if last_sent.as_ref() != Some(&detail) {
                    send_frame(HostFrame::PullRequestChanged {
                        sub_id: sub_id.clone(),
                        detail: Box::new(detail.clone()),
                    });
                    last_sent = Some(detail);
                }
            }
            Err(err) => {
                let mapped = map_forge_error(err);
                send_frame(HostFrame::Error {
                    sub_id: Some(sub_id.clone()),
                    req_id: None,
                    code: mapped.reason,
                    message: mapped.message,
                });
            }
        }

        let wait = next_poll_interval(last_sent.as_ref(), cadence);
        let sleep = tokio::time::sleep(wait);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                biased;
                recv = invalidations.recv() => {
                    match recv {
                        Ok(ref invalidated) if invalidated == &pr_ref => break,
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    }
                }
                _ = &mut sleep => break,
            }
        }
    }
}

/// Serve one `subscribe_vcs_status` live subscription until aborted (`unsubscribe` or disconnect).
///
/// Holds a [`super::vcs_broadcaster::VcsStatusSubscription`] for the entire lifetime of the task
/// so dropping/aborting immediately tears down OS watchers and periodic upstream polling when no
/// other subscriber watches `cwd`.
#[allow(clippy::too_many_arguments)]
pub async fn serve_vcs_status_subscription(
    host: Arc<dyn WsHost>,
    forge: Arc<ForgeHost>,
    sub_id: String,
    cwd: PathBuf,
    cwd_wire: String,
    thread_id: Option<ThreadId>,
    include_pr: bool,
    include_branch_changes: bool,
    send_frame: impl Fn(HostFrame) + Send + Sync,
) {
    if let Err(err) = validate_cwd_and_thread(host.as_ref(), cwd.clone(), thread_id.as_ref()).await
    {
        send_frame(HostFrame::Error {
            sub_id: Some(sub_id),
            req_id: None,
            code: err.reason,
            message: err.message,
        });
        return;
    }
    let mut sub = match forge
        .subscribe_vcs_status(&cwd, include_branch_changes)
        .await
    {
        Ok(sub) => sub,
        Err(err) => {
            let mapped = map_forge_error(err);
            send_frame(HostFrame::Error {
                sub_id: Some(sub_id),
                req_id: None,
                code: mapped.reason,
                message: mapped.message,
            });
            return;
        }
    };

    let mut last_sent_revision: u64 = 0;
    if let Some(initial) = sub.take_initial() {
        let mut status = initial.status;
        if !include_branch_changes {
            status.branch_changes = None;
        }
        if status.is_repo {
            forge.attach_publish_pending(&cwd, &mut status).await;
        }
        if include_pr && status.is_repo {
            forge
                .enrich_status_pr(&cwd, thread_id.as_ref(), &mut status)
                .await;
        }
        last_sent_revision = initial.revision;
        send_frame(HostFrame::VcsStatusChanged {
            machine: None,
            sub_id: sub_id.clone(),
            cwd: cwd_wire.clone(),
            revision: initial.revision,
            update_kind: Some(initial.kind),
            status: Box::new(status),
        });
    }

    while let Some(update) = sub.recv().await {
        if update.revision <= last_sent_revision {
            continue;
        }
        last_sent_revision = update.revision;
        let mut status = update.status;
        if !include_branch_changes {
            status.branch_changes = None;
        }
        if status.is_repo {
            forge.attach_publish_pending(&cwd, &mut status).await;
        }
        if include_pr && status.is_repo {
            forge
                .enrich_status_pr(&cwd, thread_id.as_ref(), &mut status)
                .await;
        }
        send_frame(HostFrame::VcsStatusChanged {
            machine: None,
            sub_id: sub_id.clone(),
            cwd: cwd_wire.clone(),
            revision: update.revision,
            update_kind: Some(update.kind),
            status: Box::new(status),
        });
    }
}

/// Serve one lightweight `subscribe_vcs_branch` live subscription until aborted.
pub async fn serve_vcs_branch_subscription(
    host: Arc<dyn WsHost>,
    forge: Arc<ForgeHost>,
    sub_id: String,
    cwd: PathBuf,
    cwd_wire: String,
    thread_id: Option<ThreadId>,
    send_frame: impl Fn(HostFrame) + Send + Sync,
) {
    if let Err(err) = validate_cwd_and_thread(host.as_ref(), cwd.clone(), thread_id.as_ref()).await
    {
        send_frame(HostFrame::Error {
            sub_id: Some(sub_id),
            req_id: None,
            code: err.reason,
            message: err.message,
        });
        return;
    }
    let mut sub = match forge.subscribe_vcs_branch(&cwd).await {
        Ok(sub) => sub,
        Err(err) => {
            let mapped = map_forge_error(err);
            send_frame(HostFrame::Error {
                sub_id: Some(sub_id),
                req_id: None,
                code: mapped.reason,
                message: mapped.message,
            });
            return;
        }
    };

    let mut last_sent = None;
    if let Some(initial) = sub.take_initial() {
        last_sent = Some(initial.clone());
        send_frame(HostFrame::VcsBranchChanged {
            machine: None,
            sub_id: sub_id.clone(),
            cwd: cwd_wire.clone(),
            ref_name: initial.ref_name,
            is_repo: initial.is_repo,
        });
    }

    while let Some(update) = sub.recv().await {
        if last_sent.as_ref() == Some(&update) {
            continue;
        }
        last_sent = Some(update.clone());
        send_frame(HostFrame::VcsBranchChanged {
            machine: None,
            sub_id: sub_id.clone(),
            cwd: cwd_wire.clone(),
            ref_name: update.ref_name,
            is_repo: update.is_repo,
        });
    }
}

#[cfg(test)]
mod tests;
