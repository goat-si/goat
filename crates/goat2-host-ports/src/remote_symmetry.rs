//! Remote queue and project paths with `host` (owner directive 2026-12-09: MCP is open between trusted
//! Pen 2 peers by default; a narrower peer role closes it). Pure parts shared by the calling machine
//! and the owning machine: the runtime-mode ceiling one remote write runs under, and the decoding of
//! a `PeerRpcBody::QueueRead`/`QueueWrite`/`ProjectRead` request's arguments. The handlers are host side.

use goat2_contracts::{RuntimeMode, ThreadId};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::api::QueuedRunStartArgs;
use crate::mcp::extra_dispatch::{
    QueueCancelArgs, QueueEditArgs, QueueHoldArgs, QueueListArgs, QueueReadArgs, QueueReorderArgs,
    QueueResumeArgs,
};
use crate::mcp::part5_ops::QueuePromoteToSteerArgs;

tokio::task_local! {
    static CALL_CEILING: RuntimeMode;
}

tokio::task_local! {
    static SCHEDULE_MACHINE: String;
}

tokio::task_local! {
    static OUTSIDE_EDIT: ();
}

/// Runs `f`, which may edit a queued message, for a caller behind whom somebody other than this machine's
/// owner may stand. The message keeps the name of whoever sent it, so the log line of the edit says so.
pub async fn as_outside_edit<F: std::future::Future>(f: F) -> F::Output {
    OUTSIDE_EDIT.scope((), f).await
}

/// Whether this task edits for such a caller ([as_outside_edit]).
pub fn is_in_outside_edit() -> bool {
    OUTSIDE_EDIT.try_with(|()| ()).is_ok()
}

/// Runs the calling machine's schedule gate for a write that names `machine` (`host`), so a
/// person asked to approve it sees which machine the scheduled task is on.
pub async fn with_schedule_machine<F: std::future::Future>(
    machine: Option<String>,
    f: F,
) -> F::Output {
    match machine {
        Some(machine) => SCHEDULE_MACHINE.scope(machine, f).await,
        None => f.await,
    }
}

/// The machine the schedule write gated in this task names ([with_schedule_machine]).
pub fn schedule_machine() -> Option<String> {
    SCHEDULE_MACHINE.try_with(Clone::clone).ok()
}

/// Runs `f` as a write of another machine's caller whose runtime mode is `ceiling`: every message
/// it sends a thread's actor carries the ceiling, and the actor refuses it when the thread's live
/// runtime mode is above it, in the same step as its effect (a mode change goes through that actor).
pub async fn with_call_ceiling<F: std::future::Future>(ceiling: RuntimeMode, f: F) -> F::Output {
    CALL_CEILING.scope(ceiling, f).await
}

/// The ceiling of the remote write this task runs ([with_call_ceiling]); none otherwise.
pub fn call_ceiling() -> Option<RuntimeMode> {
    CALL_CEILING.try_with(Clone::clone).ok()
}

/// One remote queue call as the owning machine decodes it (`threadId` required, no `host`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteQueueCall {
    List(QueueListArgs),
    Read(QueueReadArgs),
    Edit(QueueEditArgs),
    Cancel(QueueCancelArgs),
    Reorder(QueueReorderArgs),
    Resume(QueueResumeArgs),
    Hold(QueueHoldArgs),
    PromoteToSteer(QueuePromoteToSteerArgs),
    Start(QueuedRunStartArgs),
}

fn decode<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| e.to_string())
}

impl RemoteQueueCall {
    /// Whether this call can start a queued run: a start, a resume or a released hold.
    pub fn starts_queue(&self) -> bool {
        match self {
            Self::Start(_) | Self::Resume(_) => true,
            Self::Hold(args) => args.held == Some(false),
            _ => false,
        }
    }

    /// Whether `path` is a remote queue path, and a write (`Some(true)`) or a read.
    pub fn path_is_write(path: &str) -> Option<bool> {
        match path {
            "queue.list" | "thread.queue.list" | "queue.read" => Some(false),
            "queue.edit"
            | "thread.queue.edit"
            | "queue.cancel"
            | "thread.queue.cancel"
            | "queue.reorder"
            | "thread.queue.reorder"
            | "queue.resume"
            | "queue.hold"
            | "thread.queue.hold"
            | "queue.promote_to_steer"
            | "queued_run.start" => Some(true),
            _ => None,
        }
    }

