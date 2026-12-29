//! Portable timers bound to transferred chats. Webhook credentials, shell gates,
//! launch directories and projects cannot follow a chat onto another computer.
//! A routine with a gate script, a webhook or an app event trigger is local-only: it stays on the
//! computer that holds it and runs there while that computer is the Hub. Every copy
//! and move leaves it out, so it can never hold back the bot's other routines (#6215).
//! A computer that installs its own archive (late-solo adoption) rebinds them.
//!
//! One kind of webhook does move, on its own and after the archive is installed: one whose public
//! address the owner marked portable ([super::super::webhook_move]).
use super::*;
use crate::scheduled_tasks::{
    LastRunRecord, LastRunStatus, StoredNotificationPolicy, StoredSchedule, StoredTiming,
    TaskRecord,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Routine {
    pub(super) id: String,
    thread: ThreadId,
    title: String,
    prompt: String,
    enabled: bool,
    fresh: bool,
    schedule: StoredSchedule,
    notifications: StoredNotificationPolicy,
    timing: StoredTiming,
    next: Option<i64>,
    status: LastRunStatus,
    last: Option<LastRunRecord>,
    runs: Vec<LastRunRecord>,
    count: u64,
    last_at: Option<i64>,
    created: i64,
    updated: i64,
}

/// A gate script runs local code, a webhook holds local credentials, and event triggers
/// (app events, MCP events, thread events) listen to connections and servers that exist only here.
/// A routine with a start or an end stays too: an older computer refuses an archive with a field it does
/// not know, and a copy without them would run too early or never stop.
fn local_only(task: &TaskRecord) -> bool {
    task.gate_script.is_some()
        || task.schedule.is_event_triggered()
        || task.starts_at_ms.is_some()
        || task.expires_at_ms.is_some()
}

/// The webhooks that follow the Hub, with the chat each is bound to. Not one of a routine that is
/// off or has a gate script, nor one whose address is not portable: those stay local-only.
pub(super) fn portable_webhooks(
    host: &Host,
    gateway: &goat2_host_core::gateway::store::GatewayStore,
) -> ResultOf<Vec<(String, ThreadId)>> {
    let tasks = host
        .scheduled_tasks()
        .store()
        .lock()
        .map_err(|_| "scheduler lock")?
        .list_tasks(None)
        .map_err(|_| "cannot read webhooks")?;
    let mut found = Vec::new();
    for task in tasks {
        let Some(thread) = task.bound_thread_id else {
            continue;
        };
        if !task.enabled || !task.schedule.is_webhook() || task.gate_script.is_some() {
            continue;
        }
        let route = gateway.public_route(&task.id);
        if route
            .map_err(|_| "cannot read webhook addresses")?
            .is_some_and(|r| r.portable)
        {
            found.push((task.id, ThreadId::new(thread)));
        }
    }
    Ok(found)
}

pub(super) fn capture(host: &Host, threads: &BTreeSet<ThreadId>) -> ResultOf<Vec<Routine>> {
    let store = host
        .scheduled_tasks()
        .store()
        .lock()
        .map_err(|_| "scheduler lock")?;
    let mut tasks = Vec::new();
    for thread in threads {
        for t in store
            .list_tasks_by_bound_thread(thread.as_str())
            .map_err(|_| "cannot read bound tasks")?
        {
            if local_only(&t) {
                continue;
            }
            if t.last_run_status == LastRunStatus::Running {
                return Err("bound routine is still running".into());
            }
            if tasks.len() >= 4096 {
                return Err("too many bound tasks".into());
            }
            tasks.push(Routine {
                id: t.id,
                thread: thread.clone(),
                title: t.title,
                prompt: t.prompt,
                enabled: t.enabled,
                fresh: t.fresh_session,
                schedule: t.schedule,
                notifications: t.notification_policy,
                timing: t.timing,
                next: t.next_run_at_ms,
                status: t.last_run_status,
                last: t.last_run,
                runs: t.recent_runs,
                count: t.run_count,
                last_at: t.last_run_at_ms,
                created: t.created_at_ms,
                updated: t.updated_at_ms,
            });
        }
    }
    clean(host, &tasks)
}

/// Installing an archive gives each chat a new id. Local-only routines never travel, but
/// the computer that holds them can be the one installing its own archive: rebind them to
/// the installed chats so they keep running. Only a verified installation of this
/// computer's own seal calls this; thread ids from another computer mean nothing here.
pub(super) fn rebind_local(host: &Host, map: &Mapping) -> ResultOf<()> {
    let mut store = host
        .scheduled_tasks()
        .store()
        .lock()
        .map_err(|_| "scheduler lock")?;
    for (from, to) in &map.threads {
        for mut task in store
            .list_tasks_by_bound_thread(from.as_str())
            .map_err(|_| "cannot read bound tasks")?
        {
            if !local_only(&task) {
                continue;
            }
            task.bound_thread_id = Some(to.to_string());
            for run in task.last_run.iter_mut().chain(task.recent_runs.iter_mut()) {
                if run.thread_id.as_deref() == Some(from.as_str()) {
                    run.thread_id = Some(to.to_string());
                }
            }
            store
                .update_task(&task)
                .map_err(|_| "cannot rebind local routine")?;
        }
    }
    Ok(())
}

pub(super) fn validate(tasks: &[Routine], map: &Mapping) -> ResultOf<()> {
    let mut ids = BTreeSet::new();
    for t in tasks {
        if !ids.insert(&t.id)
            || !map.threads.contains_key(&t.thread)
            || t.schedule.is_event_triggered()
            || t.status == LastRunStatus::Running
            || t.schedule.clone().validate_and_normalize().is_err()
            || t.count > i64::MAX as u64
            || tasks.len() > 4096
        {
            return Err("invalid Hub routine".into());
        }
    }
    Ok(())
}

pub(super) fn install(host: &Host, tasks: &[Routine], map: &Mapping, op: &str) -> ResultOf<()> {
    let mut store = host
        .scheduled_tasks()
        .store()
        .lock()
        .map_err(|_| "scheduler lock")?;
    for t in tasks {
        let thread = map.threads[&t.thread].to_string();
        let remap = |mut r: LastRunRecord| {
            if r.thread_id.as_deref() == Some(t.thread.as_str()) {
                r.thread_id = Some(thread.clone());
            }
            r
        };
        let id = if let Some(rest) = t.id.strip_prefix("imported/") {
            let (namespace, source) = rest
                .split_once('/')
                .ok_or("invalid Hub routine namespace")?;
            if namespace.len() != 64
                || !namespace.bytes().all(|b| b.is_ascii_hexdigit())
                || !valid(source)
            {
                return Err("invalid Hub routine reference".into());
            }
            t.id.clone()
        } else {
            local("task", op, &t.id)
        };
        let task = TaskRecord {
            id,
            project_id: String::new(),
            title: t.title.clone(),
            prompt: t.prompt.clone(),
            enabled: t.enabled,
            bound_thread_id: Some(thread.clone()),
            fresh_session: t.fresh,
            schedule: t.schedule.clone(),
            notification_policy: t.notifications,
            next_run_at_ms: t.next,
            last_run_status: t.status,
            last_run: t.last.clone().map(remap),
            recent_runs: t.runs.iter().cloned().map(remap).collect(),
            last_run_error: None,
            run_count: t.count,
            last_run_at_ms: t.last_at,
            webhook_token: None,
            webhook_secret_digest: None,
            webhook_signature_secret_ref: None,
            creator_model_selection: None,
            creator_runtime_mode: None,
            creator_cwd: None,
            creator_project_id: None,
            gate_script: None,
            gate_timeout_ms: None,
            timing: t.timing.clone(),
            starts_at_ms: None,
            expires_at_ms: None,
            created_at_ms: t.created,
            updated_at_ms: t.updated,
        };
        match store
            .get_task(&task.id)
            .map_err(|_| "cannot read Hub routine")?
        {
            Some(existing) if existing == task => (),
            Some(_) => return Err("Hub routine collision".into()),
            None => store
                .insert_task(&task)
                .map_err(|_| "cannot install Hub routine")?,
        }
    }
    Ok(())
}
