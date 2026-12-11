//! Detached starts, warmups, test pauses, fork admission and refresh commands.

use super::*;

/// Serializes refresh and fork dedupe checks with in-flight registration. Fork takes the command
/// lock first; refresh never takes it. Both take dedupe before in_flight under this mutex.
pub(super) static REFRESH_ADMISSION: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn spawn_detached_start(host: &Host, start: DetachedStart) {
    let owned_host = host.clone();
    let task = tokio::spawn(async move {
        let DetachedStart {
            key,
            args,
            frame,
            arrived,
            conn_id,
            conn_alive,
            answered,
        } = start;
        let mut finish = FinishInFlight {
            host: &owned_host,
            key: &key,
            answered: Some(answered),
            issue_write: false,
            persist_unknown_on_drop: false,
            unknown_on_drop: true,
        };
        #[cfg(any(test, feature = "test-support"))]
        if !pause_test_start(&owned_host, &key).await {
            return;
        }
        warm_plan_probe(&owned_host, &frame).await;
        let remote = matches!(
            frame,
            Command::StartThread {
                machine: Some(_),
                ..
            }
        );
        let guard = if remote {
            None
        } else {
            Some(owned_host.inner.command_lock.lock("StartThread").await)
        };
        let executed = execute(
            &owned_host,
            frame,
            arrived,
            conn_id,
            conn_alive.as_ref(),
            false,
        )
        .await;
        let _guard = match guard {
            Some(guard) => guard,
            None => owned_host.inner.command_lock.lock("StartThread").await,
        };
        let reply = remember(&owned_host, key.clone(), args, executed, false, false);
        finish.answer(reply);
    });
    let mut tasks = host.inner.merge_tasks.lock().expect("merge tasks");
    tasks.retain(|task| !task.is_finished());
    tasks.push(task);
}

pub(super) async fn warm_plan_probe(host: &Host, frame: &Command) {
    if !host.inner.opts.plan_mode_enabled {
        return;
    }
    let provider = match frame {
        Command::SendInput { thread_id, .. } if host.is_thread_in_plan_mode(thread_id) => host
            .inner
            .store
            .card(thread_id)
            .map(|card| card.engine.provider_instance_id),
        Command::StartThread {
            machine: None,
            interaction_mode,
            model_selection,
            parent,
            side_chat_of,
            ..
        } if matches!(
            interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        ) || parent
            .as_ref()
            .is_some_and(|id| host.is_thread_in_plan_mode(id)) =>
        {
            model_selection
                .as_ref()
                .map(|s| s.instance_id.clone())
                .or_else(|| {
                    side_chat_of
                        .as_ref()
                        .and_then(|id| host.inner.store.card(id))
                        .map(|card| card.engine.provider_instance_id)
                })
        }
        Command::ChangeThread {
            thread_id,
            interaction_mode,
            model_selection,
            ..
        } if matches!(
            interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        ) || (interaction_mode.is_none()
            && model_selection.is_some()
            && host.is_thread_in_plan_mode(thread_id)) =>
        {
            model_selection
                .as_ref()
                .map(|s| s.instance_id.clone())
                .or_else(|| {
                    host.inner
                        .store
                        .card(thread_id)
                        .map(|card| card.engine.provider_instance_id)
                })
        }
        _ => None,
    };
    if let Some(id) = provider {
        let _ = host
            .inner
            .providers
            .instance_plan_mode(host, &id, true)
            .await;
    }
}

/// Probe every live thread's folder once, a few at a time, bounded and off the workers (fs_gate),
/// before checks that resolve them again where they must not wait: a folder that does not answer
/// is then known to the gate and answers at once there. Gives up after twice the probe bound.
pub(super) async fn warm_thread_folders(host: &Host) {
    const AT_ONCE: usize = 8;
    let mut folders: Vec<String> = host
        .inner
        .store
        .cards()
        .iter()
        .map(|card| card.resolved_cwd().to_owned())
        .filter(|folder| !folder.trim().is_empty())
        .collect();
    folders.sort();
    folders.dedup();
    let mut pending = folders.into_iter();
    let mut running = tokio::task::JoinSet::new();
    let deadline = tokio::time::Instant::now() + 2 * goat2_host_worktree::fs_gate::PROBE_TIMEOUT;
    loop {
        while running.len() < AT_ONCE
            && let Some(folder) = pending.next()
        {
            running.spawn(async move {
                let _ = canonical_bounded(std::path::Path::new(&folder)).await;
            });
        }
        match tokio::time::timeout_at(deadline, running.join_next()).await {
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub static MEMORY_TEST_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(any(test, feature = "test-support"))]
pub async fn pause_test_memory(key: &str) {
    let pause = MEMORY_TEST_PAUSE.lock().unwrap().remove(key);
    if let Some(pause) = pause {
        let _ = pause.entered.send(());
        let _ = tokio::time::timeout(std::time::Duration::from_secs(20), pause.release).await;
    }
}

#[cfg(any(test, feature = "test-support"))]
pub static START_TEST_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(any(test, feature = "test-support"))]
pub async fn pause_test_start(host: &Host, key: &str) -> bool {
    let pause = START_TEST_PAUSE.lock().unwrap().remove(key);
    if let Some(pause) = pause {
        let shutdown = host.inner.merge_shutdown.notified();
        tokio::pin!(shutdown);
        shutdown.as_mut().enable();
        let _ = pause.entered.send(());
        if host.is_shutting_down() {
            return false;
        }
        tokio::select! { _ = pause.release => {}, _ = shutdown => return false }
    }
    true
}

#[cfg(any(test, feature = "test-support"))]
pub static MERGE_TEST_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(any(test, feature = "test-support"))]
pub static MERGE_TEST_ADMIT_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(any(test, feature = "test-support"))]
pub static MERGE_TEST_FAIL_SETTLEMENT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<String>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));

