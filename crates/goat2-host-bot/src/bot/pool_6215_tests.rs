//! #6215: a routine with a gate script or a webhook is local-only. It never travels in a Hub
//! copy or move, and it must never stop the bot's other routines from firing or being copied.
use super::*;
use crate::bot::auto_hub::tests::{
    clean, connect_learner, copied_routines, join_learners, link, move_home, refuse_copies,
    write_during_copy,
};
use crate::scheduled_tasks::{
    LastRunStatus, StoredNotificationPolicy, StoredSchedule, TaskRecord, TimerClaim,
};
use goat2_contracts::ThreadId;
use std::collections::BTreeSet;

const HOUR: i64 = 3_600_000;

fn routine(id: &str, thread: &ThreadId, next: Option<i64>) -> TaskRecord {
    TaskRecord {
        id: id.into(),
        project_id: String::new(),
        title: id.into(),
        prompt: format!("Run {id}"),
        enabled: true,
        bound_thread_id: Some(thread.to_string()),
        fresh_session: false,
        schedule: StoredSchedule::Interval {
            every_ms: HOUR as u64,
        },
        notification_policy: StoredNotificationPolicy::AllRuns,
        next_run_at_ms: next,
        last_run_status: LastRunStatus::Never,
        last_run: None,
        recent_runs: Vec::new(),
        last_run_error: None,
        run_count: 0,
        last_run_at_ms: None,
        webhook_token: None,
        webhook_secret_digest: None,
        webhook_signature_secret_ref: None,
        creator_model_selection: None,
        creator_runtime_mode: None,
        creator_cwd: None,
        creator_project_id: None,
        gate_script: None,
        gate_timeout_ms: None,
        timing: Default::default(),
        created_at_ms: 1,
        updated_at_ms: 1,
        starts_at_ms: None,
        expires_at_ms: None,
    }
}

fn gated(mut task: TaskRecord, enabled: bool) -> TaskRecord {
    task.gate_script = Some("exit 1".into());
    task.enabled = enabled;
    if !enabled {
        task.next_run_at_ms = None;
    }
    task
}

fn webhook(mut task: TaskRecord) -> TaskRecord {
    task.schedule = StoredSchedule::Webhook {
        signature: None,
        max_delivery_age_minutes: None,
        dedupe: None,
        filters: None,
        allow_checks_without_pull_request: None,
        capture_mode: None,
    };
    task.next_run_at_ms = None;
    task.webhook_token = Some("local-webhook-token".into());
    task
}

/// Bot schedule edits are Hub writes: the next copy must carry them.
async fn add_routines(host: &Host, tasks: &[TaskRecord]) {
    let write = host.bot_runtime().begin_bot_write(host).await.unwrap();
    {
        let mut store = host.scheduled_tasks().store().lock().unwrap();
        for task in tasks {
            store.insert_task(task).unwrap();
        }
    }
    write.finish(host).await.unwrap();
}

/// The scheduler's bot timer claim (runner/dispatch.rs): the sealed result, the claimed ids
/// and any release reasons. A release puts the claimed occurrences back, as the runner does.
async fn claim_due(
    host: &Host,
    thread: &ThreadId,
    now: i64,
) -> (Result<(), String>, Vec<String>, Vec<String>) {
    let claimed = std::sync::Mutex::new(Vec::<(String, TimerClaim)>::new());
    let mut released = Vec::new();
    let store = host.scheduled_tasks().store();
    let sealed = host
        .bot_runtime()
        .claim_bot_timers(
            host,
            &mut || {
                let due = std::cell::RefCell::new(BTreeMap::new());
                *claimed.lock().unwrap() = store
                    .lock()
                    .unwrap()
                    .claim_due_tasks_if(now, |t| {
                        let mine = t.bound_thread_id.as_deref() == Some(thread.as_str());
                        if mine {
                            due.borrow_mut()
                                .insert(t.id.clone(), t.next_run_at_ms.unwrap());
                        }
                        mine
                    })
                    .unwrap()
                    .into_iter()
                    .map(|t| (t.id.clone(), TimerClaim::new(&t, due.borrow()[&t.id])))
                    .collect();
            },
            &mut |error: &str| {
                let claims: Vec<_> = (claimed.lock().unwrap().iter())
                    .map(|(_, claim)| claim.clone())
                    .collect();
                store
                    .lock()
                    .unwrap()
                    .release_claimed_tasks(&claims, error, now)
                    .unwrap();
                released.push(error.to_owned());
            },
        )
        .await;
    let ids = claimed
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    (sealed, ids, released)
}

