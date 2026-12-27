//! What `thread.send` and the remote cross-thread check read when they ask who started a run: the
//! log once, on a blocking thread, and after that only its new lines. The scheduled task check
//! beside them (`scheduled_tasks/run_log.rs`) still reads the log whole each time, also on a blocking
//! thread, so one whole read is left per call.

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    Actor, CreationSource, InputAccepted, InputId, InputMode, InputSource, InputSteering, LogEvent,
    RunId, RunStarted, RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host_core::store::ThreadStore as _;
use goat2_host_core::test_store::{Counting, filler};

use super::pen2_cross_thread_tests::{
    HUB_NODE, WIN_NODE, active_caller, create_local_thread, create_remote_launched, err_reason,
    full_access_peer_table,
};
use crate::api::{Caller, McpHost, SurfaceResult, ThreadSendArgs};
use crate::bot::capabilities::owner_interactive_remote_launch_cross_thread;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::mcp::remote_dispatch::RemoteWorkKind;
use crate::stall::StallRecorder;
use crate::surface::HostMcp;

const LONG_LOG: usize = 3_000;
/// What every call read before. Background readers of the host add a few hundred lines to a count;
/// goat2-host-core `bot/run_origin_tests.rs` counts the lines of one check exactly.
const TWO_READS: usize = 2 * LONG_LOG;

async fn open(dir: &Path) -> (Host, Arc<Counting>) {
    let store = Arc::new(Counting::open(dir));
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), dir.display().to_string())
            .with_peer_tools(Arc::new(crate::McpDispatch)),
        store.clone(),
        Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..Default::default()
        })),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, store)
}

fn person(id: &str) -> InputAccepted {
    InputAccepted {
        input_id: InputId::new(id),
        from: InputSource::User,
        mode: InputMode::Followup,
        text: "hello".into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        client_request_id: format!("key-{id}"),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        starts_run: true,
        model_override: None,
        quoted_message: None,
        trigger: None,
    }
}

/// A long log whose live run a person started.
fn live_person_run(host: &Host, thread: &ThreadId) -> Caller {
    for chunk in filler(LONG_LOG).chunks(200) {
        host.append(thread, chunk.to_vec()).unwrap();
    }
    let run = RunId::new("run_live");
    host.append(
        thread,
        vec![
            LogEvent::InputAccepted(person("in_live")),
            LogEvent::RunStarted(RunStarted {
                run_id: run.clone(),
                input_ids: vec![InputId::new("in_live")],
                generation: 1,
                engine_ref: None,
            }),
        ],
    )
    .unwrap();
    host.runtime_update(thread, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run.clone());
        rt.process_generation = 1;
        rt.session_alive = true;
    });
    active_caller(host, thread, run, ThreadKind::User)
}

#[tokio::test]
async fn thread_send_learns_who_started_the_run_from_the_new_lines_off_the_async_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (host, store) = open(dir.path()).await;
    let sender = create_local_thread(&host, "thr_sender", RuntimeMode::FullAccess);
    let target = create_local_thread(&host, "thr_target", RuntimeMode::FullAccess);
    let caller = live_person_run(&host, &sender);
    let send = async |text: &str| {
        store.take_read();
        store.take_largest_read_here();
        let args = serde_json::json!({ "threadId": target, "text": text });
        let sent = host
            .mcp()
            .thread_send(
                &caller,
                serde_json::from_value::<ThreadSendArgs>(args).unwrap(),
            )
            .await;
        assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
        (store.take_largest_read_here(), store.take_read())
    };
    let first = send("one").await;
    let second = send("two").await;
    println!("(largest read on the async thread, lines read): first {first:?}, second {second:?}");
    assert!(first.0 < 100, "the first send read {} lines here", first.0);
    assert!(second.0 < 100, "the second send read {} lines", second.0);
    assert!(
        second.1 < TWO_READS,
        "the second send read {} lines",
        second.1
    );
}

