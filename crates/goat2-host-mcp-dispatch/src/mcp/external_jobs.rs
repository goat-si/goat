//! External jobs on the MCP side: where `thread.launch` puts an outside client's thread, and the `job.*` tools
//! (docs/design/devlog/2026-12-24-external-mcp-jobs.md). A job decides nothing about what a client may do: every check
//! here is the one the same action has without a job.

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    ExternalJobActionFailure, ExternalJobActionResult, ExternalJobId, LogEvent, OriginClient,
    RuntimeMode, ThreadCard, ThreadChanged, ThreadId, WorkspaceStrategy,
};
use goat2_host_ports::core::mcp_ops::{card_json, outside_client_for_caller};
use goat2_host_ports::external_jobs::origin::{
    active_caller_headers, agent_hint, client_kind, client_label, shown,
};
use goat2_host_ports::external_jobs::views::{self, JobAction};
use goat2_host_ports::external_jobs::{
    ExternalJobStore, JobError, JobRow, JobSelector, JobThread, NewJob, Placement,
};
use goat2_host_ports::mcp::remote_dispatch::checkout_identity;
use goat2_host_ports::thread_actions::display_parent;
use serde_json::{Value, json};

use crate::McpSurface;
use crate::api::{
    Caller, ErrorCode, JobCreateArgs, JobListArgs, JobReadArgs, JobStopRunningArgs, McpHost as _,
    SurfaceResult, ThreadInterruptArgs, ThreadLaunchArgs,
};
use crate::auth::{ClientTokenGrant, SCOPE_ORCHESTRATION_READ};
use crate::core::Host;

/// Longest repository or branch name a job keeps (a Git ref name is at most 255 bytes).
const WORK_NAME_MAX_CHARS: usize = 255;
const PATHS: [&str; 4] = ["job.create", "job.list", "job.read", "job.stop_running"];

pub(crate) fn handles(path: &str) -> bool {
    PATHS.contains(&path)
}

/// This host's job store.
pub(crate) fn store(host: &Host) -> Result<Arc<ExternalJobStore>, JobError> {
    views::open(host, &host.options().data_dir)
}

