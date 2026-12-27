//! `thread.unwatch`: a launcher stops the completion wakes of a thread it launched, here or on
//! another machine. A completed run end then wakes it no more (as `notifyOnCompletion: false`);
//! failed runs, questions and failed preparations still do. Only the launcher may unwatch.

use super::*;
use crate::HostMcp as _;
use crate::api::Caller;
use crate::api::ErrorCode;
use crate::api::OriginReportStatus;
use crate::api::ReportDeliveryMode;
use crate::api::SurfaceResult;
use crate::api::ThreadLive;
use crate::api::{McpHost, ThreadUnwatchArgs};
use crate::core::Host;
use crate::core::actor::Msg;
use crate::core::bot_work_kind_tests::{make_host, selection};
use crate::core::commands::NewThread;
use crate::core::commands::{create_thread, engine_config};
use crate::util::now_rfc3339;
use crate::ws::peer::MESH_CAP_REMOTE_DISPATCH;
use crate::ws::peer::Peer;
use async_trait::async_trait;
use goat2_contracts::InputSource;
use goat2_contracts::LogEvent;
use goat2_contracts::RunId;
use goat2_contracts::RunOutcome;
use goat2_contracts::RuntimeMode;
use goat2_contracts::ThreadId;
use goat2_contracts::ThreadKind;
use goat2_contracts::{ItemId, ParentRef, RunFinished, RunStarted};
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;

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
                wake_policy: Default::default(),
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
    host.runtime_table().lock().unwrap().insert(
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
    host.store()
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
    host.mesh_state()
        .remote_dispatch()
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
    let launched = ok(host.mcp().thread_launch(&launcher, args).await);
    let worker = ThreadId::new(launched["threadId"].as_str().unwrap());
    assert!(host.completion_wake_covered(&launcher.thread_id, &worker, None));
    assert!(
        completion_gate::thread_busy(&host, &launcher.thread_id),
        "the launcher waits on the launch's result"
    );

    // Another thread cannot stop the launcher's wakes, and an unknown thread is not found.
    assert_eq!(
        refusal(
            host.mcp()
                .thread_unwatch(&stranger, unwatch(&worker, None))
                .await
        ),
        (ErrorCode::PermissionDenied, "not_authorized".to_owned())
    );
    assert!(host.completion_wake_covered(&launcher.thread_id, &worker, None));
    assert_eq!(
        refusal(
            host.mcp()
                .thread_unwatch(&launcher, unwatch(&ThreadId::new("thr_nobody"), None))
                .await
        ),
        (ErrorCode::NotFound, "thread_not_found".to_owned())
    );

    // The launcher unwatches; a second unwatch is a no-op.
    let first = ok(host
        .mcp()
        .thread_unwatch(&launcher, unwatch(&worker, None))
        .await);
    assert_eq!(first["threadId"], worker.as_str());
    assert_eq!(first["removed"], true);
    let again = ok(host
        .mcp()
        .thread_unwatch(&launcher, unwatch(&worker, None))
        .await);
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
            host.mcp()
                .thread_unwatch(&parent, unwatch(&child.thread_id, None))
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
    let mut state = host.mesh_state().remote_dispatch().state.lock().unwrap();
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
    host.mesh_state()
        .remote_dispatch()
        .persist_locked(&state.persisted);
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
        true,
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
        host.mesh_state()
            .remote_dispatch()
            .await_result(&host, corr, &launcher.thread_id, None);
    }

    // Only the launcher may unwatch it; the host names the machine by name or node id.
    assert_eq!(
        refusal(
            host.mcp()
                .thread_unwatch(&stranger, unwatch(&remote, Some(PEER_NAME)))
                .await
        ),
        (ErrorCode::PermissionDenied, "not_authorized".to_owned())
    );
    assert!(host.completion_wake_covered(&launcher.thread_id, &remote, Some(PEER)));
    let first = ok(host
        .mcp()
        .thread_unwatch(&launcher, unwatch(&remote, Some(PEER_NAME)))
        .await);
    assert_eq!(first["threadId"], remote.as_str());
    assert_eq!(first["host"], PEER_NAME);
    assert_eq!(first["removed"], true);
    let again = ok(host
        .mcp()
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

// ---- Round 2: the caller fence, one state write, wakes in flight, and the unwatched marks.

/// A thread launched here by a fresh launcher that waits on its result.
async fn launched(host: &Host, dir: &Path, name: &str) -> (Caller, ThreadId, String) {
    let launcher = caller_thread(host, dir, name, None);
    let mut args = crate::core::bot_work_kind_tests::launch("Worker", dir, None);
    args.message = None;
    args.notify_on_completion = Some(true);
    let launched = ok(host.mcp().thread_launch(&launcher, args).await);
    let worker = ThreadId::new(launched["threadId"].as_str().unwrap());
    let correlation = local_binding(host, &worker).correlation_id;
    (launcher, worker, correlation)
}

fn settled(service: &RemoteDispatchService, correlation: &str) -> bool {
    service
        .state
        .lock()
        .unwrap()
        .persisted
        .awaited_results
        .get(correlation)
        .is_some_and(|a| a.settled_seq.is_some())
}

/// What a host restarting now would load from `host`'s data folder.
fn reloaded(dir: &Path) -> Arc<RemoteDispatchService> {
    RemoteDispatchService::open(Some(dir), None)
}

async fn reached(reached: oneshot::Receiver<()>) {
    tokio::time::timeout(Duration::from_secs(30), reached)
        .await
        .expect("pause point not reached")
        .expect("pause point dropped");
}

/// P1-1: the caller's run cannot end between the fence check and the write. A run that ends at
/// that boundary (the actor ends it under the caller's fence lock) either waits for the unwatch,
/// or the unwatch refuses and writes nothing.
#[tokio::test]
async fn a_run_ending_at_the_unwatch_write_never_leaves_a_stale_write() {
    let (host, dir) = make_host().await;
    let (launcher, worker, _) = launched(&host, dir.path(), "thr_unwatch_fence").await;
    let (at_commit, release) = host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("unwatch-commit:{worker}"));
    let call = {
        let (host, launcher, worker) = (host.clone(), launcher.clone(), worker.clone());
        tokio::spawn(async move {
            host.mcp()
                .thread_unwatch(&launcher, unwatch(&worker, None))
                .await
        })
    };
    reached(at_commit).await;
    // End the caller's run now if its fence is free, as the actor does.
    let ended = match host.fence_lock(&launcher.thread_id).try_lock_owned() {
        Ok(_fence) => {
            host.runtime_table()
                .lock()
                .unwrap()
                .get_mut(&launcher.thread_id)
                .unwrap()
                .active_run = Some(RunId::new("run-next"));
            true
        }
        Err(_) => false,
    };
    release.send(()).unwrap();
    let answer = call.await.unwrap();
    if ended {
        assert_eq!(
            refusal(answer),
            (ErrorCode::FailedPrecondition, "no_active_run".to_owned()),
            "the run ended before the write"
        );
        assert!(local_binding(&host, &worker).notify_on_completion);
    } else {
        assert_eq!(ok(answer)["removed"], true);
        assert!(!local_binding(&host, &worker).notify_on_completion);
    }
    host.shutdown().await;
}

