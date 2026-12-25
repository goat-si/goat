//! Thread groups and force stop (Part 15 P15-6): the `thread_group.*` tools, `thread.force_stop`, and the
//! person's `orchestration_change` frame, over the owner machine's store ([ThreadGroupStore],
//! goat2-host-store). Kept out of goat2-host-core, whose part is the actor's `Msg::ForceStop`.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use goat2_contracts::{
    CommandError, CommandValue, OrchestrationRequest, RunId, THREAD_FORCE_STOP_REASON_MAX_CHARS,
    THREAD_GROUP_CREATED_BY_PERSON, THREAD_GROUP_LOCAL_MACHINE, THREAD_GROUP_SPAWN_MAX_TASKS,
    ThreadForceStopAudit, ThreadForceStopInput, ThreadForceStopResult, ThreadForceStopStatus,
    ThreadGroup, ThreadGroupCreateInput, ThreadGroupDeleteInput, ThreadGroupDeleteResult,
    ThreadGroupListInput, ThreadGroupMemberInput, ThreadGroupReadInput, ThreadGroupRole,
    ThreadGroupRoleKnown, ThreadGroupSpawnFailure, ThreadGroupSpawnInput, ThreadGroupSpawnResult,
    ThreadGroupSpawned, ThreadGroupUpdateInput, ThreadId, is_valid_thread_group_machine_id,
};
use goat2_engine_api::EngineSession;
use goat2_host_store::thread_groups::{ThreadGroupError, ThreadGroupStore, ThreadGroupUpdated};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::McpSurface;
use crate::api::{self, Caller, ErrorCode, McpHost, SurfaceResult, WsHost};
use crate::core::Host;
use crate::core::actor::Msg;

/// How long a force stop waits for the thread's actor before answering `pending` (the stop stays in the
/// thread's mailbox and runs when the actor takes it).
pub(crate) const FORCE_STOP_WAIT: Duration = Duration::from_secs(15);
/// How long the thread's actor has to take a force stop before the engine is torn down from outside it.
const FORCE_STOP_GRACE: Duration = Duration::from_secs(2);
/// How long a `pending` force stop's follow-up audit line waits for the actor.
const FORCE_STOP_LATE_AUDIT: Duration = Duration::from_secs(600);
/// The bound on the engine's hard teardown run from outside the actor.
const FORCE_SHUTDOWN_BUDGET: Duration = Duration::from_secs(3);

const PATHS: [&str; 7] = [
    "thread_group.create",
    "thread_group.list",
    "thread_group.read",
    "thread_group.update",
    "thread_group.delete",
    "thread_group.spawn",
    "thread.force_stop",
];

pub(crate) fn handles(path: &str) -> bool {
    PATHS.contains(&path)
}

/// One `thread_group.*` or `thread.force_stop` call of `caller`.
pub(crate) async fn handle_host(
    surface: &McpSurface,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    Some(match path {
        "thread_group.list" => list(surface, args),
        "thread_group.read" => read(surface, args),
        "thread_group.create" => create(surface, caller, args).await,
        "thread_group.update" => update(surface, caller, args).await,
        "thread_group.delete" => delete(surface, caller, args).await,
        "thread_group.spawn" => Box::pin(spawn(surface, caller, args)).await,
        "thread.force_stop" => Box::pin(force_stop(surface, caller, args)).await,
        _ => return None,
    })
}

/// This host's thread groups.
pub(crate) fn store(host: &Host) -> Result<Arc<ThreadGroupStore>, ThreadGroupError> {
    ThreadGroupStore::shared(&host.options().data_dir)
}

/// This machine's Pen node id, or [THREAD_GROUP_LOCAL_MACHINE] when Pen is off.
pub(crate) fn owner_machine(host: &Host) -> String {
    WsHost::this_machine(host)
        .map(|m| m.node_id)
        .filter(|id| is_valid_thread_group_machine_id(id))
        .unwrap_or_else(|| THREAD_GROUP_LOCAL_MACHINE.to_owned())
}

fn now() -> String {
    goat2_host_kit::util::now_rfc3339()
}

fn decode<T: DeserializeOwned>(args: Value) -> Result<T, Box<SurfaceResult>> {
    serde_json::from_value(args).map_err(|e| {
        Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            e.to_string(),
            false,
        ))
    })
}

