//! Thread groups and force stop (Part 15 P15-6): the `thread_group.*` tools, `thread.force_stop`, and the
//! person's UI frames (`thread_group_change`, `force_stop_thread`), over the owner machine's store
//! ([ThreadGroupStore], goat2-host-store). Kept out of goat2-host-core, whose only part is the actor's
//! `Msg::ForceStop`.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use goat2_contracts::{
    CommandError, CommandValue, THREAD_FORCE_STOP_REASON_MAX_CHARS, THREAD_GROUP_CREATED_BY_PERSON,
    THREAD_GROUP_LOCAL_MACHINE, THREAD_GROUP_SPAWN_MAX_TASKS, ThreadForceStopAudit,
    ThreadForceStopInput, ThreadForceStopResult, ThreadForceStopStatus, ThreadGroup,
    ThreadGroupCreateInput, ThreadGroupDeleteInput, ThreadGroupDeleteResult, ThreadGroupListInput,
    ThreadGroupListResult, ThreadGroupMemberInput, ThreadGroupReadInput, ThreadGroupRequest,
    ThreadGroupRole, ThreadGroupRoleKnown, ThreadGroupSpawnFailure, ThreadGroupSpawnInput,
    ThreadGroupSpawnResult, ThreadGroupSpawned, ThreadGroupUpdateInput, ThreadId,
    is_valid_thread_group_machine_id,
};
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