/// P1-2, local: the unwatch and the end of the launcher's wait reach the disk together, so a
/// restart at any point never finds an unwatched launch its launcher still waits on.
#[tokio::test]
async fn a_restart_right_after_a_local_unwatch_finds_the_wait_settled() {
    let (host, dir) = make_host().await;
    let (launcher, worker, correlation) = launched(&host, dir.path(), "thr_unwatch_saved").await;
    let (saved, release) = host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("unwatch-saved:{worker}"));
    let call = {
        let (host, launcher, worker) = (host.clone(), launcher.clone(), worker.clone());
        tokio::spawn(async move {
            host.mcp()
                .thread_unwatch(&launcher, unwatch(&worker, None))
                .await
        })
    };
    reached(saved).await;
    let restarted = reloaded(dir.path());
    let unwatched = !restarted.state.lock().unwrap().persisted.local_launches[worker.as_str()]
        .notify_on_completion;
    assert!(unwatched, "the unwatch is saved");
    assert!(
        settled(&restarted, &correlation),
        "a restart here would keep the launcher waiting on a launch it unwatched"
    );
    release.send(()).unwrap();
    assert_eq!(ok(call.await.unwrap())["removed"], true);
    host.shutdown().await;
}

/// P1-2, remote: the same for a thread launched on another machine.
#[tokio::test]
async fn a_restart_right_after_a_remote_unwatch_finds_the_wait_settled() {
    let (host, dir) = make_host().await;
    let launcher = caller_thread(&host, dir.path(), "thr_unwatch_rsaved", None);
    let remote = ThreadId::new("thr_remote_saved");
    let correlation = "corr-unwatch-saved";
    dispatch(&host, &launcher.thread_id, correlation, &remote);
    host.mesh_state()
        .remote_dispatch()
        .await_result(&host, correlation, &launcher.thread_id, None);
    let (saved, release) = host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("unwatch-saved:{remote}"));
    let call = {
        let (host, launcher, remote) = (host.clone(), launcher.clone(), remote.clone());
        tokio::spawn(async move {
            host.mcp()
                .thread_unwatch(&launcher, unwatch(&remote, Some(PEER_NAME)))
                .await
        })
    };
    reached(saved).await;
    let restarted = reloaded(dir.path());
    assert!(
        restarted
            .state
            .lock()
            .unwrap()
            .persisted
            .unwatched_dispatches
            .contains(correlation),
        "the unwatch is saved"
    );
    assert!(
        settled(&restarted, correlation),
        "a restart here would keep the launcher waiting on a launch it unwatched"
    );
    release.send(()).unwrap();
    assert_eq!(ok(call.await.unwrap())["removed"], true);
    host.shutdown().await;
}