fn ok<T: serde::Serialize>(value: &T) -> SurfaceResult {
    match serde_json::to_value(value) {
        Ok(value) => SurfaceResult::ok(value),
        Err(e) => SurfaceResult::err(ErrorCode::Internal, "internal", e.to_string(), false),
    }
}

fn error_code(code: &str) -> ErrorCode {
    match code {
        "invalid_params" => ErrorCode::InvalidRequest,
        "not_found" | "thread_not_found" => ErrorCode::NotFound,
        "revision_conflict" => ErrorCode::Conflict,
        "limit_reached" => ErrorCode::ResourceExhausted,
        "not_authorized" => ErrorCode::PermissionDenied,
        _ => ErrorCode::Internal,
    }
}

fn store_err(error: ThreadGroupError) -> SurfaceResult {
    let retryable = error.retryable();
    SurfaceResult::err(error_code(error.code), error.code, error.message, retryable)
}

fn command_err(error: ThreadGroupError) -> CommandError {
    let retryable = error.retryable();
    CommandError {
        code: error_code(error.code),
        reason: error.code.to_owned(),
        message: error.message,
        retryable,
        details: None,
    }
}

fn surface_to_command(result: SurfaceResult) -> CommandError {
    match result {
        SurfaceResult::Error { error } => CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        },
        _ => command_err(ThreadGroupError {
            code: "internal",
            message: "unexpected answer".into(),
        }),
    }
}

fn not_authorized(group: &ThreadGroup) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "not_authorized",
        format!(
            "thread group {} was made by another thread; only its maker, its parent or the person may change it",
            group.group_id
        ),
        false,
    )
}

/// An agent may change a group it made or is the parent of. The parent is on this machine under the id the group
/// was made with (`ownerMachine`, where the store puts a member named without a machine) or under this machine's
/// id now: Pen may give this machine a node id, or a new one, after the group was made.
fn may_change(group: &ThreadGroup, caller: &Caller, owner: &str) -> bool {
    group.created_by == caller.thread_id.as_str()
        || group.members.iter().any(|m| {
            m.role == ThreadGroupRole::Parent
                && (m.machine_id == group.owner_machine || m.machine_id == owner)
                && m.thread_id == caller.thread_id
        })
}

/// Every member on this machine names a thread that exists here. A member is on this machine when it names no
/// machine or one of `this_machine` (this machine's id now and, for an existing group, its `ownerMachine`).
fn check_local_members(
    host: &Host,
    this_machine: &[&str],
    members: &[ThreadGroupMemberInput],
) -> Result<(), Box<SurfaceResult>> {
    for member in members {
        let local = member
            .machine_id
            .as_deref()
            .is_none_or(|m| this_machine.contains(&m));
        if local && host.store().card(&member.thread_id).is_none() {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("thread {} not found on this machine", member.thread_id),
                false,
            )));
        }
    }
    Ok(())
}

fn list(host: &Host, args: Value) -> SurfaceResult {
    let input: ThreadGroupListInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return *e,
    };
    match store(host) {
        Ok(store) => ok(&store.list_page(&input)),
        Err(e) => store_err(e),
    }
}

fn read(host: &Host, args: Value) -> SurfaceResult {
    let input: ThreadGroupReadInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return *e,
    };
    let store = match store(host) {
        Ok(store) => store,
        Err(e) => return store_err(e),
    };
    match store.get(&input.group_id) {
        Some(group) => ok(&group),
        None => SurfaceResult::err(
            ErrorCode::NotFound,
            "not_found",
            format!("thread group {} not found", input.group_id),
            false,
        ),
    }
}

async fn create(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let input: ThreadGroupCreateInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return *e,
    };
    let owner = owner_machine(host);
    if let Err(e) = check_local_members(host, &[&owner], &input.members) {
        return *e;
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let store = match store(host) {
        Ok(store) => store,
        Err(e) => return store_err(e),
    };
    match store.create(&owner, caller.thread_id.as_str(), input, true, &now(), None) {
        Ok(group) => ok(&group),
        Err(e) => store_err(e),
    }
}

fn updated_value(outcome: ThreadGroupUpdated) -> Value {
    match outcome {
        ThreadGroupUpdated::Changed(group) => json!({ "group": group, "rolledBack": false }),
        ThreadGroupUpdated::RolledBack(id) => json!({ "groupId": id, "rolledBack": true }),
    }
}