fn refuse(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

fn job_refusal(error: JobError) -> SurfaceResult {
    let error = goat2_contracts::CommandError::from(error);
    SurfaceResult::err(error.code, error.reason, error.message, error.retryable)
}

/// Remember what an outside client called itself at `initialize`. Display only.
pub(crate) fn note_client_name(host: &Host, client: &ClientTokenGrant, name: &str) {
    if let Ok(store) = store(host) {
        store.note_client_name(&store.origin_key(&client.token_id), name);
    }
}

/// How an outside client is shown. `agent` is what this call says it is. Without a store its key is a new one, which no
/// other launch has: the mark is there all the same, because it closes GOAT apps to the thread.
fn origin_client(
    store: Option<&ExternalJobStore>,
    client: &ClientTokenGrant,
    agent: Option<&str>,
) -> OriginClient {
    let key = store.map_or_else(
        || crate::util::new_id("oc"),
        |store| store.origin_key(&client.token_id),
    );
    let headers = active_caller_headers().unwrap_or_default();
    let hint = agent
        .and_then(agent_hint)
        .or_else(|| headers.agent.clone())
        .or_else(|| store?.client_name(&key));
    let label = client_label(&client.label, crate::auth::active_remote_mcp().is_some());
    OriginClient {
        key,
        kind: client_kind(hint.as_deref(), &label),
        label,
        agent_hint: hint,
        transport: headers.transport(),
    }
}

/// Where an outside client's launch goes, decided and checked before anything is made.
pub(crate) struct LaunchPlan {
    /// None when this host's store does not open: the thread starts without a job.
    store: Option<Arc<ExternalJobStore>>,
    origin: OriginClient,
    placement: Placement,
    parent: Option<(ThreadId, RuntimeMode)>,
    /// Why a retry's parent is refused now. Its thread is already made, so the launch finishes in a job.
    parent_refused: Option<String>,
}

/// Where the thread went, for the launch's answer.
#[derive(Default)]
pub(crate) struct Placed {
    job: Option<JobRow>,
    parent_refused: Option<String>,
}

impl Placed {
    pub(crate) fn describe(&self, answer: &mut Value) {
        if let Some(job) = &self.job {
            answer["job"] =
                json!({ "jobId": job.job_id, "title": job.title, "grouping": job.grouping });
        }
        if let Some(why) = &self.parent_refused {
            answer["parentRefused"] = json!(why);
        }
    }
}

fn job_args(args: &ThreadLaunchArgs) -> bool {
    args.parent_thread_id.is_some()
        || args.job_id.is_some()
        || args.job_key.is_some()
        || args.session_key.is_some()
        || args.job_title.is_some()
        || args.agent.is_some()
}

/// The plan of `caller`'s launch, None for a GOAT thread (its launches show under it already). `made`: this is a retry whose
/// thread exists.
pub(crate) async fn plan(
    host: &Host,
    caller: &Caller,
    args: &ThreadLaunchArgs,
    remote: bool,
    made: bool,
) -> Result<Option<LaunchPlan>, SurfaceResult> {
    let Some(client) = outside_client_for_caller(caller) else {
        if job_args(args) {
            return Err(refuse(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "parentThreadId, jobId, jobKey, sessionKey, jobTitle and agent are for clients outside GOAT: a GOAT thread's launches already show under it.",
            ));
        }
        return Ok(None);
    };
    let mut parent_refused = None;
    let parent = match &args.parent_thread_id {
        Some(parent) => match check_parent(host, caller, &client, parent, remote).await {
            Ok(parent) => Some(parent),
            Err(SurfaceResult::Error { error }) if made => {
                parent_refused = Some(error.message);
                None
            }
            Err(refused) => return Err(refused),
        },
        None => None,
    };
    let explicit = args
        .job_id
        .clone()
        .map(JobSelector::Id)
        .or_else(|| args.job_key.clone().map(JobSelector::Key))
        .or_else(|| args.session_key.clone().map(JobSelector::Session));
    let store = match store(host) {
        Ok(store) => Some(store),
        Err(error) if explicit.is_some() && parent.is_none() => return Err(job_refusal(error)),
        Err(error) => {
            tracing::warn!(reason = %error.message, "external jobs are unavailable; this launch gets none");
            None
        }
    };
    let origin = origin_client(store.as_deref(), &client, args.agent.as_deref());
    if let (Some(store), Some(explicit)) = (&store, &explicit) {
        let exists = |thread: &JobThread| views::thread_exists(host, thread);
        store
            .check_launch(&origin.key, explicit, &exists)
            .map_err(job_refusal)?;
    }
    let (repo, branch) = work_identity(host, args, remote).await;
    // Both are shown and make the job's key, so neither may carry a token or a line break.
    let clean = |text: Option<String>| text.and_then(|t| shown(&t, WORK_NAME_MAX_CHARS));
    let (repo, branch) = (clean(repo), clean(branch));
    let session = active_caller_headers()
        .and_then(|headers| headers.session)
        .map(JobSelector::Session)
        .filter(|session| {
            // A header is a hint: one that cannot be a key is ignored.
            store
                .as_ref()
                .is_some_and(|store| store.check("", session).is_ok())
        });
    let selector = explicit.or(session).unwrap_or(match &repo {
        Some(_) => JobSelector::Branch,
        None => JobSelector::Default,
    });
    Ok(Some(LaunchPlan {
        store,
        origin,
        placement: Placement {
            selector,
            job_title: args.job_title.clone(),
            launch_title: args.title.trim().to_owned(),
            project_id: args.project_id.clone(),
            repo,
            branch,
        },
        parent,
        parent_refused,
    }))
}

/// The checks `thread.organize` makes of a display parent, before the thread exists. They run again, under the move's
/// locks, when it does ([Host::set_thread_parent]).
async fn check_parent(
    host: &Host,
    caller: &Caller,
    client: &ClientTokenGrant,
    parent: &ThreadId,
    remote: bool,
) -> Result<(ThreadId, RuntimeMode), SurfaceResult> {
    if remote {
        return Err(refuse(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "parentThreadId works for a thread on this machine only. Leave out host, or use jobKey to group threads on several machines.",
        ));
    }
    if !client.has_scope(SCOPE_ORCHESTRATION_READ) {
        return Err(refuse(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "Choosing a display parent requires permission to read the destination thread.",
        ));
    }
    let Some(ceiling) = client.runtime_mode_ceiling() else {
        return Err(refuse(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "Read-only clients cannot organize threads.",
        ));
    };
    crate::core::cross_thread_access::authorize_history_access(
        McpSurface::of(host),
        caller,
        parent,
        false,
        false,
    )
    .await
    .map_err(SurfaceResult::from)?;
    let card = host
        .readable_local_thread(parent)
        .map_err(|refused| *refused)?;
    if crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode) {
        return Err(refuse(
            ErrorCode::PermissionDenied,
            "runtime_mode_escalation_denied",
            format!(
                "Thread {} runs in {} mode, above this client's {} mode; nothing was made.",
                card.id,
                card.engine.runtime_mode.as_str(),
                ceiling.as_str()
            ),
        ));
    }
    // The move's own walk over the ancestors, for a thread as it will be made: a new one beside the parent.
    let new = ThreadCard {
        id: ThreadId::new(crate::util::new_id("thr")),
        ..card.clone()
    };
    let node = crate::api::WsHost::this_machine(host).map(|m| m.node_id);
    let lookup = |id: &ThreadId| host.store().card(id);
    if let Err(refused) = display_parent::decide(
        &new,
        Some(&card.id),
        None,
        Some(&ceiling),
        node.as_deref(),
        lookup,
    ) {
        let error = crate::api::command_error(refused.code, refused.message);
        return Err(SurfaceResult::err(
            error.code,
            error.reason,
            error.message,
            error.retryable,
        ));
    }
    Ok((card.id, ceiling))
}