    /// Decodes `args` of `path` with the path's own argument type. Refused: an unknown path, a
    /// `host` (a peer never forwards to a third machine), a missing `threadId`.
    pub fn decode(path: &str, args: Value) -> Result<Self, String> {
        let call = match path {
            "queue.list" | "thread.queue.list" => Self::List(decode(args)?),
            "queue.read" => Self::Read(decode(args)?),
            "queue.edit" | "thread.queue.edit" => Self::Edit(decode(args)?),
            "queue.cancel" | "thread.queue.cancel" => Self::Cancel(decode(args)?),
            "queue.reorder" | "thread.queue.reorder" => Self::Reorder(decode(args)?),
            "queue.resume" => Self::Resume(decode(args)?),
            "queue.hold" | "thread.queue.hold" => Self::Hold(decode(args)?),
            "queue.promote_to_steer" => Self::PromoteToSteer(decode(args)?),
            "queued_run.start" => Self::Start(decode(args)?),
            other => return Err(format!("{other} is not a remote queue path")),
        };
        let (thread, host) = match &call {
            Self::List(a) => (a.thread_id.as_ref(), &a.host),
            Self::Read(a) => (a.thread_id.as_ref(), &a.host),
            Self::Edit(a) => (a.thread_id.as_ref(), &a.host),
            Self::Cancel(a) => (a.thread_id.as_ref(), &a.host),
            Self::Reorder(a) => (a.thread_id.as_ref(), &a.host),
            Self::Resume(a) => (a.thread_id.as_ref(), &a.host),
            Self::Hold(a) => (a.thread_id.as_ref(), &a.host),
            Self::PromoteToSteer(a) => (a.thread_id.as_ref(), &a.host),
            Self::Start(a) => (Some(&a.thread_id), &a.host),
        };
        if host.is_some() {
            return Err("a peer's queue call cannot target another host".into());
        }
        if thread.is_none() {
            return Err("threadId is required for a queue on another machine".into());
        }
        Ok(call)
    }

    /// The thread the call names ([Self::decode] made sure there is one).
    pub fn thread_id(&self) -> &ThreadId {
        let thread = match self {
            Self::List(a) => a.thread_id.as_ref(),
            Self::Read(a) => a.thread_id.as_ref(),
            Self::Edit(a) => a.thread_id.as_ref(),
            Self::Cancel(a) => a.thread_id.as_ref(),
            Self::Reorder(a) => a.thread_id.as_ref(),
            Self::Resume(a) => a.thread_id.as_ref(),
            Self::Hold(a) => a.thread_id.as_ref(),
            Self::PromoteToSteer(a) => a.thread_id.as_ref(),
            Self::Start(a) => Some(&a.thread_id),
        };
        thread.expect("decode requires threadId")
    }

    pub fn is_write(&self) -> bool {
        !matches!(self, Self::List(_) | Self::Read(_))
    }
}

/// The command key a remote queue write runs under on the owning machine: the Pen-proved peer, the
/// calling thread there, the path and the caller's key, so two callers never share one.
pub fn remote_command_key(peer: &str, caller: &ThreadId, path: &str, key: &str) -> String {
    format!("remote:{peer}:{caller}:{path}:{key}")
}

/// `args` as they leave for the owning machine: the MCP arguments without `host`.
pub fn without_host(mut args: Value) -> Value {
    if let Some(obj) = args.as_object_mut() {
        obj.remove("host");
    }
    args
}

/// `args` of a remote surface path as they leave for the owning machine: without the argument that
/// named it (`host`, or `machine` on `pull_request.list`).
pub fn surface_args(path: &str, mut args: Value) -> Value {
    if let Some(obj) = args.as_object_mut() {
        obj.remove(goat2_host_peer::remote_surface::machine_arg(path));
    }
    args
}

/// What a remote `repo.map` call targets on the owning machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteRepoMapTarget {
    Thread(ThreadId),
    Project(goat2_contracts::ProjectId),
    ExternalPath,
}