async fn update(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let input: ThreadGroupUpdateInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return *e,
    };
    let owner = owner_machine(host);
    let store = match store(host) {
        Ok(store) => store,
        Err(e) => return store_err(e),
    };
    let group_machine = match store.get(&input.group_id) {
        Some(group) if !may_change(&group, caller, &owner) => return not_authorized(&group),
        Some(group) => group.owner_machine,
        None => {
            return store_err(ThreadGroupError {
                code: "not_found",
                message: format!("thread group {} not found", input.group_id),
            });
        }
    };
    if let Err(e) = check_local_members(host, &[&owner, &group_machine], &input.add_members) {
        return *e;
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    match store.update(input, &now(), None) {
        Ok(outcome) => SurfaceResult::ok(updated_value(outcome)),
        Err(e) => store_err(e),
    }
}

async fn delete(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let input: ThreadGroupDeleteInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return *e,
    };
    let owner = owner_machine(host);
    let store = match store(host) {
        Ok(store) => store,
        Err(e) => return store_err(e),
    };
    if let Some(group) = store.get(&input.group_id)
        && !may_change(&group, caller, &owner)
    {
        return not_authorized(&group);
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    match store.delete(&input.group_id, input.expected_revision, None) {
        Ok(deleted) => ok(&ThreadGroupDeleteResult {
            group_id: input.group_id,
            deleted,
        }),
        Err(e) => store_err(e),
    }
}

/// The thread a `task.create` answer started and the machine it runs on.
fn started_child(value: &Value, owner: &str) -> Option<(String, ThreadId)> {
    let thread = ["childThreadId", "taskId", "threadId"]
        .iter()
        .find_map(|k| value.get(*k).and_then(Value::as_str))?;
    let machine = value
        .get("peerNodeId")
        .and_then(Value::as_str)
        .filter(|id| is_valid_thread_group_machine_id(id))
        .unwrap_or(owner);
    Some((machine.to_owned(), ThreadId::new(thread)))
}

/// `<key>/<index>`, the key of the spawn's `index`th task when it brings none, within 256 characters.
fn child_key(key: &str, index: usize) -> String {
    let suffix = format!("/{index}");
    let keep = 256usize.saturating_sub(suffix.len());
    let mut head: String = key.chars().take(keep).collect();
    head.push_str(&suffix);
    head
}

