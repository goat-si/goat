//! `thread.unwatch`: a launcher stops the completion wakes of a thread it launched, here or on
//! another machine. A completed run end then wakes it no more (as `notifyOnCompletion: false`);
//! failed runs, questions and failed preparations still do. Only the launcher may unwatch.

use super::*;
use crate::api::{McpHost, ThreadUnwatchArgs};
use crate::core::bot_work_kind_tests::{make_host, selection};
use crate::core::commands::{create_thread, engine_config};
use goat2_contracts::{ItemId, ParentRef, RunFinished, RunStarted};
use tokio::sync::broadcast;

const PEER: &str = "cccccccccccccccccccccccccc";
const PEER_NAME: &str = "box-b";

/// A thread on this host with a live run, as a calling agent has.
fn caller_thread(host: &Host, dir: &Path, name: &str, parent: Option<&ThreadId>) -> Caller {
    let card = create_thread(
        host,
        Some(ThreadId::new(name)),
        NewThread {
            kind: ThreadKind::User,
            title: name.into(),
            bot_id: None,
            parent: parent.map(|p| ParentRef {
                thread_id: p.clone(),
                by_item_id: ItemId::new("item_task"),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &selection(),
                RuntimeMode::FullAccess,
                dir.display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap();
    let run = RunId::new(format!("run-{name}"));
    host.inner.runtime.lock().unwrap().insert(
        card.id.clone(),
        crate::core::Runtime {
            active_run: Some(run.clone()),
            session_alive: true,
            process_generation: 1,
            ..crate::core::Runtime::default()
        },
    );
    Caller {
        thread_id: card.id,
        run_id: run,
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

fn unwatch(thread: &ThreadId, on: Option<&str>) -> ThreadUnwatchArgs {
    ThreadUnwatchArgs {
        thread_id: thread.clone(),
        host: on.map(str::to_owned),
    }
}

fn ok(answer: SurfaceResult) -> Value {
    match answer {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected an answer, got {other:?}"),
    }
}

fn refusal(answer: SurfaceResult) -> (ErrorCode, String) {
    match answer {
        SurfaceResult::Error { error } => (error.code, error.reason),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn run_ending(host: &Host, thread: &ThreadId, run: &str, outcome: RunOutcome) {
    let run_id = RunId::new(run);
    host.append(
        thread,
        vec![LogEvent::RunStarted(RunStarted {
            run_id: run_id.clone(),
            input_ids: Vec::new(),
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
    host.append(
        thread,
        vec![LogEvent::RunFinished(RunFinished {
            run_id,
            outcome,
            stopped_by: None,
            reason: Some(format!("{run} ended")),
            token_usage: None,
            model_unavailable: None,
        })],
    )
    .unwrap();
}

fn wakes(host: &Host, thread: &ThreadId, prefix: &str) -> Vec<String> {
    host.inner
        .store
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) if input.client_request_id.starts_with(prefix) => {
                Some(input.client_request_id)
            }
            _ => None,
        })
        .collect()
}

/// Waits on `live` (subscribed before the run ends were written) until `thread`'s log holds a
/// wake starting with `prefix`. The bound only keeps a broken build from hanging.
async fn first_wake(
    host: &Host,
    live: &mut broadcast::Receiver<ThreadLive>,
    thread: &ThreadId,
    prefix: &str,
) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while wakes(host, thread, prefix).is_empty() {
            match live.recv().await {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => panic!("{thread} closed"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {prefix} wake reached {thread}"));
}

fn local_binding(host: &Host, thread: &ThreadId) -> LocalLaunchBinding {
    host.inner
        .remote_dispatch
        .state
        .lock()
        .unwrap()
        .persisted
        .local_launches[thread.as_str()]
    .clone()
}

#[tokio::test]
async fn unwatch_stops_the_launchers_completed_run_end_wakes_once_and_only_for_the_launcher() {
    let (host, dir) = make_host().await;
    let launcher = caller_thread(&host, dir.path(), "thr_unwatch_launcher", None);
    let stranger = caller_thread(&host, dir.path(), "thr_unwatch_stranger", None);
    let mut args = crate::core::bot_work_kind_tests::launch("Worker", dir.path(), None);
    args.message = None;
    args.notify_on_completion = Some(true);
    let launched = ok(host.thread_launch(&launcher, args).await);
    let worker = ThreadId::new(launched["threadId"].as_str().unwrap());
    assert!(host.completion_wake_covered(&launcher.thread_id, &worker, None));
    assert!(
        completion_gate::thread_busy(&host, &launcher.thread_id),
        "the launcher waits on the launch's result"
    );

    // Another thread cannot stop the launcher's wakes, and an unknown thread is not found.
    assert_eq!(
        refusal(host.thread_unwatch(&stranger, unwatch(&worker, None)).await),
        (ErrorCode::PermissionDenied, "not_authorized".to_owned())
    );
    assert!(host.completion_wake_covered(&launcher.thread_id, &worker, None));
    assert_eq!(
        refusal(
            host.thread_unwatch(&launcher, unwatch(&ThreadId::new("thr_nobody"), None))
                .await
        ),
        (ErrorCode::NotFound, "thread_not_found".to_owned())
    );

    // The launcher unwatches; a second unwatch is a no-op.
    let first = ok(host.thread_unwatch(&launcher, unwatch(&worker, None)).await);
    assert_eq!(first["threadId"], worker.as_str());
    assert_eq!(first["removed"], true);
    let again = ok(host.thread_unwatch(&launcher, unwatch(&worker, None)).await);
    assert_eq!(again["removed"], false);
    assert!(!host.completion_wake_covered(&launcher.thread_id, &worker, None));
    assert!(
        !completion_gate::thread_busy(&host, &launcher.thread_id),
        "an unwatched launch no longer keeps its launcher waiting"
    );
    let binding = local_binding(&host, &worker);
    assert!(!binding.notify_on_completion, "kept for a restart");

    // A completed run end then wakes nothing; a failed one still does. Run ends are decided in
    // order, so once the failure's wake is in, a wake for the completed run would be too.
    let prefix = format!("local-complete:{}:", binding.correlation_id);
    let (mut live, _) = host.watch(&launcher.thread_id);
    run_ending(&host, &worker, "run-unwatch-done", RunOutcome::Completed);
    run_ending(&host, &worker, "run-unwatch-failed", RunOutcome::Failed);
    first_wake(&host, &mut live, &launcher.thread_id, &prefix).await;
    assert_eq!(
        wakes(&host, &launcher.thread_id, &prefix),
        vec![format!("{prefix}run-unwatch-failed")]
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_task_child_reports_to_its_parent_and_cannot_be_unwatched() {
    let (host, dir) = make_host().await;
    let parent = caller_thread(&host, dir.path(), "thr_unwatch_parent", None);
    let child = caller_thread(
        &host,
        dir.path(),
        "thr_unwatch_child",
        Some(&parent.thread_id),
    );
    assert_eq!(
        refusal(
            host.thread_unwatch(&parent, unwatch(&child.thread_id, None))
                .await
        ),
        (
            ErrorCode::FailedPrecondition,
            "child_reports_to_parent".to_owned()
        )
    );
    host.shutdown().await;
}

fn dispatch(host: &Host, origin: &ThreadId, correlation: &str, remote: &ThreadId) {
    let mut state = host.inner.remote_dispatch.state.lock().unwrap();
    state.persisted.dispatched.insert(
        correlation.to_owned(),
        DispatchedThread {
            correlation_id: correlation.to_owned(),
            origin_thread_id: origin.clone(),
            remote_peer_node_id: PEER.into(),
            remote_peer_name: PEER_NAME.into(),
            remote_thread_id: Some(remote.clone()),
            remote_device_id: None,
            work_kind: RemoteWorkKind::Launch,
            notify_on_completion: true,
            report_delivery: ReportDeliveryMode::Wake,
            created_at: now_rfc3339(),
        },
    );
    host.inner.remote_dispatch.persist_locked(&state.persisted);
}

async fn run_end_report(
    host: &Host,
    correlation: &str,
    remote: &ThreadId,
    run: &str,
    status: OriginReportStatus,
) -> Value {
    ok(handle_deliver_origin_report(
        host,
        &Peer {
            node_id: PEER.into(),
            name: PEER_NAME.into(),
        },
        correlation.to_owned(),
        remote.clone(),
        Some(RunId::new(run)),
        None,
        status,
        format!("{run} ended"),
        OriginReportSource::Runtime,
        None,
        AgentFiles::default(),
    )
    .await)
}

#[tokio::test]
async fn unwatch_with_host_stops_a_remote_launchs_completed_run_end_wakes_on_this_machine() {
    let (host, dir) = make_host().await;
    let launcher = caller_thread(&host, dir.path(), "thr_unwatch_origin", None);
    let stranger = caller_thread(&host, dir.path(), "thr_unwatch_other", None);
    // Two threads the launcher started on the other machine; it unwatches only the first.
    let remote = ThreadId::new("thr_remote_worker");
    let correlation = "corr-unwatch-remote";
    let kept = ThreadId::new("thr_remote_kept");
    let kept_correlation = "corr-unwatch-kept";
    for (thread, corr) in [(&remote, correlation), (&kept, kept_correlation)] {
        dispatch(&host, &launcher.thread_id, corr, thread);
        host.inner
            .remote_dispatch
            .await_result(&host, corr, &launcher.thread_id, None);
    }

    // Only the launcher may unwatch it; the host names the machine by name or node id.
    assert_eq!(
        refusal(
            host.thread_unwatch(&stranger, unwatch(&remote, Some(PEER_NAME)))
                .await
        ),
        (ErrorCode::PermissionDenied, "not_authorized".to_owned())
    );
    assert!(host.completion_wake_covered(&launcher.thread_id, &remote, Some(PEER)));
    let first = ok(host
        .thread_unwatch(&launcher, unwatch(&remote, Some(PEER_NAME)))
        .await);
    assert_eq!(first["threadId"], remote.as_str());
    assert_eq!(first["host"], PEER_NAME);
    assert_eq!(first["removed"], true);
    let again = ok(host
        .thread_unwatch(&launcher, unwatch(&remote, Some(PEER)))
        .await);
    assert_eq!(again["removed"], false);
    assert!(!host.completion_wake_covered(&launcher.thread_id, &remote, Some(PEER)));
    assert!(host.completion_wake_covered(&launcher.thread_id, &kept, Some(PEER)));

    // The other machine still sends run ends: the unwatched thread's completed one is dropped
    // here, its failed one still wakes the launcher, and the kept thread's completed one does too.
    let done = run_end_report(
        &host,
        correlation,
        &remote,
        "run-r1",
        OriginReportStatus::Completed,
    )
    .await;
    assert_eq!(done["delivered"], false);
    assert_eq!(done["suppressed"], true);
    let kept_done = run_end_report(
        &host,
        kept_correlation,
        &kept,
        "run-k1",
        OriginReportStatus::Completed,
    )
    .await;
    assert_eq!(kept_done["delivered"], true);
    let failed = run_end_report(
        &host,
        correlation,
        &remote,
        "run-r2",
        OriginReportStatus::Failed,
    )
    .await;
    assert_eq!(failed["delivered"], true);
    assert_eq!(
        wakes(&host, &launcher.thread_id, "remote-complete:"),
        vec![
            format!("remote-complete:{kept_correlation}:run-k1"),
            format!("remote-complete:{correlation}:run-r2"),
        ]
    );
    host.shutdown().await;
}