/// Decodes and classifies a remote `repo.map` call (without `host`):
/// - `threadId`: maps that thread's workspace (served under `MESH_CAP_REMOTE_REPO_MAP`),
/// - `projectId` (with optional `path` inside it): maps a registered project on the peer
///   (full peer only; served under `MESH_CAP_REMOTE_REPO_MAP_EXTERNAL`),
/// - explicit absolute `path` (Unix `/...` or Windows `C:\...`, no UNC/`..`, neither `threadId`
///   nor `projectId`): maps an external repository on the peer (full peer only; served under
///   `MESH_CAP_REMOTE_REPO_MAP_EXTERNAL`).
pub fn remote_repo_map_target(args: &Value) -> Result<RemoteRepoMapTarget, String> {
    if args.get("host").is_some() {
        return Err("a peer's call cannot target another machine".into());
    }
    let d = decode::<crate::mcp::repo_map::RepoMapArgs>(args.clone())?;
    d.validate()?;
    if let Some(thread) = d.thread_id {
        return Ok(RemoteRepoMapTarget::Thread(thread));
    }
    if let Some(project) = d.project_id {
        return Ok(RemoteRepoMapTarget::Project(project));
    }
    if d.path
        .as_deref()
        .is_some_and(crate::mcp::repo_map_policy::is_remote_absolute_path)
    {
        return Ok(RemoteRepoMapTarget::ExternalPath);
    }
    Err(
        "pass threadId, projectId, or an absolute path (without parent traversal) for repo.map on another machine"
            .into(),
    )
}

/// The mesh capability required on the owning machine for a remote `repo.map` call.
pub fn remote_repo_map_capability(args: &Value) -> Result<&'static str, String> {
    remote_repo_map_target_and_cap(args).map(|(_, cap)| cap)
}

/// Decodes a remote `repo.map` call into `(target, capability)` in one pass.
pub fn remote_repo_map_target_and_cap(
    args: &Value,
) -> Result<(RemoteRepoMapTarget, &'static str), String> {
    let target = remote_repo_map_target(args)?;
    let cap = match target {
        RemoteRepoMapTarget::Thread(_) => goat2_host_peer::peer::MESH_CAP_REMOTE_REPO_MAP,
        RemoteRepoMapTarget::Project(_) | RemoteRepoMapTarget::ExternalPath => {
            goat2_host_peer::peer::MESH_CAP_REMOTE_REPO_MAP_EXTERNAL
        }
    };
    Ok((target, cap))
}

/// Returns `(capability, optional_external_repo_map_target)` for an already-validated surface call.
pub fn surface_capability_and_repo_target(
    path: &str,
    default_cap: &'static str,
    args: &Value,
) -> (&'static str, Option<RemoteRepoMapTarget>) {
    if path == "repo.map"
        && let Ok((target, cap)) = remote_repo_map_target_and_cap(args)
    {
        let recheck = (!matches!(target, RemoteRepoMapTarget::Thread(_))).then_some(target);
        return (cap, recheck);
    }
    (default_cap, None)
}

/// Human-readable `(changes, reconcile)` labels for a remote surface call.
pub fn surface_op_labels(path: &str) -> (&'static str, &'static str) {
    if path == "thread.set_model" {
        (
            "another machine's thread model",
            "read it with thread.status and host",
        )
    } else {
        (
            "another machine's scheduled tasks",
            "read them with schedule.list and host",
        )
    }
}