async fn spawn(surface: &McpSurface, caller: &Caller, args: Value) -> SurfaceResult {
    let input: ThreadGroupSpawnInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return *e,
    };
    if input.tasks.is_empty() || input.tasks.len() > THREAD_GROUP_SPAWN_MAX_TASKS {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            format!("tasks takes 1 to {THREAD_GROUP_SPAWN_MAX_TASKS} task.create argument objects"),
            false,
        );
    }
    let mut tasks = Vec::with_capacity(input.tasks.len());
    for (index, task) in input.tasks.iter().enumerate() {
        let Some(object) = task.as_object() else {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!("tasks[{index}] is not an object"),
                false,
            );
        };
        if object.get("mode").and_then(Value::as_str) == Some("wait") {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!(
                    "tasks[{index}] asks for mode wait; a spawn starts its tasks async (wait with thread.wait)"
                ),
                false,
            );
        }
        let mut object = object.clone();
        if let Some(key) = input.client_request_id.as_deref()
            && !object.contains_key("clientRequestId")
        {
            object.insert("clientRequestId".into(), json!(child_key(key, index)));
        }
        match serde_json::from_value::<api::TaskCreateArgs>(Value::Object(object)) {
            Ok(args) => tasks.push(args),
            Err(e) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!("tasks[{index}]: {e}"),
                    false,
                );
            }
        }
    }
    let host: &Host = surface;
    let owner = owner_machine(host);
    let store = match store(host) {
        Ok(store) => store,
        Err(e) => return store_err(e),
    };
    let rollback_on_empty = input.rollback_on_empty.unwrap_or(true);
    let parent = ThreadGroupMemberInput {
        machine_id: None,
        thread_id: caller.thread_id.clone(),
        role: Some(ThreadGroupRoleKnown::Parent),
    };
    // Marked as a spawn until it ends: a host that stops in between rolls the empty group back at its
    // next start ([ThreadGroupStore::create_spawn_group]).
    let (created, replayed) = {
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let create = ThreadGroupCreateInput {
            title: input.title.clone(),
            project_id: input.project_id.clone(),
            members: vec![parent],
            rollback_on_empty: Some(rollback_on_empty),
            client_request_id: None,
        };
        // A repeat of a keyed spawn finds the group the first one made while it is kept (its children replay by their
        // keys); that group stays the first call's to fill or roll back.
        let key = input
            .client_request_id
            .as_deref()
            .map(|key| format!("spawn:{}:{key}", caller.thread_id));
        match store.create_spawn_group(
            &owner,
            caller.thread_id.as_str(),
            create,
            &now(),
            key.as_deref(),
        ) {
            Ok(made) => made,
            Err(e) => return store_err(e),
        }
    };
    // Children started here are on the group's owner machine (this machine's id may have changed since a replayed
    // group was made).
    let owner = created.owner_machine.clone();
    let answers = join_all(
        tasks
            .into_iter()
            .map(|args| surface.task_create(caller, args)),
    )
    .await;
    let mut spawned = Vec::new();
    let mut failed = Vec::new();
    let mut needs_human = false;
    for (index, answer) in answers.into_iter().enumerate() {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        match answer {
            SurfaceResult::Error { error } => failed.push(ThreadGroupSpawnFailure {
                index,
                code: error.reason,
                message: error.message,
            }),
            // Waiting on a person: the child may still start after the answer, so the group stays.
            SurfaceResult::NeedsHuman { handoff, .. } => {
                needs_human = true;
                failed.push(ThreadGroupSpawnFailure {
                    index,
                    code: "needs_human".into(),
                    message: serde_json::to_value(&handoff)
                        .ok()
                        .and_then(|h| h.get("reason").and_then(Value::as_str).map(str::to_owned))
                        .unwrap_or_else(|| "waiting on a person; add the child with thread_group.update once it starts".into()),
                });
            }
            SurfaceResult::Ok { value, .. } => match started_child(&value, &owner) {
                Some((machine_id, thread_id)) => spawned.push(ThreadGroupSpawned {
                    index,
                    machine_id,
                    thread_id,
                    task: value,
                }),
                None => failed.push(ThreadGroupSpawnFailure {
                    index,
                    code: "no_thread".into(),
                    message: "task.create answered without a thread id".into(),
                }),
            },
        }
    }
    if spawned.is_empty() {
        // Compare-and-swap rollback: only the revision this spawn wrote, only while it holds no child.
        let rolled_back = if rollback_on_empty && !needs_human && !replayed {
            match store.rollback_if_empty(&created.group_id, created.revision) {
                Ok(done) => done,
                Err(e) => return store_err(e),
            }
        } else {
            false
        };
        if !rolled_back
            && !replayed
            && let Err(e) = store.finish_spawn(&created.group_id)
        {
            return store_err(e);
        }
        let group = (!rolled_back)
            .then(|| store.get(&created.group_id))
            .flatten();
        return ok(&ThreadGroupSpawnResult {
            group,
            spawned,
            failed,
            rolled_back,
        });
    }
    let mut add = ThreadGroupUpdateInput::new(created.group_id.clone());
    add.add_members = spawned
        .iter()
        .map(|s| ThreadGroupMemberInput {
            machine_id: Some(s.machine_id.clone()),
            thread_id: s.thread_id.clone(),
            role: Some(ThreadGroupRoleKnown::Child),
        })
        .collect();
    let group = match store.update(add, &now(), None) {
        Ok(ThreadGroupUpdated::Changed(group)) => Some(group),
        Ok(ThreadGroupUpdated::RolledBack(_)) => None,
        Err(e) => {
            // The children started; only the group record could not take them (removed meanwhile). A group
            // left with its parent alone goes, as a spawn where nothing started does.
            tracing::warn!(group = %created.group_id, reason = e.code, "spawned children not added to their group");
            if !replayed
                && let Err(e) = store.rollback_if_empty(&created.group_id, created.revision)
            {
                tracing::warn!(group = %created.group_id, reason = e.code, "empty spawn group not rolled back");
            }
            None
        }
    };
    if !replayed && let Err(e) = store.finish_spawn(&created.group_id) {
        tracing::warn!(group = %created.group_id, reason = e.code, "spawn mark not cleared");
    }
    ok(&ThreadGroupSpawnResult {
        group,
        spawned,
        failed,
        rolled_back: false,
    })
}