#[cfg(any(test, feature = "test-support"))]
pub struct MergeTestPause {
    pub entered: tokio::sync::oneshot::Sender<()>,
    pub release: tokio::sync::oneshot::Receiver<()>,
}

#[cfg(any(test, feature = "test-support"))]
pub async fn pause_test_merge(host: &Host, key: &str) -> bool {
    let pause = {
        let mut slot = MERGE_TEST_PAUSE.lock().unwrap();
        slot.remove(key)
    };
    if let Some(pause) = pause {
        let shutdown = host.inner.merge_shutdown.notified();
        tokio::pin!(shutdown);
        shutdown.as_mut().enable();
        let _ = pause.entered.send(());
        if host.is_shutting_down() {
            return false;
        }
        tokio::select! {
            _ = pause.release => {},
            _ = shutdown => return false,
        }
    }
    true
}

pub(super) fn fork_admission(
    host: &Host,
    key: &str,
    args: &Value,
    merge: bool,
) -> RefreshAdmission {
    let _admit = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
    let cached = host.inner.dedupe.lock().expect("dedupe").get(key);
    let mut in_flight = host.inner.in_flight.lock().expect("in flight");
    let conflict = || {
        RefreshAdmission::Reply(Box::new(Err(command_error(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        ))))
    };
    match (cached, in_flight.get(key)) {
        (_, Some(running)) if merge && &running.args != args => conflict(),
        (_, Some(running)) if merge => RefreshAdmission::Wait(running.reply.clone()),
        (Some(entry), _)
            if merge
                && entry.args.as_ref().is_some_and(|saved| {
                    saved.get("type").and_then(Value::as_str) == Some("merge_back")
                }) =>
        {
            let (answered, reply) = tokio::sync::watch::channel(None);
            in_flight.insert(
                key.to_owned(),
                InFlight {
                    args: args.clone(),
                    reply,
                },
            );
            RefreshAdmission::Run(answered)
        }
        (Some(entry), _) if entry.args.as_ref().is_none_or(|saved| saved != args) => conflict(),
        (Some(entry), _) if !entry.rerun => {
            RefreshAdmission::Reply(Box::new(entry.reply.map(|mut value| {
                value.deduped = Some(true);
                value
            })))
        }
        (_, Some(running)) if &running.args != args => conflict(),
        (_, Some(running)) => RefreshAdmission::Wait(running.reply.clone()),
        _ => {
            let (answered, reply) = tokio::sync::watch::channel(None);
            in_flight.insert(
                key.to_owned(),
                InFlight {
                    args: args.clone(),
                    reply,
                },
            );
            RefreshAdmission::Run(answered)
        }
    }
}

/// refresh_providers with the dedupe rules but never the command lock: a command holding that
/// lock while it awaits an actor must not push the refresh past its answer bound (item 3 reviews
/// r3 P1, r5-r7; lane E decision). Its cache and in-flight entries use their own mutexes, so
/// repeats and conflicts work as for any command; a locked command racing a refresh with the
/// same clientRequestId can both run (accepted: a refresh is idempotent), except for forks,
/// whose admission also uses REFRESH_ADMISSION.
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub(super) async fn refresh_command(
    host: &Host,
    frame: Command,
    key: String,
    arrived: tokio::time::Instant,
) -> CommandReply {
    let args = dedupe_args(&frame);
    let conflict = || {
        Err(command_error(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        ))
    };
    let admission = {
        let _admit = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
        let cached = host.inner.dedupe.lock().expect("dedupe").get(&key);
        let mut in_flight = host.inner.in_flight.lock().expect("in flight");
        match (cached, in_flight.get(&key)) {
            (Some(entry), _) if !entry.matches(&frame, &args) => {
                RefreshAdmission::Reply(Box::new(conflict()))
            }
            (Some(entry), _) if !entry.rerun => {
                RefreshAdmission::Reply(Box::new(entry.reply.map(|mut v| {
                    v.deduped = Some(true);
                    v
                })))
            }
            (_, Some(running)) if running.args != args => {
                RefreshAdmission::Reply(Box::new(conflict()))
            }
            (_, Some(running)) => RefreshAdmission::Wait(running.reply.clone()),
            _ => {
                let (answered, reply) = tokio::sync::watch::channel(None);
                in_flight.insert(
                    key.clone(),
                    InFlight {
                        args: args.clone(),
                        reply,
                    },
                );
                RefreshAdmission::Run(answered)
            }
        }
    };
    let answered = match admission {
        RefreshAdmission::Reply(reply) => return *reply,
        RefreshAdmission::Wait(mut reply) => {
            let reply = match reply.wait_for(Option::is_some).await {
                Ok(reply) => reply.clone().expect("checked"),
                Err(_) => Err(command_error(
                    Reason::Internal,
                    "the command did not answer",
                )),
            };
            return reply.map(|mut v| {
                v.deduped = Some(true);
                v
            });
        }
        RefreshAdmission::Run(answered) => answered,
    };
    let mut finish = FinishInFlight {
        host,
        key: &key,
        answered: Some(answered),
        issue_write: false,
        persist_unknown_on_drop: false,
        unknown_on_drop: false,
    };
    let executed = execute(host, frame, arrived, 0, None, false).await;
    let reply = remember(host, key.clone(), args, executed, false, false);
    finish.answer(reply.clone());
    reply
}