/// Dispatches a local thread-scoped read for `caller` through `tools` (used by owning-machine
/// remote surface handling so `goat2-host-core` delegates pure `McpHost` routing here).
pub async fn dispatch_thread_read(
    tools: &dyn crate::api::McpHost,
    caller: &crate::api::Caller,
    path: &str,
    args: Value,
) -> crate::api::SurfaceResult {
    use crate::api::{ErrorCode, SurfaceResult};
    let bad = |e: serde_json::Error| {
        SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            e.to_string(),
            false,
        )
    };
    match path {
        "thread.diff" | "worktree.status" => tools.dispatch_part5(caller, path, args).await,
        "thread.turn_diff" => match serde_json::from_value(args) {
            Ok(a) => Some(tools.thread_turn_diff(caller, a).await),
            Err(e) => Some(bad(e)),
        },
        "workspace.list" => match serde_json::from_value(args) {
            Ok(a) => Some(tools.workspace_list(caller, a).await),
            Err(e) => Some(bad(e)),
        },
        "workspace.read" => match serde_json::from_value(args) {
            Ok(a) => Some(tools.workspace_read(caller, a).await),
            Err(e) => Some(bad(e)),
        },
        "workspace.search" => match serde_json::from_value(args) {
            Ok(a) => Some(tools.workspace_search(caller, a).await),
            Err(e) => Some(bad(e)),
        },
        _ => tools.dispatch_extra(caller, path, args).await,
    }
    .unwrap_or_else(|| {
        SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            format!("{path} is not a thread read"),
            false,
        )
    })
}

/// Checks a remote surface call (`PeerRpcBody::SurfaceRead`/`SurfaceWrite`) as the owning machine
/// gets it, with the path's own argument type, and answers the thread a thread-scoped path names.
/// Refused: an unknown path, a read sent as a write or the reverse, a machine argument inside (a
/// peer never forwards to a third machine), a thread-scoped path without `threadId`, `projectId` on
/// a workspace path (only a thread's workspace is reached from another machine), `schedule.create`
/// without `projectId`, and `bindToCurrentThread: true` (the caller's thread is not on this machine).
pub fn decode_surface_call(
    path: &str,
    write: bool,
    args: &Value,
) -> Result<Option<ThreadId>, String> {
    use crate::api::{
        ThreadTurnDiffArgs, WorkspaceListArgs, WorkspaceReadArgs, WorkspaceSearchArgs,
    };
    use crate::mcp::extra_dispatch::{
        PullRequestActivityArgs, PullRequestChecksArgs, PullRequestListArgs, PullRequestReadArgs,
    };
    use crate::mcp::part5_ops::{ThreadDiffArgs, WorktreeStatusArgs};
    use crate::mcp::schedule::{
        ScheduleCreateArgs, ScheduleDeleteArgs, ScheduleDeliveryListArgs, ScheduleListArgs,
        ScheduleRunArgs, ScheduleUpdateArgs, SchedulerStatusArgs,
    };
    use goat2_host_peer::remote_surface::{SurfaceScope, surface_path};
    let Some(entry) = surface_path(path) else {
        return Err(format!("{path} is not served to another machine"));
    };
    if entry.write != write {
        return Err("a read and a write travel as their own operations".into());
    }
    let check = |args: &Value| -> Result<(), String> {
        match args.get(goat2_host_peer::remote_surface::machine_arg(path)) {
            Some(_) => Err("a peer's call cannot target another machine".into()),
            None => Ok(()),
        }
    };
    check(args)?;
    let a = || args.clone();
    let (thread, project) = match path {
        "thread.diff" => (decode::<ThreadDiffArgs>(a())?.thread_id, None),
        "thread.turn_diff" => (Some(decode::<ThreadTurnDiffArgs>(a())?.thread_id), None),
        "worktree.status" => (decode::<WorktreeStatusArgs>(a())?.thread_id, None),
        "workspace.list" => {
            let d = decode::<WorkspaceListArgs>(a())?;
            (d.thread_id, d.project_id)
        }
        "workspace.read" => {
            let d = decode::<WorkspaceReadArgs>(a())?;
            (d.thread_id, d.project_id)
        }
        "workspace.search" => {
            let d = decode::<WorkspaceSearchArgs>(a())?;
            (d.thread_id, d.project_id)
        }
        "repo.map" => {
            return match remote_repo_map_target(args)? {
                RemoteRepoMapTarget::Thread(thread) => Ok(Some(thread)),
                RemoteRepoMapTarget::Project(_) | RemoteRepoMapTarget::ExternalPath => Ok(None),
            };
        }
        "pull_request.read" => (decode::<PullRequestReadArgs>(a())?.thread_id, None),
        "pull_request.checks" => (decode::<PullRequestChecksArgs>(a())?.thread_id, None),
        "pull_request.activity" => (decode::<PullRequestActivityArgs>(a())?.thread_id, None),
        "pull_request.list" => {
            let d = decode::<PullRequestListArgs>(a())?;
            // A forge search reads everything this machine's forge account sees, not one thread.
            if d.scope.as_deref() == Some("search") {
                return Err("scope \"search\" is not available with machine yet: search from this machine, or list one thread's linked pull requests".into());
            }
            (d.thread_id, None)
        }
        "schedule.list" => decode::<ScheduleListArgs>(a()).map(|_| (None, None))?,
        "schedule.delivery_list" => {
            decode::<ScheduleDeliveryListArgs>(a()).map(|_| (None, None))?
        }
        "scheduler.status" => decode::<SchedulerStatusArgs>(a()).map(|_| (None, None))?,
        "schedule.create" => {
            let d = decode::<ScheduleCreateArgs>(a())?;
            crate::mcp::schedule::validate_create(&d)?;
            remote_trigger(Some(&d.schedule))?;
            if d.project_id.as_deref().is_none_or(|p| p.trim().is_empty()) {
                return Err("projectId is required for a schedule on another machine".into());
            }
            if d.bind_to_current_thread == Some(true) {
                return Err(BIND_REMOTE.into());
            }
            (None, None)
        }
        "schedule.update" => {
            let d = decode::<ScheduleUpdateArgs>(a())?;
            crate::mcp::schedule::validate_update(&d)?;
            remote_trigger(d.schedule.as_ref())?;
            if d.bind_to_current_thread == Some(true) {
                return Err(BIND_REMOTE.into());
            }
            (None, None)
        }
        "schedule.delete" => decode::<ScheduleDeleteArgs>(a()).map(|_| (None, None))?,
        "schedule.run" => {
            crate::mcp::schedule::validate_run(&decode::<ScheduleRunArgs>(a())?)?;
            (None, None)
        }
        "thread.set_model" => {
            let decoded = decode::<crate::api::ThreadSetModelArgs>(a())?;
            if decoded.client_request_id.trim().is_empty() {
                return Err("clientRequestId is required".into());
            }
            (decoded.thread_id, None)
        }
        other => return Err(format!("{other} is not served to another machine")),
    };
    if project.is_some() {
        return Err("projectId is not supported from another machine; pass threadId".into());
    }
    match entry.scope {
        SurfaceScope::Thread if thread.is_none() => {
            Err("threadId is required for a thread on another machine".into())
        }
        SurfaceScope::Thread => Ok(thread),
        SurfaceScope::Schedules => Ok(None),
    }
}