fn clamp_reason(reason: Option<String>) -> Option<String> {
    reason
        .map(|r| {
            r.trim()
                .chars()
                .take(THREAD_FORCE_STOP_REASON_MAX_CHARS)
                .collect::<String>()
        })
        .filter(|r| !r.is_empty())
}

/// The thread's live engine session, if it has one.
fn live_session(host: &Host, id: &ThreadId) -> Option<Arc<dyn EngineSession>> {
    let sessions = host.sessions_table().lock().ok()?;
    sessions.get(id).map(|(_, session)| session.clone())
}

/// Whether the engine may be torn down from outside a busy actor: `session` is still the thread's live session
/// and, when the caller named a run, the thread's runtime still runs it and is not ending it. The actor marks a
/// run as ending, then clears it, before the card shows the end, so a run ending on its own (whose session the
/// next queued run may take) is never torn down from here. A run an ordinary Stop is already ending looks the
/// same, so a force stop after a Stop stuck on the engine waits for the actor (`pending`), which then tears the
/// engine down itself.
fn still_targeted(
    host: &Host,
    id: &ThreadId,
    run: Option<&RunId>,
    session: &Arc<dyn EngineSession>,
) -> bool {
    let runs_it = |run: &RunId| {
        host.runtime_of(id)
            .is_some_and(|rt| !rt.stopping && rt.active_run.as_ref() == Some(run))
    };
    run.is_none_or(runs_it) && live_session(host, id).is_some_and(|now| Arc::ptr_eq(&now, session))
}

/// The engine's hard teardown from outside its actor: `force_shutdown`, then `shutdown` (which stops the
/// process group of a driver without a hard teardown of its own), each bounded.
async fn hard_teardown(session: &dyn EngineSession, why: &str) {
    let _ = tokio::time::timeout(FORCE_SHUTDOWN_BUDGET, session.force_shutdown(why)).await;
    let _ = tokio::time::timeout(FORCE_SHUTDOWN_BUDGET, session.shutdown()).await;
}

/// Write one audit line; a failed write is logged (the stop itself already happened).
fn audit(host: &Host, entry: &ThreadForceStopAudit) {
    match store(host).and_then(|store| store.append_force_stop_audit(entry)) {
        Ok(()) => {
            tracing::info!(thread = %entry.thread_id, by = %entry.by, status = entry.status.as_str(), "thread force stop")
        }
        Err(e) => {
            tracing::error!(thread = %entry.thread_id, reason = e.code, "force stop audit not written")
        }
    }
}

/// Fill in what a stop found: `stopped` the actor's answer (or the teardown from outside it), none while
/// it has not answered. `had_session` stays what the thread had when the stop arrived.
fn settle(entry: &mut ThreadForceStopAudit, stopped: Option<bool>, run: Option<RunId>) {
    entry.at = now();
    entry.status = match stopped {
        Some(true) => ThreadForceStopStatus::Stopped,
        Some(false) => ThreadForceStopStatus::AlreadyStopped,
        None => ThreadForceStopStatus::Pending,
    };
    entry.had_session |= stopped == Some(true);
    entry.stopped_run_id = (stopped != Some(false)).then_some(run).flatten();
}