/// P1-2: a repeat unwatch ends a wait an earlier one left behind (a state saved by a host that
/// stopped between its writes), here and for another machine.
#[tokio::test]
async fn a_repeat_unwatch_settles_a_wait_left_behind() {
    let (host, dir) = make_host().await;
    let (launcher, worker, correlation) = launched(&host, dir.path(), "thr_unwatch_left").await;
    let remote = ThreadId::new("thr_remote_left");
    let remote_correlation = "corr-unwatch-left";
    dispatch(&host, &launcher.thread_id, remote_correlation, &remote);
    host.mesh_state().remote_dispatch().await_result(
        &host,
        remote_correlation,
        &launcher.thread_id,
        None,
    );
    {
        let mut state = host.mesh_state().remote_dispatch().state.lock().unwrap();
        let persisted = &mut state.persisted;
        persisted
            .local_launches
            .get_mut(worker.as_str())
            .unwrap()
            .notify_on_completion = false;
        persisted
            .dispatched
            .get_mut(remote_correlation)
            .unwrap()
            .notify_on_completion = false;
        persisted
            .unwatched_dispatches
            .insert(remote_correlation.to_owned());
        host.mesh_state()
            .remote_dispatch()
            .persist_locked(persisted);
    }
    assert!(completion_gate::thread_busy(&host, &launcher.thread_id));

    let local = ok(host
        .mcp()
        .thread_unwatch(&launcher, unwatch(&worker, None))
        .await);
    assert_eq!(local["removed"], false);
    assert!(settled(host.mesh_state().remote_dispatch(), &correlation));
    let remote_answer = ok(host
        .mcp()
        .thread_unwatch(&launcher, unwatch(&remote, Some(PEER_NAME)))
        .await);
    assert_eq!(remote_answer["removed"], false);
    assert!(settled(
        host.mesh_state().remote_dispatch(),
        remote_correlation
    ));
    assert!(!completion_gate::thread_busy(&host, &launcher.thread_id));
    host.shutdown().await;
}

/// P1-3, local: a completed run end already past the watcher's check when the launcher unwatches
/// is not delivered.
#[tokio::test]
async fn a_local_completed_wake_in_flight_when_unwatch_succeeds_is_not_delivered() {
    let (host, dir) = make_host().await;
    let (launcher, worker, correlation) = launched(&host, dir.path(), "thr_unwatch_flight").await;
    let (admitting, release) = host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("local-complete-admit:{correlation}"));
    let prefix = format!("local-complete:{correlation}:");
    let (mut live, _) = host.watch(&launcher.thread_id);
    run_ending(&host, &worker, "run-flight-done", RunOutcome::Completed);
    reached(admitting).await;
    assert_eq!(
        ok(host
            .mcp()
            .thread_unwatch(&launcher, unwatch(&worker, None))
            .await)["removed"],
        true
    );
    release.send(()).unwrap();
    // Run ends are decided in order: once the failure's wake is in, the completed one was decided.
    run_ending(&host, &worker, "run-flight-failed", RunOutcome::Failed);
    first_wake(&host, &mut live, &launcher.thread_id, &prefix).await;
    assert_eq!(
        wakes(&host, &launcher.thread_id, &prefix),
        vec![format!("{prefix}run-flight-failed")]
    );
    host.shutdown().await;
}