/// The repository and branch the launch works on, as far as its arguments and this machine's checkout say. A branch the
/// launch names wins, then its base, then the checkout's own.
async fn work_identity(
    host: &Host,
    args: &ThreadLaunchArgs,
    remote: bool,
) -> (Option<String>, Option<String>) {
    if args.scratch == Some(true) {
        return (None, None);
    }
    let strategy = args.workspace_strategy.as_ref();
    let named = strategy.and_then(|strategy| match strategy {
        WorkspaceStrategy::Root { branch } => branch.clone(),
        WorkspaceStrategy::Worktree {
            branch, base_ref, ..
        } => branch.clone().or_else(|| base_ref.clone()),
        WorkspaceStrategy::ExistingWorktree { branch, .. } => branch.clone(),
        // A copy of the checkout: its work belongs with the branch the checkout is on.
        WorkspaceStrategy::Snapshot {} => None,
    });
    let named = named.map(|branch| branch.as_str().to_owned());
    if let Some(Ok(Some(url))) = strategy.map(WorkspaceStrategy::repo_source_url) {
        return (Some(repo_label(url.as_str())), named);
    }
    if remote {
        // The folder is on the other machine: its own name is all this one knows.
        let folder = args.cwd.as_deref().map(Path::new).and_then(Path::file_name);
        return (folder.map(|f| f.to_string_lossy().into_owned()), named);
    }
    let Some(folder) = folder(host, args) else {
        return (None, named);
    };
    let folder = goat2_host_worktree::home_path::expand_home_path(&folder);
    match checkout_identity(&host.options().data_dir, Path::new(&folder)).await {
        Some((url, branch)) => (
            Some(match url {
                Some(url) => repo_label(url.as_str()),
                None => Path::new(&folder)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            })
            .filter(|label| !label.is_empty()),
            named.or(branch),
        ),
        None => (None, named),
    }
}

fn folder(host: &Host, args: &ThreadLaunchArgs) -> Option<String> {
    if let Some(WorkspaceStrategy::ExistingWorktree { worktree_path, .. }) =
        &args.workspace_strategy
    {
        return Some(worktree_path.as_str().to_owned());
    }
    args.cwd.clone().or_else(|| {
        let id = args.project_id.as_ref()?;
        let projects = host.forge_state().projects().as_ref().ok()?;
        let project = projects.get(id, false)?;
        Some(project.workspace_root.as_str().to_owned())
    })
}

/// `owner/name` for a repository on github.com, else `host/owner/name`, in lower case.
fn repo_label(url: &str) -> String {
    let path = url.trim_start_matches("https://").trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    path.strip_prefix("github.com/")
        .unwrap_or(path)
        .to_ascii_lowercase()
}

impl LaunchPlan {
    /// Put the thread just made on this machine under its parent or in its job, before its first input. Refused when the
    /// thread would not say who started it.
    pub(crate) fn place(
        &self,
        host: &Host,
        card: &ThreadCard,
    ) -> Result<Placed, Box<SurfaceResult>> {
        let mut placed = Placed {
            job: None,
            parent_refused: self.parent_refused.clone(),
        };
        if let Some((parent, ceiling)) = &self.parent {
            let moved =
                host.set_thread_parent(&card.id, Some(parent), Some(ceiling), Some(ceiling));
            match moved {
                SurfaceResult::Error { error } => placed.parent_refused = Some(error.message),
                _ => {
                    stamp(host, card, &self.origin, None)?;
                    return Ok(placed);
                }
            }
        }
        let mut placement = self.placement.clone();
        if card.project_id.is_some() {
            placement.project_id = card.project_id.clone();
        }
        placed.job = self.bind(host, &placement, &JobThread::local(card.id.clone()));
        let job = placed.job.as_ref().map(|job| &job.job_id);
        stamp(host, card, &self.origin, job)?;
        Ok(placed)
    }