/// Force stop a thread on this machine for `by` (a thread id or [THREAD_GROUP_CREATED_BY_PERSON]).
///
/// The stop goes into the thread's mailbox (`Msg::ForceStop`). The actor checks the run the caller named
/// (with `run_id`, another run or none is left alone), tears the engine down hard
/// (`EngineSession::force_shutdown`: ACP agents TERM then KILL within 300 ms), then ends the run, holds
/// the queue and stops the engine. An actor that has not taken the stop after [FORCE_STOP_GRACE] is busy
/// (an engine that never answers): the same teardown then runs from here, as long as the card still shows
/// the named run on the same engine session, which also frees the actor. A stop the actor has still not
/// answered after [FORCE_STOP_WAIT] answers `pending`; its audit gets a second line with the same
/// `auditId` once the actor takes it.
pub(crate) async fn force_stop_local(
    host: &Host,
    input: ThreadForceStopInput,
    by: &str,
) -> Result<ThreadForceStopResult, SurfaceResult> {
    let thread_id = input.thread_id;
    let not_found = || {
        SurfaceResult::err(
            ErrorCode::NotFound,
            "thread_not_found",
            format!("thread {thread_id} not found"),
            false,
        )
    };
    let Some(before) = host.store().card(&thread_id) else {
        return Err(not_found());
    };
    let reason = clamp_reason(input.reason);
    let mut entry = ThreadForceStopAudit {
        audit_id: goat2_host_kit::util::new_id("fs"),
        at: now(),
        thread_id: thread_id.clone(),
        by: by.to_owned(),
        reason: reason.clone(),
        status: ThreadForceStopStatus::AlreadyStopped,
        had_run: before.active_run_id.is_some(),
        had_session: false,
        stopped_run_id: None,
    };
    // The run the caller named is over: nothing to stop (the actor checks this again when it takes a stop).
    let named_run_over = input
        .run_id
        .as_ref()
        .is_some_and(|run| before.active_run_id.as_ref() != Some(run));
    if !named_run_over {
        let why = match &reason {
            Some(reason) => format!("force stopped: {reason}"),
            None => "force stopped".to_owned(),
        };
        let live = live_session(host, &thread_id);
        entry.had_session = live.is_some() || entry.had_run;
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        if !host.send(
            &thread_id,
            Msg::ForceStop(why.clone(), input.run_id.clone(), tx),
        ) {
            return Err(not_found());
        }
        let mut torn_down = false;
        let answer = match tokio::time::timeout(FORCE_STOP_GRACE, &mut rx).await {
            Ok(answer) => Some(answer),
            Err(_) => {
                let targeted = live.as_ref().filter(|session| {
                    still_targeted(host, &thread_id, input.run_id.as_ref(), session)
                });
                if let Some(session) = targeted {
                    hard_teardown(session.as_ref(), &why).await;
                    torn_down = true;
                }
                tokio::time::timeout(FORCE_STOP_WAIT, &mut rx).await.ok()
            }
        };
        let stopped = match answer {
            // The actor dropped the stop unanswered: the thread was deleted meanwhile.
            Some(Err(_)) => return Err(not_found()),
            Some(Ok(stopped)) => Some(stopped || torn_down),
            None => None,
        };
        settle(&mut entry, stopped, before.active_run_id.clone());
        if stopped.is_none() {
            let (host, mut late) = (host.clone(), entry.clone());
            let run = before.active_run_id;
            tokio::spawn(async move {
                if let Ok(Ok(stopped)) = tokio::time::timeout(FORCE_STOP_LATE_AUDIT, rx).await {
                    settle(&mut late, Some(stopped || torn_down), run);
                    audit(&host, &late);
                }
            });
        }
    }
    audit(host, &entry);
    Ok(ThreadForceStopResult {
        thread_id,
        status: entry.status.clone(),
        audit: entry,
    })
}

/// A force stop's remembered answer under `key` (a repeat of the same request).
fn remembered_force_stop(store: &ThreadGroupStore, key: &str) -> Option<ThreadForceStopResult> {
    serde_json::from_value(store.remembered(key)?).ok()
}

/// Keep a settled answer for a repeat; a `pending` one is not kept, so a repeat asks the thread again.
fn remember_force_stop(store: &ThreadGroupStore, key: &str, result: &ThreadForceStopResult) {
    if result.status == ThreadForceStopStatus::Pending {
        return;
    }
    let value = serde_json::to_value(result).unwrap_or(Value::Null);
    if let Err(e) = store.remember_outcome(key, value) {
        tracing::warn!(reason = e.code, "force stop answer not kept for a repeat");
    }
}

async fn force_stop(surface: &McpSurface, caller: &Caller, args: Value) -> SurfaceResult {
    let input: ThreadForceStopInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return *e,
    };
    let host: &Host = surface;
    if let Some(peer_host) = input
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty() && *h != "local" && *h != owner_machine(host))
    {
        return crate::mcp::remote_dispatch::stop_remote(
            host,
            caller,
            peer_host,
            goat2_host_core::mcp::remote_dispatch::PeerRpcBody::ForceStopThread {
                caller_thread_id: caller.thread_id.clone(),
                thread_id: input.thread_id,
                run_id: input.run_id,
                reason: input.reason,
                caller_runtime_mode: None,
            },
        )
        .await;
    }
    if let Err(e) = host.own_child_or_launch(caller, &input.thread_id) {
        return *e;
    }
    // A repeat of a keyed call (same caller, same clientRequestId) answers what the first did; it writes and stops
    // nothing, so it needs no live caller run (the stop may have ended the caller's wait on that child).
    let keyed = input
        .client_request_id
        .as_ref()
        .map(|id| format!("mcp:{}:{id}", caller.thread_id))
        .and_then(|key| Some((store(host).ok()?, key)));
    if let Some(replayed) = keyed
        .as_ref()
        .and_then(|(store, key)| remembered_force_stop(store, key))
    {
        return ok(&replayed);
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    match force_stop_local(host, input, caller.thread_id.as_str()).await {
        Ok(result) => {
            if let Some((store, key)) = &keyed {
                remember_force_stop(store, key, &result);
            }
            ok(&result)
        }
        Err(e) => e,
    }
}