/// P1-3, remote: a completed run end report already past its check when the launcher unwatches
/// is not delivered.
#[tokio::test]
async fn a_remote_completed_report_in_flight_when_unwatch_succeeds_is_not_delivered() {
    let (host, dir) = make_host().await;
    let launcher = caller_thread(&host, dir.path(), "thr_unwatch_rflight", None);
    let remote = ThreadId::new("thr_remote_flight");
    let correlation = "corr-unwatch-flight";
    dispatch(&host, &launcher.thread_id, correlation, &remote);
    let (admitting, release) = host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("origin-report-admit:{correlation}"));
    let report = {
        let (host, remote) = (host.clone(), remote.clone());
        tokio::spawn(async move {
            run_end_report(
                &host,
                correlation,
                &remote,
                "run-f1",
                OriginReportStatus::Completed,
            )
            .await
        })
    };
    reached(admitting).await;
    assert_eq!(
        ok(host
            .mcp()
            .thread_unwatch(&launcher, unwatch(&remote, Some(PEER_NAME)))
            .await)["removed"],
        true
    );
    release.send(()).unwrap();
    let answer = report.await.unwrap();
    assert_eq!(answer["delivered"], false);
    assert_eq!(answer["suppressed"], true);
    assert!(wakes(&host, &launcher.thread_id, "remote-complete:").is_empty());
    host.shutdown().await;
}

/// P2: an unwatched mark lives only as long as its dispatch in the ledger; a mark whose dispatch
/// is gone is dropped when the state is loaded.
#[tokio::test]
async fn an_unwatched_mark_does_not_outlive_its_dispatch() {
    let (host, dir) = make_host().await;
    let launcher = caller_thread(&host, dir.path(), "thr_unwatch_prune", None);
    let remote = ThreadId::new("thr_remote_prune");
    let correlation = "corr-unwatch-prune";
    dispatch(&host, &launcher.thread_id, correlation, &remote);
    ok(host
        .mcp()
        .thread_unwatch(&launcher, unwatch(&remote, Some(PEER_NAME)))
        .await);
    {
        // The ledger drops the dispatch (as a refused or renamed launch does).
        let mut state = host.mesh_state().remote_dispatch().state.lock().unwrap();
        state.persisted.dispatched.remove(correlation);
        host.mesh_state()
            .remote_dispatch()
            .persist_locked(&state.persisted);
    }
    let restarted = reloaded(dir.path());
    assert!(
        !restarted
            .state
            .lock()
            .unwrap()
            .persisted
            .unwatched_dispatches
            .contains(correlation)
    );
    host.shutdown().await;
}

// ---- Round 3: a lost-response launch retry after unwatch, and a launcher actor that is held.

/// A peer that starts one thread for a keyed launch and answers a retry of it with the first
/// launch's correlation (an idempotent replay), as GOAT 2 on another machine does.
#[derive(Default)]
struct ReplayPeer {
    correlations: Arc<Mutex<Vec<String>>>,
}

const REPLAYED: &str = "thr_remote_replayed";

#[async_trait]
impl PeerDialer for ReplayPeer {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        use futures_util::{SinkExt as _, StreamExt as _};
        let (client, server) = tokio::io::duplex(1 << 16);
        let correlations = self.correlations.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = goat2_contracts::HostFrame::MeshHello {
                hello: goat2_contracts::MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![MESH_CAP_REMOTE_DISPATCH.to_owned()],
                    host_version: "test".into(),
                },
                machine: goat2_contracts::MachineRef {
                    node_id: PEER.into(),
                    name: PEER_NAME.into(),
                },
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let request: PeerRpcRequest = serde_json::from_str(&text).unwrap();
                let PeerRpcBody::LaunchThread { correlation_id, .. } = request.body else {
                    panic!("unexpected peer call");
                };
                let original = {
                    let mut seen = correlations.lock().unwrap();
                    seen.push(correlation_id.clone());
                    seen[0].clone()
                };
                let answer = PeerRpcResponse::ok(
                    request.req_id,
                    json!({
                        "threadId": REPLAYED,
                        "deduplicated": original != correlation_id,
                        "report": { "correlationId": original },
                    }),
                );
                let _ = ws
                    .send(Message::Text(
                        serde_json::to_string(&answer).unwrap().into(),
                    ))
                    .await;
            }
        });
        Ok(OpenedPeerStream {
            stream: crate::ws::peer::peer_io(Vec::new(), client),
            peer_node_id: PEER.into(),
            peer_name: PEER_NAME.into(),
            expect_device: Some(PEER.into()),
        })
    }
}