const BIND_REMOTE: &str =
    "bindToCurrentThread cannot be true on another machine: the calling thread is not there";

/// A schedule another machine may run: an interval or fixed time, no webhook and no webhook
/// signature (its secret must never be carried to another machine). A fresh session per run is
/// served there like here. Checked by the caller before anything is sent and by the owner again.
fn remote_trigger(
    trigger: Option<&crate::mcp::schedule::ScheduleTriggerInput>,
) -> Result<(), String> {
    if trigger.is_some_and(|t| t.kind.is_event_driven() || t.signature.is_some()) {
        return Err(
            "webhook and app event schedules are not created or changed from another machine"
                .into(),
        );
    }
    Ok(())
}

/// The fields of a project another machine reads (`project.list`/`project.read` with `host`): its
/// id, title, folder, model label and dates, and how many scripts it has. Script commands and the other
/// project settings stay on the machine that owns the project: they can hold credentials no secret
/// store knows, so redaction alone cannot keep them there.
pub fn remote_project_summary(project: &goat2_contracts::Project) -> Value {
    serde_json::json!({
        "id": project.id,
        "title": project.title,
        "workspaceRoot": project.workspace_root,
        "scriptCount": project.scripts.len(),
        // A label only: free-text model options stay on that machine with the script commands.
        "defaultModel": project.default_model_selection.as_ref().map(|m| {
            let label = if m.instance_id.as_str().is_empty() {
                m.model.clone()
            } else {
                format!("{}/{}", m.instance_id, m.model)
            };
            goat2_contracts::text::clamp_chars(&label, 120)
        }),
        "updatedAt": project.updated_at,
        "pinnedAt": project.pinned_at,
        "archivedAt": project.archived_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn remote_queue_calls_need_a_thread_refuse_a_host_and_keep_their_types() {
        let read =
            RemoteQueueCall::decode("queue.read", json!({"threadId":"t1","queuedRunId":"i1"}))
                .unwrap();
        assert!(!read.is_write());
        assert_eq!(read.thread_id().as_str(), "t1");
        let start = RemoteQueueCall::decode(
            "queued_run.start",
            json!({"threadId":"t1","queuedRunId":"i1","clientRequestId":"k"}),
        )
        .unwrap();
        assert!(start.is_write());
        for (path, args) in [
            ("queue.list", json!({})),
            (
                "queue.cancel",
                json!({"threadId":"t1","queuedRunId":"i1","host":"m-c"}),
            ),
            (
                "queue.edit",
                json!({"threadId":"t1","queuedRunId":"i1","text":"x","extra":1}),
            ),
            ("thread.stop", json!({"threadId":"t1"})),
        ] {
            assert!(RemoteQueueCall::decode(path, args).is_err(), "{path}");
        }
        assert_eq!(RemoteQueueCall::path_is_write("queue.resume"), Some(true));
        assert_eq!(RemoteQueueCall::path_is_write("queue.list"), Some(false));
        assert_eq!(RemoteQueueCall::path_is_write("project.list"), None);
        assert_eq!(
            without_host(json!({"threadId":"t1","host":"m-b"})),
            json!({"threadId":"t1"})
        );
    }

    #[test]
    fn remote_surface_calls_name_their_thread_and_refuse_what_cannot_cross() {
        let ok = |path: &str, write: bool, args: Value| decode_surface_call(path, write, &args);
        assert_eq!(
            ok(
                "thread.diff",
                false,
                json!({"threadId": "t1", "includePatch": false})
            ),
            Ok(Some(ThreadId::new("t1".to_owned())))
        );
        assert_eq!(
            ok(
                "workspace.read",
                false,
                json!({"threadId": "t1", "path": "a.txt"})
            ),
            Ok(Some(ThreadId::new("t1".to_owned())))
        );
        assert_eq!(ok("schedule.list", false, json!({})), Ok(None));
        assert_eq!(
            ok(
                "schedule.create",
                true,
                json!({"projectId": "p1", "prompt": "x", "schedule": {"type": "interval", "everyMs": 3600000}})
            ),
            Ok(None)
        );
        for (path, write, args) in [
            // A thread-scoped path names its thread; a workspace is reached through it.
            ("thread.diff", false, json!({})),
            ("worktree.status", false, json!({})),
            ("workspace.list", false, json!({"projectId": "p1"})),
            (
                "workspace.list",
                false,
                json!({"threadId": "t1", "projectId": "p1"}),
            ),
            // Never forwarded to a third machine.
            (
                "thread.diff",
                false,
                json!({"threadId": "t1", "host": "m-c"}),
            ),
            (
                "pull_request.list",
                false,
                json!({"threadId": "t1", "machine": "m-c"}),
            ),
            // Unknown fields, unknown paths, terminals, and a read sent as a write.
            (
                "pull_request.read",
                false,
                json!({"threadId": "t1", "extra": 1}),
            ),
            (
                "terminal.write",
                true,
                json!({"handle": "h", "data": "ls", "clientRequestId": "k"}),
            ),
            ("schedule.run", false, json!({"taskId": "s"})),
            ("schedule.run", true, json!({"taskId": " "})),
            ("schedule.run", true, json!({"taskId": "s", "host": "m-c"})),
            ("schedule.list", true, json!({})),
            ("schedule.delete", false, json!({"scheduledTaskId": "s"})),
            // The calling thread is not on the owning machine.
            (
                "schedule.create",
                true,
                json!({"prompt": "x", "schedule": {"type": "interval", "everyMs": 3600000}}),
            ),
            (
                "schedule.create",
                true,
                json!({"projectId": "p1", "prompt": "x", "bindToCurrentThread": true, "schedule": {"type": "interval", "everyMs": 3600000}}),
            ),
            (
                "schedule.update",
                true,
                json!({"scheduledTaskId": "s", "bindToCurrentThread": true}),
            ),
            // A webhook (or a signature on any trigger) would carry its secret: refused before sending.
            (
                "schedule.create",
                true,
                json!({"projectId": "p1", "prompt": "x", "schedule": {"type": "webhook", "signature": {"header": "X-Sig", "secret": "s3cret"}}}),
            ),
            (
                "schedule.create",
                true,
                json!({"projectId": "p1", "prompt": "x", "schedule": {"type": "interval", "everyMs": 3600000, "signature": {"header": "X-Sig", "secret": "s3cret"}}}),
            ),
            (
                "schedule.update",
                true,
                json!({"scheduledTaskId": "s", "schedule": {"type": "webhook"}}),
            ),
        ] {
            assert!(ok(path, write, args.clone()).is_err(), "{path} {args}");
        }
        // B-14: a fresh session per run is served on every machine, so it may be asked of a peer.
        for (path, args) in [
            (
                "schedule.create",
                json!({"projectId": "p1", "prompt": "x", "freshSession": true, "schedule": {"type": "interval", "everyMs": 3600000}}),
            ),
            (
                "schedule.update",
                json!({"scheduledTaskId": "s", "freshSession": true}),
            ),
        ] {
            assert!(ok(path, true, args.clone()).is_ok(), "{path} {args}");
        }
        // pull_request.list names its machine with `machine`; a forge search stays on this machine.
        assert!(
            ok(
                "pull_request.list",
                false,
                json!({"threadId": "t1", "states": ["open"]})
            )
            .is_ok()
        );
        assert!(
            ok(
                "pull_request.list",
                false,
                json!({"scope": "search", "host": "github.com"})
            )
            .is_err()
        );
        assert_eq!(
            surface_args(
                "pull_request.list",
                json!({"threadId": "t1", "machine": "m-b", "host": "github.com"})
            ),
            json!({"threadId": "t1", "host": "github.com"})
        );
        assert_eq!(
            surface_args("thread.diff", json!({"threadId": "t1", "host": "m-b"})),
            json!({"threadId": "t1"})
        );

        // repo.map supports threadId, projectId (+ optional relative path), or remote-absolute path.
        assert_eq!(
            ok("repo.map", false, json!({"threadId": "t1"})),
            Ok(Some(ThreadId::new("t1".to_owned())))
        );
        assert_eq!(ok("repo.map", false, json!({"projectId": "p1"})), Ok(None));
        assert_eq!(
            ok(
                "repo.map",
                false,
                json!({"projectId": "p1", "path": "crates/app"})
            ),
            Ok(None)
        );
        assert_eq!(
            ok("repo.map", false, json!({"path": "/srv/repos/app"})),
            Ok(None)
        );
        assert_eq!(
            remote_repo_map_capability(&json!({"threadId": "t1"})),
            Ok(goat2_host_peer::peer::MESH_CAP_REMOTE_REPO_MAP)
        );
        assert_eq!(
            remote_repo_map_capability(&json!({"projectId": "p1"})),
            Ok(goat2_host_peer::peer::MESH_CAP_REMOTE_REPO_MAP_EXTERNAL)
        );
        assert_eq!(
            remote_repo_map_capability(&json!({"path": "/srv/repos/app"})),
            Ok(goat2_host_peer::peer::MESH_CAP_REMOTE_REPO_MAP_EXTERNAL)
        );
        for bad in [
            json!({}),
            json!({"path": "src"}),
            json!({"path": "../other"}),
            json!({"path": "/srv/../etc"}),
            json!({"path": "//server/share/repo"}),
            json!({"threadId": "t1", "projectId": "p1"}),
            json!({"projectId": "p1", "host": "m-c"}),
            json!({"projectId": "   "}),
        ] {
            assert!(ok("repo.map", false, bad.clone()).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn the_call_ceiling_is_set_only_inside_its_scope() {
        assert_eq!(call_ceiling(), None);
        let inside =
            with_call_ceiling(RuntimeMode::AutoAcceptEdits, async { call_ceiling() }).await;
        assert_eq!(inside, Some(RuntimeMode::AutoAcceptEdits));
        assert_eq!(call_ceiling(), None);
    }
}