/// The person's `orchestration_change` (no owner check: the person may change any group and stop any
/// thread here). A repeat with the same `client_request_id` answers what the first did.
pub(crate) async fn person_orchestration(
    host: &Host,
    client_request_id: &str,
    request: OrchestrationRequest,
) -> Result<CommandValue, CommandError> {
    let store = store(host).map_err(command_err)?;
    let owner = owner_machine(host);
    let key = format!("person:{client_request_id}");
    match request {
        OrchestrationRequest::CreateGroup(input) => {
            check_local_members(host, &[&owner], &input.members)
                .map_err(|e| surface_to_command(*e))?;
            let group = store
                .create(
                    &owner,
                    THREAD_GROUP_CREATED_BY_PERSON,
                    input,
                    false,
                    &now(),
                    Some(&key),
                )
                .map_err(command_err)?;
            Ok(CommandValue {
                thread_group: Some(Box::new(group)),
                ..CommandValue::default()
            })
        }
        OrchestrationRequest::UpdateGroup(input) => {
            // An unknown group gets the store's not_found from update.
            let group_machine = store
                .get(&input.group_id)
                .map_or_else(|| owner.clone(), |g| g.owner_machine);
            check_local_members(host, &[&owner, &group_machine], &input.add_members)
                .map_err(|e| surface_to_command(*e))?;
            let group_id = input.group_id.clone();
            match store
                .update(input, &now(), Some(&key))
                .map_err(command_err)?
            {
                ThreadGroupUpdated::Changed(group) => Ok(CommandValue {
                    thread_group: Some(Box::new(group)),
                    ..CommandValue::default()
                }),
                ThreadGroupUpdated::RolledBack(_) => Ok(CommandValue {
                    thread_group_deleted: Some(Box::new(ThreadGroupDeleteResult {
                        group_id,
                        deleted: true,
                    })),
                    ..CommandValue::default()
                }),
            }
        }
        OrchestrationRequest::DeleteGroup(input) => {
            let deleted = store
                .delete(&input.group_id, input.expected_revision, Some(&key))
                .map_err(command_err)?;
            Ok(CommandValue {
                thread_group_deleted: Some(Box::new(ThreadGroupDeleteResult {
                    group_id: input.group_id,
                    deleted,
                })),
                ..CommandValue::default()
            })
        }
        OrchestrationRequest::ForceStop(input) => {
            let result = match remembered_force_stop(&store, &key) {
                Some(replayed) => replayed,
                None => {
                    let result = force_stop_local(host, input, THREAD_GROUP_CREATED_BY_PERSON)
                        .await
                        .map_err(surface_to_command)?;
                    remember_force_stop(&store, &key, &result);
                    result
                }
            };
            Ok(CommandValue {
                force_stop: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
    }
}

#[async_trait::async_trait]
impl api::OrchestrationUi for McpSurface {
    fn thread_group_store(&self) -> Result<Arc<ThreadGroupStore>, String> {
        store(self).map_err(|e| e.message)
    }

    async fn person_orchestration(
        &self,
        client_request_id: &str,
        request: OrchestrationRequest,
    ) -> Result<CommandValue, CommandError> {
        person_orchestration(self, client_request_id, request).await
    }

    fn external_job_store(
        &self,
    ) -> Result<
        Arc<goat2_host_ports::external_jobs::ExternalJobStore>,
        goat2_host_ports::external_jobs::JobError,
    > {
        super::external_jobs::store(self)
    }
}

#[cfg(test)]
#[path = "thread_groups_tests.rs"]
mod tests;