fn waits(host: &Host) -> HashMap<String, Option<u64>> {
    host.mesh_state()
        .remote_dispatch()
        .state
        .lock()
        .unwrap()
        .persisted
        .awaited_results
        .iter()
        .map(|(correlation, wait)| (correlation.clone(), wait.settled_seq))
        .collect()
}

/// Launches on the replaying peer, unwatches when asked, then retries the keyed launch after its
/// first answer was lost before the receipt was final. The peer answers the retry with the first
/// correlation.
async fn launch_unwatch_and_retry(unwatched: bool) -> (Host, tempfile::TempDir, Caller, String) {
    let (host, dir) = make_host().await;
    let launcher = caller_thread(&host, dir.path(), "thr_unwatch_retry", None);
    let peer = ReplayPeer::default();
    let correlations = peer.correlations.clone();
    host.set_peer_dialer(Arc::new(peer));
    let mut args = crate::core::bot_work_kind_tests::launch("Remote", dir.path(), None);
    args.host = Some(PEER_NAME.into());
    args.notify_on_completion = Some(true);
    args.client_request_id = Some("k-retry".into());
    let first = ok(host.mcp().thread_launch(&launcher, args.clone()).await);
    assert_eq!(first["threadId"], REPLAYED);
    let original = correlations.lock().unwrap()[0].clone();
    if unwatched {
        let answer = ok(host
            .mcp()
            .thread_unwatch(
                &launcher,
                unwatch(&ThreadId::new(REPLAYED), Some(PEER_NAME)),
            )
            .await);
        assert_eq!(answer["removed"], true);
    }
    {
        // The first answer was lost before its receipt was final.
        let mut state = host.mesh_state().remote_dispatch().state.lock().unwrap();
        state
            .persisted
            .launch_receipts
            .get_mut(&format!("sent:{}:k-retry", launcher.thread_id))
            .expect("receipt")
            .response = json!({ "pending": true });
    }
    let retry = ok(host.mcp().thread_launch(&launcher, args).await);
    assert_eq!(retry["threadId"], REPLAYED);
    let seen = correlations.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "the retry reached the peer");
    assert_ne!(seen[1], original, "under a correlation of its own");
    (host, dir, launcher, original)
}

/// P1 (round 3): a retry the peer answers with the first launch's correlation does not bring
/// back the wait an unwatch ended, and its completed run end still wakes nothing.
#[tokio::test]
async fn a_lost_response_retry_of_an_unwatched_remote_launch_brings_no_wait_back() {
    let (host, _dir, launcher, original) = launch_unwatch_and_retry(true).await;
    let waits = waits(&host);
    assert!(
        waits.values().all(Option::is_some),
        "no unsettled wait remains: {waits:?}"
    );
    assert!(!completion_gate::thread_busy(&host, &launcher.thread_id));
    let done = run_end_report(
        &host,
        &original,
        &ThreadId::new(REPLAYED),
        "run-replayed",
        OriginReportStatus::Completed,
    )
    .await;
    assert_eq!(done["suppressed"], true);
    assert!(wakes(&host, &launcher.thread_id, "remote-complete:").is_empty());
    host.shutdown().await;
}

/// The control: a retry of a launch its launcher still watches keeps the launcher waiting on it.
#[tokio::test]
async fn a_lost_response_retry_of_a_watched_remote_launch_keeps_its_wait() {
    let (host, _dir, launcher, original) = launch_unwatch_and_retry(false).await;
    assert_eq!(waits(&host).get(&original), Some(&None));
    assert!(completion_gate::thread_busy(&host, &launcher.thread_id));
    host.shutdown().await;
}

type ActorHold = Arc<Mutex<Option<(ThreadId, oneshot::Sender<RunId>, oneshot::Receiver<()>)>>>;