#[tokio::test]
async fn local_only_routines_never_block_the_bots_other_timers_or_copies() {
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    let (_locks, _) = join_learners(&hosts).await;
    let _peers = connect_learner(&hosts);
    let (owner, receiver) = (&hosts["first"], &hosts["second"]);
    clean(owner).await;
    let thread = main_of(owner).unwrap().session_thread_id;
    let now = owner.scheduled_tasks().now_ms();
    add_routines(
        owner,
        &[
            routine("plain", &thread, Some(now)),
            gated(routine("gate-on", &thread, Some(now)), true),
            gated(routine("gate-off", &thread, None), false),
            webhook(routine("hook", &thread, None)),
        ],
    )
    .await;

    // Replication carries the portable routine and leaves the local-only ones out.
    assert_eq!(
        copied_routines(owner, receiver).await,
        BTreeMap::from([("plain".to_owned(), Some(now))])
    );

    // The timer claim seals, so both the plain routine and the Hub's own gate routine fire here.
    let (sealed, claimed, released) = claim_due(owner, &thread, now).await;
    assert_eq!(sealed, Ok(()));
    assert_eq!(claimed, ["gate-on", "plain"]);
    assert!(released.is_empty(), "{released:?}");
    for id in ["gate-on", "gate-off", "hook"] {
        let task = owner.scheduled_tasks().get_task(id).unwrap().unwrap();
        assert!(task.gate_script.is_some() || task.schedule.is_webhook());
    }

    // A claim whose seal fails is handed back to the scheduler before admission ends. The
    // sender already saved a copy holding the claim, so the release gets a revision of its
    // own: once the receiver recovers, the certified copy shows the occurrence still due.
    let due = owner.scheduled_tasks().now_ms();
    add_routines(owner, &[routine("retry", &thread, Some(due))]).await;
    refuse_copies(receiver, true);
    let (sealed, claimed, released) = claim_due(owner, &thread, due).await;
    let error = sealed.expect_err("the receiver refused the copy");
    assert_eq!(claimed, ["retry"]);
    assert_eq!(released, [error]);
    let retry = owner.scheduled_tasks().get_task("retry").unwrap().unwrap();
    assert_eq!(retry.next_run_at_ms, Some(due));
    assert_eq!(retry.last_run_status, LastRunStatus::Failed);
    refuse_copies(receiver, false);
    assert_eq!(
        copied_routines(owner, receiver).await.get("retry"),
        Some(&Some(due))
    );
    let (sealed, claimed, _) = claim_due(owner, &thread, due).await;
    assert_eq!(sealed, Ok(()));
    assert_eq!(claimed, ["retry"]);
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

/// A bot write next to a timer claim's copy is admitted at once and supersedes the claim. The
/// occurrence is due again, in the next certified copy too, and then fires once.
#[tokio::test]
async fn auto_hub_timer_claim_admits_bot_writes_and_is_released_once() {
    let (_dirs, hosts) = solo_hosts(&["first", "second"]).await;
    let (_locks, _) = join_learners(&hosts).await;
    let _peers = connect_learner(&hosts);
    let (owner, receiver) = (&hosts["first"], &hosts["second"]);
    clean(owner).await;
    let thread = main_of(owner).unwrap().session_thread_id;
    let due = owner.scheduled_tasks().now_ms();
    add_routines(owner, &[routine("plain", &thread, Some(due))]).await;
    let (sealed, claimed, released) =
        write_during_copy(owner, &[receiver], claim_due(owner, &thread, due)).await;
    let error = sealed.expect_err("the write superseded the claim's copy");
    assert_eq!(claimed, ["plain"]);
    assert_eq!(released, [error]);
    let plain = owner.scheduled_tasks().get_task("plain").unwrap().unwrap();
    assert_eq!(plain.next_run_at_ms, Some(due));
    assert_eq!(
        copied_routines(owner, receiver).await.get("plain"),
        Some(&Some(due))
    );
    let (sealed, claimed, released) = claim_due(owner, &thread, due).await;
    assert_eq!(sealed, Ok(()));
    assert_eq!(claimed, ["plain"]);
    assert!(released.is_empty(), "{released:?}");
    let (sealed, claimed, _) = claim_due(owner, &thread, due).await;
    assert_eq!(sealed, Ok(()));
    assert!(claimed.is_empty(), "the occurrence was claimed twice");
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}

#[tokio::test]
async fn a_hub_move_carries_portable_routines_and_leaves_local_only_ones_behind() {
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let first = &open_host_as(a.path(), Some(true), Some("first")).await;
    let second = &open_host_as(b.path(), Some(true), Some("second")).await;
    let start = async |host: &Host, dir: &Path, name: &str| {
        let cp =
            ControlPlaneHandle::start(ControlPlaneConfig::from_env(dir.to_owned(), name.into()))
                .await
                .unwrap();
        assert!(host.control_plane_slot().set(cp.clone()).is_ok());
        eventually("local Home", || {
            cp.fleet_home_device_id().as_deref() == Some(name)
        })
        .await;
        eventually("solo Hub lease", || {
            crate::bot::pool_brain::held(host).is_some()
        })
        .await;
        cp
    };
    talk_to_main(first, "Older local plan").await;
    let first_cp = start(first, a.path(), "first").await;
    // The fixture's link expects the more active desktop to bring a two-bot roster.
    let member = create_member(second, "Planner").await;
    talk_to_main(second, "Current plan").await;
    talk_to(second, &member, "Latest activity").await;
    let second_cp = start(second, b.path(), "second").await;
    let thread = main_of(second).unwrap().session_thread_id;
    let later = second.scheduled_tasks().now_ms() + HOUR;
    add_routines(
        second,
        &[
            routine("plain", &thread, Some(later)),
            gated(routine("gate-on", &thread, Some(later)), true),
            gated(routine("gate-off", &thread, None), false),
            webhook(routine("hook", &thread, None)),
        ],
    )
    .await;

    // The more active solo seals itself for adoption, then hands the Hub to the other desktop.
    let _mesh = link(first, second).await;
    move_home(first, second).await;

    eventually("installed roster is available", || {
        first.roster_main().is_some()
    })
    .await;
    let moved = first.roster_main().unwrap();
    assert_ne!(moved.session_thread_id, thread);
    let titles: BTreeSet<String> = first
        .scheduled_tasks()
        .list_tasks(None)
        .unwrap()
        .into_iter()
        .filter(|t| t.bound_thread_id.as_deref() == Some(moved.session_thread_id.as_str()))
        .map(|t| t.title)
        .collect();
    assert_eq!(titles, BTreeSet::from(["plain".to_owned()]));
    // The local-only routines stay on the desktop that holds their script or credentials.
    for id in ["gate-on", "gate-off", "hook"] {
        let task = second.scheduled_tasks().get_task(id).unwrap().unwrap();
        assert!(task.gate_script.is_some() || task.webhook_token.is_some());
        assert!(first.scheduled_tasks().get_task(id).unwrap().is_none());
    }
    first.shutdown().await;
    second.shutdown().await;
    first_cp.shutdown().await;
    second_cp.shutdown().await;
}
