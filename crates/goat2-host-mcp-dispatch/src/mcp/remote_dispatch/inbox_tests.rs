//! B-14: `reportDelivery: "inbox"` on `thread.launch`. The launched thread's reports and completed
//! run ends go to the launcher's board (its durable inbox, read with `board.read`) and never wake
//! it; GOAT-observed failures still wake it (Defect C of #4182). Local and remote launches.

use super::*;
use crate::HostMcp as _;
use crate::api::{
    Caller, McpHost, OriginReportArgs, OriginReportStatus, ReportDeliveryMode, SurfaceResult,
    ThreadLive,
};
use crate::core::Host;
use crate::core::bot_work_kind_tests::{make_host, selection};
use crate::core::commands::{NewThread, create_thread, engine_config};
use crate::util::now_rfc3339;
use crate::ws::peer::Peer;
use goat2_contracts::{
    BoardEvent, BoardId, BoardReadInput, LogEvent, RunFinished, RunId, RunOutcome, RunStarted,
    RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host_ports::board::{BoardCaller, BoardService as _};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;
use tokio::sync::broadcast;

const PEER: &str = "dddddddddddddddddddddddddd";

fn caller(host: &Host, dir: &Path, name: &str) -> Caller {
    let card = create_thread(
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
    .unwrap();
    active(host, &card.id)
}

fn active(host: &Host, thread: &ThreadId) -> Caller {
    let run = RunId::new(format!("run-{thread}"));
    host.runtime_table().lock().unwrap().insert(
        thread.clone(),
        crate::core::Runtime {
            active_run: Some(run.clone()),
            session_alive: true,
            process_generation: 1,
            ..crate::core::Runtime::default()
        },
    );
    Caller {
        thread_id: thread.clone(),
        run_id: run,
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

fn ok(answer: SurfaceResult) -> Value {
    match answer {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected an answer, got {other:?}"),
    }
}

fn run_ending(host: &Host, thread: &ThreadId, run: &str, outcome: RunOutcome) {
    let run_id = RunId::new(run);
    let started = LogEvent::RunStarted(RunStarted {
        run_id: run_id.clone(),
        input_ids: Vec::new(),
        generation: 1,
        engine_ref: None,
    });
    host.append(thread, vec![started]).unwrap();
    let finished = LogEvent::RunFinished(RunFinished {
        run_id,
        outcome,
        stopped_by: None,
        reason: Some(format!("{run} ended")),
        token_usage: None,
        model_unavailable: None,
    });
    host.append(thread, vec![finished]).unwrap();
}

/// The client request ids of the inputs in `thread`'s log that start with `prefix`.
fn inputs(host: &Host, thread: &ThreadId, prefix: &str) -> Vec<String> {
    (host.store().read_after(thread, 0).unwrap().into_iter())
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(i) if i.client_request_id.starts_with(prefix) => {
                Some(i.client_request_id)
            }
            _ => None,
        })
        .collect()
}

async fn board(host: &Host, owner: &ThreadId) -> Vec<BoardEvent> {
    let input = BoardReadInput {
        tail: None,
        seqs: Vec::new(),
        channel: None,
        compact: false,
        board_id: BoardId::for_owner(owner),
        after_seq: None,
        epoch: None,
        limit: None,
        query: None,
    };
    match host
        .board()
        .service()
        .read(&BoardCaller::Person, input)
        .await
    {
        Ok(read) => read.events,
        Err(_) => Vec::new(),
    }
}

/// Waits (bounded only so a broken build cannot hang) until `owner`'s board holds an event whose
/// text contains `text`.
async fn board_holds(host: &Host, owner: &ThreadId, text: &str) {
    let found = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if board(host, owner)
                .await
                .iter()
                .any(|e| e.text.contains(text))
            {
                return;
            }
            // discipline-allow: test-fixed-sleep bounded poll of a host state (no fake child, no deadline under test)
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    found
        .await
        .unwrap_or_else(|_| panic!("{owner}'s board never got {text:?}"));
}

/// Waits on `live` until `thread`'s log holds an input starting with `prefix`.
async fn first_input(
    host: &Host,
    live: &mut broadcast::Receiver<ThreadLive>,
    thread: &ThreadId,
    prefix: &str,
) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while inputs(host, thread, prefix).is_empty() {
            match live.recv().await {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => panic!("{thread} closed"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {prefix} input reached {thread}"));
}

#[tokio::test]
async fn an_inbox_launch_reports_to_the_launchers_board_and_only_failures_wake_it() {
    let (host, dir) = make_host().await;
    let launcher = caller(&host, dir.path(), "thr_inbox_launcher");
    let mut args = crate::core::bot_work_kind_tests::launch("Worker", dir.path(), None);
    args.message = None;
    args.notify_on_completion = Some(true);
    args.report_delivery = Some(ReportDeliveryMode::Inbox);
    let launched = ok(host.mcp().thread_launch(&launcher, args).await);
    let worker = ThreadId::new(launched["threadId"].as_str().unwrap());
    let correlation = {
        let state = host.mesh_state().remote_dispatch().state.lock().unwrap();
        let binding = &state.persisted.local_launches[worker.as_str()];
        assert_eq!(binding.report_delivery, ReportDeliveryMode::Inbox);
        binding.correlation_id.clone()
    };

    // The launched thread's own report lands on the launcher's board; nothing wakes it.
    let report = OriginReportArgs {
        status: OriginReportStatus::Progress,
        summary: "INBOX_HALFWAY".into(),
        client_request_id: Some("inbox-report-1".into()),
        attachments: None,
    };
    let me = active(&host, &worker);
    let answer = ok(host.mcp().origin_report(&me, report.clone()).await);
    assert_eq!(answer["delivered"], true, "{answer}");
    assert_eq!(answer["delivery"], "inbox", "{answer}");
    board_holds(&host, &launcher.thread_id, "INBOX_HALFWAY").await;
    // A keyed retry answers the same and posts nothing again.
    let again = ok(host.mcp().origin_report(&me, report).await);
    assert_eq!(again["sequence"], answer["sequence"]);

    // A completed run end goes to the board; a failed one still wakes the launcher. Run ends are
    // decided in order, so once the failure's wake is in, a wake for the completed one would be.
    let prefix = format!("local-complete:{correlation}:");
    let (mut live, _) = host.watch(&launcher.thread_id);
    run_ending(&host, &worker, "run-inbox-done", RunOutcome::Completed);
    run_ending(&host, &worker, "run-inbox-failed", RunOutcome::Failed);
    first_input(&host, &mut live, &launcher.thread_id, &prefix).await;
    assert_eq!(
        inputs(&host, &launcher.thread_id, &prefix),
        vec![format!("{prefix}run-inbox-failed")]
    );
    board_holds(&host, &launcher.thread_id, "run-inbox-done ended").await;
    assert!(
        inputs(&host, &launcher.thread_id, "local-report:").is_empty(),
        "the inbox report woke nobody"
    );
    let texts: Vec<String> = (board(&host, &launcher.thread_id).await.into_iter())
        .map(|e| e.text)
        .collect();
    assert_eq!(
        texts.iter().filter(|t| t.contains("INBOX_HALFWAY")).count(),
        1,
        "posted once: {texts:?}"
    );
    host.shutdown().await;
}

fn inbox_dispatch(host: &Host, origin: &ThreadId, correlation: &str, remote: &ThreadId) {
    let mut state = host.mesh_state().remote_dispatch().state.lock().unwrap();
    state.persisted.dispatched.insert(
        correlation.to_owned(),
        DispatchedThread {
            correlation_id: correlation.to_owned(),
            origin_thread_id: origin.clone(),
            remote_peer_node_id: PEER.into(),
            remote_peer_name: "box-inbox".into(),
            remote_thread_id: Some(remote.clone()),
            remote_device_id: None,
            work_kind: RemoteWorkKind::Launch,
            notify_on_completion: true,
            report_delivery: ReportDeliveryMode::Inbox,
            created_at: now_rfc3339(),
        },
    );
    (host.mesh_state().remote_dispatch()).persist_locked(&state.persisted);
}

async fn remote_report(
    host: &Host,
    (correlation, remote): (&str, &ThreadId),
    run: &str,
    status: OriginReportStatus,
) -> Value {
    let peer = Peer {
        node_id: PEER.into(),
        name: "box-inbox".into(),
    };
    ok(handle_deliver_origin_report(
        host,
        &peer,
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
async fn a_remote_inbox_launchs_completed_run_end_goes_to_the_board_and_a_failure_wakes() {
    let (host, dir) = make_host().await;
    let origin = caller(&host, dir.path(), "thr_inbox_origin");
    let remote = ThreadId::new("thr_inbox_remote");
    let correlation = "corr-inbox-remote";
    inbox_dispatch(&host, &origin.thread_id, correlation, &remote);

    let done = remote_report(
        &host,
        (correlation, &remote),
        "run-remote-done",
        OriginReportStatus::Completed,
    )
    .await;
    assert_eq!(done["delivered"], true, "{done}");
    assert_eq!(done["delivery"], "inbox", "{done}");
    board_holds(&host, &origin.thread_id, "run-remote-done ended").await;
    assert!(inputs(&host, &origin.thread_id, "remote-complete:").is_empty());

    let failed = remote_report(
        &host,
        (correlation, &remote),
        "run-remote-failed",
        OriginReportStatus::Failed,
    )
    .await;
    assert_eq!(failed["delivered"], true, "{failed}");
    assert_ne!(failed["delivery"], "inbox", "a failure wakes: {failed}");
    assert_eq!(
        inputs(&host, &origin.thread_id, "remote-complete:"),
        vec![format!("remote-complete:{correlation}:run-remote-failed")]
    );
    host.shutdown().await;
}

/// B-14 review: an inbox report that a run completed does not settle that run: if the same run
/// then fails, the launcher is still woken.
#[tokio::test]
async fn an_inbox_terminal_report_does_not_hide_a_later_failure_of_the_same_run() {
    let (host, dir) = make_host().await;
    let launcher = caller(&host, dir.path(), "thr_inbox_settle_launcher");
    let mut args = crate::core::bot_work_kind_tests::launch("Worker", dir.path(), None);
    args.message = None;
    args.report_delivery = Some(ReportDeliveryMode::Inbox);
    let launched = ok(host.mcp().thread_launch(&launcher, args).await);
    let worker = ThreadId::new(launched["threadId"].as_str().unwrap());
    let correlation = (host.mesh_state().remote_dispatch().state.lock().unwrap())
        .persisted
        .local_launches[worker.as_str()]
    .correlation_id
    .clone();
    let me = active(&host, &worker);
    let report = OriginReportArgs {
        status: OriginReportStatus::Completed,
        summary: "INBOX_DONE_EARLY".into(),
        client_request_id: None,
        attachments: None,
    };
    let answer = ok(host.mcp().origin_report(&me, report).await);
    assert_eq!(answer["delivery"], "inbox", "{answer}");
    let prefix = format!("local-complete:{correlation}:");
    let (mut live, _) = host.watch(&launcher.thread_id);
    run_ending(&host, &worker, me.run_id.as_str(), RunOutcome::Failed);
    first_input(&host, &mut live, &launcher.thread_id, &prefix).await;
    assert_eq!(
        inputs(&host, &launcher.thread_id, &prefix),
        vec![format!("{prefix}{}", me.run_id)]
    );
    host.shutdown().await;
}