    /// The same for a thread another machine made: this host remembers it and labels its card here. Nothing is sent.
    pub(crate) fn place_remote(&self, host: &Host, answer: &Value) -> Placed {
        let mut placed = Placed::default();
        let Some(thread_id) = answer["threadId"].as_str().map(ThreadId::new) else {
            return placed;
        };
        let device = {
            let dispatch = host.mesh_state().remote_dispatch();
            let state = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .persisted
                .dispatched
                .values()
                .find(|sent| {
                    sent.remote_thread_id.as_ref() == Some(&thread_id)
                        && Some(sent.remote_peer_node_id.as_str()) == answer["peerNodeId"].as_str()
                })
                .and_then(|sent| sent.remote_device_id.clone())
        };
        let Some(device) = device else {
            tracing::warn!(thread = %thread_id, "a remote launch has no device id; it gets no external job");
            return placed;
        };
        let thread = JobThread {
            machine: Some(device.clone()),
            thread_id,
        };
        placed.job = self.bind(host, &self.placement, &thread);
        if let Some(hub) = crate::api::WsHost::remote_cards(host) {
            hub.relabel(&device, &thread.thread_id);
        }
        placed
    }

    fn bind(&self, host: &Host, placement: &Placement, thread: &JobThread) -> Option<JobRow> {
        let store = self.store.as_ref()?;
        let exists = |thread: &JobThread| views::thread_exists(host, thread);
        match store.bind(&self.origin, placement, thread, views::now_ms(), &exists) {
            Ok(job) => Some(job),
            Err(error) => {
                tracing::warn!(thread = %thread.thread_id, reason = %error.message, "a launched thread got no external job");
                None
            }
        }
    }
}

/// Writes the client that started a thread, and the job of the thread, on its card, once.
pub(crate) fn stamp(
    host: &Host,
    card: &ThreadCard,
    origin: &OriginClient,
    job: Option<&ExternalJobId>,
) -> Result<(), Box<SurfaceResult>> {
    if card.origin_client.is_some() && card.external_job_id.as_ref() == job {
        return Ok(());
    }
    let change = ThreadChanged {
        origin_client: Some(origin.clone()),
        external_job_id: job.cloned(),
        ..ThreadChanged::default()
    };
    let written = host.append(&card.id, vec![LogEvent::ThreadChanged(Box::new(change))]);
    written.map(drop).map_err(|error| {
        let message = format!("GOAT could not record who started the thread: {error}");
        Box::new(SurfaceResult::err(
            ErrorCode::Internal,
            "internal",
            message,
            true,
        ))
    })
}

fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, Box<SurfaceResult>> {
    serde_json::from_value(args).map_err(|e| {
        Box::new(refuse(
            ErrorCode::InvalidRequest,
            "invalid_params",
            e.to_string(),
        ))
    })
}

fn answer<T: serde::Serialize>(value: &T) -> Result<SurfaceResult, Box<SurfaceResult>> {
    serde_json::to_value(value)
        .map(SurfaceResult::ok)
        .map_err(|e| Box::new(refuse(ErrorCode::Internal, "internal", e.to_string())))
}

/// One `job.*` call.
pub(crate) async fn handle_host(
    surface: &McpSurface,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    let result = match path {
        "job.create" => create(surface, caller, args).await,
        "job.list" => list(surface, caller, args).await,
        "job.read" => read(surface, caller, args).await,
        "job.stop_running" => Box::pin(stop_running(surface, caller, args)).await,
        _ => return None,
    };
    Some(result.unwrap_or_else(|refused| *refused))
}

/// The store and the calling client's own key in it: every query below is limited to that key.
fn own(
    host: &Host,
    caller: &Caller,
) -> Result<(Arc<ExternalJobStore>, ClientTokenGrant, String), Box<SurfaceResult>> {
    let Some(client) = outside_client_for_caller(caller) else {
        return Err(Box::new(refuse(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "job tools are only for MCP clients outside GOAT. Use thread.list or thread_group.* in a GOAT thread.",
        )));
    };
    let store = store(host).map_err(|e| Box::new(job_refusal(e)))?;
    let key = store.origin_key(&client.token_id);
    Ok((store, client, key))
}