/// A host whose actors wait, right before their engine start, for the hold set in the returned
/// slot (one thread, once): the hook signals the run and waits for the release.
async fn host_with_actor_hold() -> (Host, tempfile::TempDir, ActorHold) {
    let hold: ActorHold = Arc::new(Mutex::new(None));
    let slot = hold.clone();
    let hook: crate::core::StartDispatchHook = Arc::new(move |thread: &ThreadId, run: &RunId| {
        let held = {
            let mut slot = slot.lock().unwrap();
            if slot.as_ref().is_some_and(|(held, ..)| held == thread) {
                slot.take()
            } else {
                None
            }
        };
        let run = run.clone();
        Box::pin(async move {
            if let Some((_, reached, release)) = held {
                let _ = reached.send(run);
                let _ = release.await;
            }
        })
    });
    let (host, dir, _engine) = crate::core::bot_work_kind_tests::make_host_with(
        |opts| opts.before_start_dispatch_hook = Some(hook),
        crate::engine::fake::FakeScript {
            auto_finish: false,
            reports_turn_started: false,
            ..Default::default()
        },
    )
    .await;
    (host, dir, hold)
}

/// Starts a run on `thread` and holds its actor right before the engine start: the launcher's
/// agent is in its run, and its actor answers nothing until the returned sender is used.
async fn hold_in_a_run(
    host: &Host,
    hold: &ActorHold,
    thread: &ThreadId,
) -> (Caller, oneshot::Sender<()>) {
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    *hold.lock().unwrap() = Some((thread.clone(), reached_tx, release_rx));
    let input = crate::core::actor::NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::User,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        text: "work".into(),
        attachments: Vec::new(),
        mode: None,
        client_request_id: format!("held-start:{thread}"),
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    crate::core::commands::ask(host, thread, |tx| Msg::Input(input, tx))
        .await
        .unwrap();
    let run = tokio::time::timeout(Duration::from_secs(30), reached_rx)
        .await
        .expect("the run never reached its engine start")
        .unwrap();
    let process_generation = host.runtime_of(thread).unwrap().process_generation;
    (
        Caller {
            thread_id: thread.clone(),
            run_id: run,
            process_generation,
            kind: ThreadKind::User,
        },
        release_tx,
    )
}

/// #7242: a report on its way when its thread is detached no longer reaches the old launcher.
#[tokio::test]
async fn a_local_report_in_flight_when_its_thread_is_detached_wakes_nobody() {
    let (host, dir) = make_host().await;
    let (caller, worker, correlation) = launched(&host, dir.path(), "detach-report").await;
    let run = RunId::new("run-reporting");
    host.runtime_update(&worker, |rt| rt.active_run = Some(run.clone()));
    let me = Caller {
        thread_id: worker.clone(),
        run_id: run,
        process_generation: host.runtime_of(&worker).unwrap().process_generation,
        kind: ThreadKind::User,
    };
    let (reporting, release) = host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("local-report-admit:{correlation}"));
    let report = {
        let host = host.clone();
        tokio::spawn(async move {
            let args = serde_json::from_value(json!({"status": "failed", "summary": "late"}));
            host.mcp().origin_report(&me, args.unwrap()).await
        })
    };
    reached(reporting).await;
    let card = host.detach_thread(&worker, None).await.unwrap();
    assert!(card.launched_by.is_none(), "{card:?}");
    release.send(()).unwrap();
    let (_, reason) = refusal(report.await.unwrap());
    assert_eq!(reason, "thread_not_found");
    let prefix = format!("local-report:{correlation}:");
    assert!(wakes(&host, &caller.thread_id, &prefix).is_empty());
    host.shutdown().await;
}