/// The check reads the log ahead, then waits for the capability fence. What is written in between
/// counts: here an agent steers the run while a policy write holds the fence.
#[tokio::test]
async fn a_line_written_between_the_read_ahead_and_the_fenced_check_counts() {
    let dir = tempfile::tempdir().unwrap();
    let (host, store) = open(dir.path()).await;
    host.secrets_state()
        .memory()
        .set_peer_access(Some(full_access_peer_table(WIN_NODE, HUB_NODE)));
    let thread = create_remote_launched(
        &host,
        "thr_launched",
        ThreadKind::User,
        RuntimeMode::FullAccess,
        None,
        RemoteWorkKind::Launch,
        true,
        true,
    );
    let caller = live_person_run(&host, &thread);
    let run = caller.run_id.clone();
    assert!(owner_interactive_remote_launch_cross_thread(&host, &thread, &run).await);

    let policy_write = host.secrets_state().memory().send_fence_pause().await;
    assert!(policy_write.is_some());
    let views = host.bot_state().run_origins().views();
    let before = views.calls();
    let check = tokio::spawn({
        let (host, thread, run) = (host.clone(), thread.clone(), run.clone());
        async move { owner_interactive_remote_launch_cross_thread(&host, &thread, &run).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while views.calls() == before {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the read ahead");
    // Waits until that call is over: it holds the view while it reads.
    assert!(views.retained(&thread).0 > 0);
    let mut agent = person("in_agent");
    agent.from = InputSource::System;
    agent.starts_run = false;
    let steer = LogEvent::InputSteering(InputSteering {
        input_id: agent.input_id.clone(),
        run_id: run,
    });
    store
        .append(&thread, vec![LogEvent::InputAccepted(agent), steer])
        .unwrap();
    assert!(!check.is_finished(), "the check waits for the fence");
    drop(policy_write);
    assert!(!check.await.unwrap(), "the agent's steer was not seen");
}

#[tokio::test]
async fn the_remote_cross_thread_check_reads_new_lines_only_and_sees_every_new_input() {
    let dir = tempfile::tempdir().unwrap();
    let (host, store) = open(dir.path()).await;
    host.secrets_state()
        .memory()
        .set_peer_access(Some(full_access_peer_table(WIN_NODE, HUB_NODE)));
    let thread = create_remote_launched(
        &host,
        "thr_launched",
        ThreadKind::User,
        RuntimeMode::FullAccess,
        None,
        RemoteWorkKind::Launch,
        true,
        true,
    );
    let caller = live_person_run(&host, &thread);
    let check = async || {
        store.take_read();
        store.take_largest_read_here();
        let allowed =
            owner_interactive_remote_launch_cross_thread(&host, &thread, &caller.run_id).await;
        (allowed, store.take_largest_read_here(), store.take_read())
    };
    let first = check().await;
    let second = check().await;
    println!("(allowed, largest read on the async thread, lines read): {first:?}, {second:?}");
    assert!(first.0 && second.0);
    assert!(first.1 < 10, "the first check read {} lines here", first.1);
    assert!(
        second.2 < TWO_READS,
        "the second check read {} lines",
        second.2
    );

    let mut agent = person("in_agent");
    agent.from = InputSource::System;
    agent.created_by = Some(Actor::Agent);
    agent.creation_source = Some(CreationSource::Mcp);
    agent.starts_run = false;
    let steer = LogEvent::InputSteering(InputSteering {
        input_id: agent.input_id.clone(),
        run_id: caller.run_id.clone(),
    });
    host.append(&thread, vec![LogEvent::InputAccepted(agent), steer])
        .unwrap();
    assert!(!check().await.0, "an agent steered the run");
    let target = create_local_thread(&host, "thr_target", RuntimeMode::FullAccess);
    let refused = host
        .mcp()
        .thread_send(
            &caller,
            serde_json::from_value::<ThreadSendArgs>(
                serde_json::json!({ "threadId": target, "text": "no" }),
            )
            .unwrap(),
        )
        .await;
    assert!(err_reason(&refused).is_some(), "{refused:?}");
}