async fn create(
    surface: &McpSurface,
    caller: &Caller,
    args: Value,
) -> Result<SurfaceResult, Box<SurfaceResult>> {
    let args: JobCreateArgs = decode(args)?;
    let (store, client, _) = own(surface, caller)?;
    let origin = origin_client(Some(&store), &client, args.agent.as_deref());
    let new = NewJob {
        job_key: args.job_key,
        title: args.title,
        project_id: args.project_id,
        repo: args.repo,
        branch: args.branch,
    };
    let exists = |thread: &JobThread| views::thread_exists(&surface.0, thread);
    let (row, created) = store
        .create(&origin, new, views::now_ms(), &exists)
        .map_err(|e| Box::new(job_refusal(e)))?;
    let artifacts = views::artifact_index(&surface.0).await;
    let job = views::job(&surface.0, &store, &row, &artifacts);
    Ok(SurfaceResult::ok(json!({ "job": job, "created": created })))
}

async fn list(
    surface: &McpSurface,
    caller: &Caller,
    args: Value,
) -> Result<SurfaceResult, Box<SurfaceResult>> {
    let args: JobListArgs = decode(args)?;
    if args.state.as_ref().is_some_and(|state| !state.is_known()) {
        return Err(Box::new(refuse(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "state must be active, past or archived.",
        )));
    }
    let (store, _, key) = own(surface, caller)?;
    let artifacts = views::artifact_index(&surface.0).await;
    let page = views::list(
        &surface.0,
        &store,
        &artifacts,
        Some(&key),
        args.state.as_ref(),
        args.cursor.as_deref(),
        args.limit,
    )
    .map_err(|e| Box::new(job_refusal(e)))?;
    answer(&page)
}

async fn read(
    surface: &McpSurface,
    caller: &Caller,
    args: Value,
) -> Result<SurfaceResult, Box<SurfaceResult>> {
    let args: JobReadArgs = decode(args)?;
    let (store, _, key) = own(surface, caller)?;
    store
        .job(&args.job_id, Some(&key))
        .map_err(|e| Box::new(job_refusal(e)))?;
    let artifacts = views::artifact_index(&surface.0).await;
    let detail = views::detail(
        &surface.0,
        &store,
        &artifacts,
        &args.job_id,
        Some(&key),
        args.completed_cursor.as_deref(),
    )
    .map_err(|e| Box::new(job_refusal(e)))?;
    let threads = |cards: &[ThreadCard]| -> Vec<Value> {
        cards
            .iter()
            .map(|card| {
                let mut value = card_json(card);
                if let Some(machine) = &card.machine {
                    value["host"] = json!(machine.name);
                }
                value
            })
            .collect()
    };
    Ok(SurfaceResult::ok(json!({
        "job": detail.job,
        "activeThreads": threads(&detail.active_threads),
        "activeTruncated": detail.active_truncated,
        "completedThreads": threads(&detail.completed_threads),
        "completedNextCursor": detail.completed_next_cursor,
        "pullRequests": detail.pull_requests,
    })))
}

async fn stop_running(
    surface: &McpSurface,
    caller: &Caller,
    args: Value,
) -> Result<SurfaceResult, Box<SurfaceResult>> {
    let args: JobStopRunningArgs = decode(args)?;
    let (store, _, key) = own(surface, caller)?;
    store
        .job(&args.job_id, Some(&key))
        .map_err(|e| Box::new(job_refusal(e)))?;
    let running = views::action_threads(&surface.0, &store, &args.job_id, JobAction::StopRunning);
    let mut result = ExternalJobActionResult {
        job_id: args.job_id,
        affected: 0,
        failed: Vec::new(),
    };
    for card in running {
        // Exactly thread.interrupt: its ceiling, its access check and its remote path.
        let stopped = surface
            .thread_interrupt(
                caller,
                ThreadInterruptArgs {
                    thread_id: card.id.clone(),
                    host: card.machine.as_ref().map(|machine| machine.node_id.clone()),
                    run_id: None,
                    reason: Some("Stopped with its external job.".to_owned()),
                    stop_cascade: false,
                    client_request_id: format!("{}:{}", args.client_request_id, card.id),
                },
            )
            .await;
        match stopped {
            SurfaceResult::Error { error } => result.failed.push(ExternalJobActionFailure {
                thread_id: card.id,
                machine: card.machine,
                message: error.message,
            }),
            _ => result.affected += 1,
        }
    }
    let unseen = views::unseen_threads(&surface.0, &store, &result.job_id);
    result.failed.extend(unseen);
    answer(&result)
}

#[cfg(test)]
#[path = "external_jobs_tests.rs"]
mod tests;