fn plain_thread(host: &Host, dir: &Path, name: &str) -> ThreadId {
    create_thread(
        host,
        Some(ThreadId::new(name)),
        NewThread {
            kind: ThreadKind::User,
            title: name.into(),
            bot_id: None,
            parent: None,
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
    .unwrap()
    .id
}

/// Unwatch answers within the bound only if it does not wait for the held actor.
async fn unwatch_while_held(
    host: &Host,
    caller: &Caller,
    target: &ThreadId,
    on: Option<&str>,
) -> Value {
    let answer = tokio::time::timeout(
        Duration::from_secs(30),
        host.mcp().thread_unwatch(caller, unwatch(target, on)),
    )
    .await
    .expect("unwatch waited for the launcher's held actor");
    ok(answer)
}

/// P2 (round 3), local: a completed wake waiting for the launcher's held actor does not hold up
/// the launcher's unwatch. The wake was admitted before the unwatch, so it reaches the launcher
/// once the actor goes on; a completed run end after the unwatch does not.
#[tokio::test]
async fn a_held_launcher_actor_does_not_hold_up_a_local_unwatch() {
    let (host, dir, hold) = host_with_actor_hold().await;
    let launcher = plain_thread(&host, dir.path(), "thr_unwatch_held");
    let worker = plain_thread(&host, dir.path(), "thr_unwatch_held_worker");
    let correlation = "corr-unwatch-held";
    {
        let mut state = host.mesh_state().remote_dispatch().state.lock().unwrap();
        state.persisted.local_launches.insert(
            worker.to_string(),
            LocalLaunchBinding {
                thread_id: worker.clone(),
                launcher_thread_id: launcher.clone(),
                correlation_id: correlation.into(),
                notify_on_completion: true,
                report_delivery: ReportDeliveryMode::Wake,
                next_report_seq: 0,
                report_receipts: HashMap::new(),
                created_at: now_rfc3339(),
                completion_seq: None,
            },
        );
    }
    host.mesh_state()
        .remote_dispatch()
        .await_result(&host, correlation, &launcher, Some(&worker));
    spawn_local_completion_watcher(
        host.clone(),
        worker.clone(),
        launcher.clone(),
        correlation.into(),
        true,
        None,
    );
    let (caller, release_actor) = hold_in_a_run(&host, &hold, &launcher).await;

    let (enqueueing, release_wake) = host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("local-complete-enqueue:{correlation}"));
    run_ending(&host, &worker, "run-held-done", RunOutcome::Completed);
    reached(enqueueing).await;
    release_wake.send(()).unwrap();
    assert_eq!(
        unwatch_while_held(&host, &caller, &worker, None).await["removed"],
        true
    );

    release_actor.send(()).unwrap();
    let prefix = format!("local-complete:{correlation}:");
    let (mut live, _) = host.watch(&launcher);
    run_ending(&host, &worker, "run-held-after", RunOutcome::Completed);
    run_ending(&host, &worker, "run-held-failed", RunOutcome::Failed);
    let failed = format!("{prefix}run-held-failed");
    tokio::time::timeout(Duration::from_secs(30), async {
        while !wakes(&host, &launcher, &prefix).contains(&failed) {
            let _ = live.recv().await;
        }
    })
    .await
    .expect("the failure's wake never arrived");
    assert_eq!(
        wakes(&host, &launcher, &prefix),
        vec![format!("{prefix}run-held-done"), failed]
    );
    host.shutdown().await;
}

/// P2 (round 3), remote: the same for a completed run end reported by another machine.
#[tokio::test]
async fn a_held_launcher_actor_does_not_hold_up_a_remote_unwatch() {
    let (host, dir, hold) = host_with_actor_hold().await;
    let launcher = plain_thread(&host, dir.path(), "thr_unwatch_rheld");
    let remote = ThreadId::new("thr_remote_held");
    let correlation = "corr-unwatch-rheld";
    dispatch(&host, &launcher, correlation, &remote);
    let (caller, release_actor) = hold_in_a_run(&host, &hold, &launcher).await;

    let (enqueueing, release_wake) = host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("origin-report-enqueue:{correlation}"));
    let report = {
        let (host, remote) = (host.clone(), remote.clone());
        tokio::spawn(async move {
            run_end_report(
                &host,
                correlation,
                &remote,
                "run-rheld-done",
                OriginReportStatus::Completed,
            )
            .await
        })
    };
    reached(enqueueing).await;
    release_wake.send(()).unwrap();
    assert_eq!(
        unwatch_while_held(&host, &caller, &remote, Some(PEER_NAME)).await["removed"],
        true
    );

    release_actor.send(()).unwrap();
    assert_eq!(
        report.await.unwrap()["delivered"],
        true,
        "admitted before the unwatch"
    );
    let after = run_end_report(
        &host,
        correlation,
        &remote,
        "run-rheld-after",
        OriginReportStatus::Completed,
    )
    .await;
    assert_eq!(after["suppressed"], true);
    assert_eq!(
        wakes(&host, &launcher, "remote-complete:"),
        vec![format!("remote-complete:{correlation}:run-rheld-done")]
    );
    host.shutdown().await;
}