fn decode<T: DeserializeOwned>(args: Value) -> Result<T, SurfaceResult> {
    serde_json::from_value(args).map_err(|e| {
        SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", e.to_string(), false)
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

/// An agent may change a group it made or is the parent of.
fn may_change(group: &ThreadGroup, caller: &Caller, owner: &str) -> bool {
    group.created_by == caller.thread_id.as_str()
        || group.members.iter().any(|m| {
            m.role == ThreadGroupRole::Parent
                && m.machine_id == owner
                && m.thread_id == caller.thread_id
        })
}

/// Every member on this machine names a thread that exists here.
fn check_local_members(
    host: &Host,
    owner: &str,
    members: &[ThreadGroupMemberInput],
) -> Result<(), SurfaceResult> {
    for member in members {
        let local = member.machine_id.as_deref().is_none_or(|m| m == owner);
        if local && host.store().card(&member.thread_id).is_none() {
            return Err(SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("thread {} not found on this machine", member.thread_id),
                false,
            ));
        }
    }
    Ok(())
}

fn list(host: &Host, args: Value) -> SurfaceResult {
    let input: ThreadGroupListInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return e,
    };
    match store(host) {
        Ok(store) => ok(&ThreadGroupListResult {
            groups: store.list(&input),
        }),
        Err(e) => store_err(e),
    }
}

fn read(host: &Host, args: Value) -> SurfaceResult {
    let input: ThreadGroupReadInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return e,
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
        Err(e) => return e,
    };
    let owner = owner_machine(host);
    if let Err(e) = check_local_members(host, &owner, &input.members) {
        return e;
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
        Err(e) => return e,
    };
    let owner = owner_machine(host);
    let store = match store(host) {
        Ok(store) => store,
        Err(e) => return store_err(e),
    };
    match store.get(&input.group_id) {
        Some(group) if !may_change(&group, caller, &owner) => return not_authorized(&group),
        Some(_) => {}
        None => {
            return store_err(ThreadGroupError {
                code: "not_found",
                message: format!("thread group {} not found", input.group_id),
            });
        }
    }
    if let Err(e) = check_local_members(host, &owner, &input.add_members) {
        return e;
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    match store.update(&owner, input, &now(), None) {
        Ok(outcome) => SurfaceResult::ok(updated_value(outcome)),
        Err(e) => store_err(e),
    }
}

async fn delete(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let input: ThreadGroupDeleteInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return e,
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
        Err(e) => return e,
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
                format!("tasks[{index}] asks for mode wait; a spawn starts its tasks async (wait with thread.wait)"),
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
    let created = {
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        match store.create(
            &owner,
            caller.thread_id.as_str(),
            ThreadGroupCreateInput {
                title: input.title.clone(),
                project_id: input.project_id.clone(),
                members: vec![parent],
                rollback_on_empty: Some(rollback_on_empty),
                client_request_id: None,
            },
            true,
            &now(),
            None,
        ) {
            Ok(group) => group,
            Err(e) => return store_err(e),
        }
    };
    let answers = join_all(tasks.into_iter().map(|args| surface.task_create(caller, args))).await;
    let mut spawned = Vec::new();
    let mut failed = Vec::new();
    for (index, answer) in answers.into_iter().enumerate() {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        match answer {
            SurfaceResult::Error { error } => failed.push(ThreadGroupSpawnFailure {
                index,
                code: error.reason,
                message: error.message,
            }),
            other => {
                let value = serde_json::to_value(&other)
                    .ok()
                    .and_then(|v| v.get("value").cloned())
                    .unwrap_or(Value::Null);
                match started_child(&value, &owner) {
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
                }
            }
        }
    }
    if spawned.is_empty() {
        // Compare-and-swap rollback: only the revision this spawn wrote, only while it holds no child.
        let rolled_back = rollback_on_empty
            && match store.rollback_if_empty(&created.group_id, created.revision) {
                Ok(done) => done,
                Err(e) => return store_err(e),
            };
        let group = if rolled_back {
            None
        } else {
            store.get(&created.group_id)
        };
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
    let group = match store.update(&owner, add, &now(), None) {
        Ok(ThreadGroupUpdated::Changed(group)) => Some(group),
        Ok(ThreadGroupUpdated::RolledBack(_)) => None,
        Err(e) => {
            // The children started; only the group record could not take them (removed meanwhile).
            tracing::warn!(group = %created.group_id, reason = e.code, "spawned children not added to their group");
            None
        }
    };
    ok(&ThreadGroupSpawnResult {
        group,
        spawned,
        failed,
        rolled_back: false,
    })
}

fn clamp_reason(reason: Option<String>) -> Option<String> {
    reason
        .map(|r| r.trim().chars().take(THREAD_FORCE_STOP_REASON_MAX_CHARS).collect::<String>())
        .filter(|r| !r.is_empty())
}

/// Write one audit line; a failed write is logged (the stop itself already happened).
fn audit(host: &Host, entry: &ThreadForceStopAudit) {
    match store(host).and_then(|store| store.append_force_stop_audit(entry)) {
        Ok(()) => tracing::info!(thread = %entry.thread_id, by = %entry.by, status = entry.status.as_str(), "thread force stop"),
        Err(e) => tracing::error!(thread = %entry.thread_id, reason = e.code, "force stop audit not written"),
    }
}

/// Force stop a thread on this machine for `by` (a thread id or [THREAD_GROUP_CREATED_BY_PERSON]).
pub(crate) async fn force_stop_local(
    host: &Host,
    thread_id: ThreadId,
    by: &str,
    reason: Option<String>,
) -> Result<ThreadForceStopResult, SurfaceResult> {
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
    let reason = clamp_reason(reason);
    let why = match &reason {
        Some(reason) => format!("force stopped: {reason}"),
        None => "force stopped".to_owned(),
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    if !host.send(&thread_id, Msg::ForceStop(why, tx)) {
        return Err(not_found());
    }
    let (status, had_session) = match tokio::time::timeout(FORCE_STOP_WAIT, rx).await {
        Ok(Ok(true)) => (ThreadForceStopStatus::Stopped, true),
        Ok(Ok(false)) => (ThreadForceStopStatus::AlreadyStopped, false),
        // The actor dropped the stop unanswered: the thread was deleted meanwhile.
        Ok(Err(_)) => return Err(not_found()),
        Err(_) => (ThreadForceStopStatus::Pending, false),
    };
    let had_run = before.active_run_id.is_some();
    let entry = ThreadForceStopAudit {
        audit_id: format!("fs_{}", uuid::Uuid::new_v4().simple()),
        at: now(),
        thread_id: thread_id.clone(),
        by: by.to_owned(),
        host: None,
        reason,
        stopped_run_id: (status == ThreadForceStopStatus::Stopped)
            .then(|| before.active_run_id.clone())
            .flatten(),
        status: status.clone(),
        had_run,
        had_session,
    };
    audit(host, &entry);
    Ok(ThreadForceStopResult {
        thread_id,
        status,
        audit: entry,
    })
}

async fn force_stop(surface: &McpSurface, caller: &Caller, args: Value) -> SurfaceResult {
    let input: ThreadForceStopInput = match decode(args) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let host: &Host = surface;
    match crate::mcp::remote_dispatch::resolve_target_host(host, input.host.as_deref()) {
        Ok(Some(peer)) => return force_stop_remote(host, caller, peer, input).await,
        Ok(None) => {}
        Err(e) => return e,
    }
    if let Err(e) = host.own_child_or_launch(caller, &input.thread_id) {
        return *e;
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    match force_stop_local(host, input.thread_id, caller.thread_id.as_str(), input.reason).await {
        Ok(result) => ok(&result),
        Err(e) => e,
    }
}

/// With `host`: the owning machine stops the thread and holds its queue (`thread.interrupt` stopCascade
/// over Pen 2); the audit line is written here, on the caller's machine.
async fn force_stop_remote(
    host: &Host,
    caller: &Caller,
    peer: String,
    input: ThreadForceStopInput,
) -> SurfaceResult {
    let reason = clamp_reason(input.reason);
    let args = api::ThreadInterruptArgs {
        thread_id: input.thread_id.clone(),
        host: Some(peer.clone()),
        run_id: None,
        reason: Some(match &reason {
            Some(reason) => format!("force stopped: {reason}"),
            None => "force stopped".to_owned(),
        }),
        stop_cascade: true,
        client_request_id: input
            .client_request_id
            .unwrap_or_else(|| format!("force-stop-{}", uuid::Uuid::new_v4().simple())),
    };
    let answer =
        crate::mcp::remote_dispatch::thread_interrupt_remote(host, caller, &peer, args).await;
    let SurfaceResult::Ok { value, .. } = &answer else {
        return answer;
    };
    let stopped = value["status"].as_str() != Some("no_active_run");
    let status = if stopped {
        ThreadForceStopStatus::Stopped
    } else {
        ThreadForceStopStatus::AlreadyStopped
    };
    let entry = ThreadForceStopAudit {
        audit_id: format!("fs_{}", uuid::Uuid::new_v4().simple()),
        at: now(),
        thread_id: input.thread_id.clone(),
        by: caller.thread_id.to_string(),
        host: Some(peer),
        reason,
        stopped_run_id: value["runId"].as_str().map(goat2_contracts::RunId::new),
        status: status.clone(),
        had_run: stopped,
        had_session: stopped,
    };
    audit(host, &entry);
    ok(&ThreadForceStopResult {
        thread_id: input.thread_id,
        status,
        audit: entry,
    })
}

/// The person's `thread_group_change` (no owner check: the person may change any group here).
pub(crate) async fn person_thread_group(
    host: &Host,
    client_request_id: &str,
    request: ThreadGroupRequest,
) -> Result<CommandValue, CommandError> {
    let store = store(host).map_err(command_err)?;
    let owner = owner_machine(host);
    let key = Some(format!("person:{client_request_id}"));
    let key = key.as_deref();
    match request {
        ThreadGroupRequest::Create(input) => {
            check_local_members(host, &owner, &input.members).map_err(surface_to_command)?;
            let group = store
                .create(&owner, THREAD_GROUP_CREATED_BY_PERSON, input, false, &now(), key)
                .map_err(command_err)?;
            Ok(CommandValue {
                thread_group: Some(Box::new(group)),
                ..CommandValue::default()
            })
        }
        ThreadGroupRequest::Update(input) => {
            check_local_members(host, &owner, &input.add_members).map_err(surface_to_command)?;
            let group_id = input.group_id.clone();
            match store.update(&owner, input, &now(), key).map_err(command_err)? {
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
        ThreadGroupRequest::Delete(input) => {
            let deleted = store
                .delete(&input.group_id, input.expected_revision, key)
                .map_err(command_err)?;
            Ok(CommandValue {
                thread_group_deleted: Some(Box::new(ThreadGroupDeleteResult {
                    group_id: input.group_id,
                    deleted,
                })),
                ..CommandValue::default()
            })
        }
    }
}

/// The person's `force_stop_thread`.
pub(crate) async fn person_force_stop(
    host: &Host,
    thread_id: ThreadId,
    reason: Option<String>,
) -> Result<ThreadForceStopResult, CommandError> {
    force_stop_local(host, thread_id, THREAD_GROUP_CREATED_BY_PERSON, reason)
        .await
        .map_err(surface_to_command)
}

#[cfg(test)]
#[path = "thread_groups_tests.rs"]
mod tests;

