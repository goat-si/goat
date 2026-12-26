//! A peer's cancel_thread (remote task.cancel) and stop_thread while the named thread, or a
//! thread it started here, sits inside begin_run waiting on the engine's turn start. The peer's
//! call must answer while that start is still held; a capability-change cancel's session stop
//! still lands once begin_run is done.

use super::*;
use crate::api::SurfaceResult;
use crate::core::Host;
use crate::core::mcp_ops::task_cancel_pending_start_tests::{
    Fixture, HANG_GUARD, REASON, assert_nothing_left, fixture, gate_hook, run_finished, send_input,
};
use crate::engine::fake::FakeCall;
use crate::util::now_rfc3339;
use crate::ws::peer::Peer;
use goat2_contracts::RunId;
use goat2_contracts::RuntimeMode;
use goat2_contracts::ThreadId;
use goat2_contracts::{RunOutcome, StoppedBy};
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

const PEER: &str = "peer-node-cancel";
const ORIGIN_THREAD: &str = "thr_origin_launcher";

struct BoundPeer;

#[async_trait::async_trait]
impl PeerDialer for BoundPeer {
    async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        Err(RemoteDialError::UnknownPeer("unused".into()))
    }

    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == PEER
    }
}

fn peer() -> Peer {
    Peer {
        node_id: PEER.into(),
        name: "Origin".into(),
    }
}

/// `thread` was launched here by the peer's origin thread.
fn launched_by_peer(host: &Host, thread: &ThreadId) {
    host.mesh_state()
        .remote_dispatch()
        .set_dialer(Arc::new(BoundPeer));
    let mut guard = host
        .mesh_state()
        .remote_dispatch()
        .state
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    guard.persisted.origin_bindings.insert(
        thread.as_str().to_owned(),
        RemoteOriginBinding {
            thread_id: thread.clone(),
            origin_peer_node_id: PEER.into(),
            origin_peer_name: "Origin".into(),
            origin_thread_id: ThreadId::from(ORIGIN_THREAD),
            origin_thread_title: None,
            correlation_id: format!("corr-{thread}"),
            notify_on_completion: false,
            report_delivery: Default::default(),
            work_kind: RemoteWorkKind::Launch,
            runtime_mode_ceiling: RuntimeMode::FullAccess,
            next_report_seq: 0,
            report_receipts: HashMap::new(),
            created_at: now_rfc3339(),
            completion_seq: None,
            personal_origin: false,
            inside_origin: false,
        },
    );
}

/// Starts a turn on `thread` and returns its run once the engine holds its start.
async fn held_start(
    fx: &Fixture,
    armed: &mut tokio::sync::mpsc::UnboundedReceiver<RunId>,
    thread: &ThreadId,
) -> RunId {
    send_input(&fx.host, thread).await;
    let run = tokio::time::timeout(HANG_GUARD, armed.recv())
        .await
        .expect("the thread arms its turn start")
        .expect("hook sender alive");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the thread's actor waits inside the engine's start_turn"
    );
    run
}

async fn cancel_from_peer(host: &Host, thread: &ThreadId) -> Value {
    let answer = tokio::time::timeout(
        HANG_GUARD,
        handle_remote_cancel(
            host,
            &peer(),
            ThreadId::from(ORIGIN_THREAD),
            Some(thread.clone()),
            None,
            Some(REASON.into()),
            Some(StoppedBy::CapabilitiesChanged),
        ),
    )
    .await
    .expect("the peer's cancel_thread must answer while the engine's turn start is still held");
    let SurfaceResult::Ok { value, .. } = answer else {
        panic!("cancel_thread failed: {answer:?}");
    };
    value
}

fn session_shut_down(fx: &Fixture, thread: &ThreadId) -> bool {
    fx.fake
        .calls()
        .iter()
        .any(|call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == thread))
}

/// After the engine's start is released: the run ended interrupted by the capability change
/// with the cancel's reason, the thread's session was stopped (the capability-change stop
/// landed), and nothing starts again.
async fn assert_capability_stop_landed(
    fx: &Fixture,
    cards: &mut tokio::sync::broadcast::Receiver<crate::api::CardUpdate>,
    thread: &ThreadId,
    run: &RunId,
) {
    let done = run_finished(&fx.host, cards, thread, run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(done.reason.as_deref(), Some(REASON), "{done:?}");
    assert_eq!(
        done.stopped_by,
        Some(StoppedBy::CapabilitiesChanged),
        "{done:?}"
    );
    assert_nothing_left(&fx.host, thread).await;
    assert!(
        session_shut_down(fx, thread),
        "the capability-change stop ends the session once begin_run is done"
    );
    assert_eq!(
        fx.fake.turn_texts(thread).len(),
        1,
        "no turn starts after the cancel"
    );
}

#[tokio::test(start_paused = true)]
async fn peer_cancel_answers_while_the_named_threads_engine_start_is_held() {
    let (armed_tx, mut armed_rx) = tokio::sync::mpsc::unbounded_channel();
    let fx = fixture(|opts| {
        opts.after_start_dispatch_arm_hook = Some(gate_hook(armed_tx, None));
    })
    .await;
    launched_by_peer(&fx.host, &fx.child);
    let mut cards = fx.host.subscribe_card_updates();
    let hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed_rx, &fx.child).await;

    let value = cancel_from_peer(&fx.host, &fx.child).await;
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the peer's cancel answered before the engine's start was released"
    );
    assert!(
        !session_shut_down(&fx, &fx.child),
        "the session stop waits for begin_run"
    );
    assert_eq!(
        value,
        json!({
            "threadId": fx.child,
            "cancelled": true,
            "status": "cancelled",
            "stoppedRunId": run,
            "descendants": 0,
            "childrenStopped": [],
        })
    );

    hold.release();
    assert_capability_stop_landed(&fx, &mut cards, &fx.child, &run).await;
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn peer_cancel_answers_while_a_descendants_engine_start_is_held() {
    let (armed_tx, mut armed_rx) = tokio::sync::mpsc::unbounded_channel();
    let fx = fixture(|opts| {
        opts.after_start_dispatch_arm_hook = Some(gate_hook(armed_tx, None));
    })
    .await;
    // The peer launched the parent here; the parent started the child, whose start is held.
    launched_by_peer(&fx.host, &fx.parent);
    let mut cards = fx.host.subscribe_card_updates();
    let hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed_rx, &fx.child).await;

    let value = cancel_from_peer(&fx.host, &fx.parent).await;
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the peer's cancel answered before the descendant's engine start was released"
    );
    assert!(
        !session_shut_down(&fx, &fx.child),
        "the descendant's session stop waits for its begin_run"
    );
    assert_eq!(value["threadId"], json!(fx.parent), "{value}");
    assert_eq!(value["descendants"], 1, "{value}");

    hold.release();
    assert_capability_stop_landed(&fx, &mut cards, &fx.child, &run).await;
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn peer_stop_answers_while_the_named_threads_engine_start_is_held() {
    let (armed_tx, mut armed_rx) = tokio::sync::mpsc::unbounded_channel();
    let fx = fixture(|opts| {
        opts.after_start_dispatch_arm_hook = Some(gate_hook(armed_tx, None));
    })
    .await;
    launched_by_peer(&fx.host, &fx.child);
    let mut cards = fx.host.subscribe_card_updates();
    let hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed_rx, &fx.child).await;

    let answer = tokio::time::timeout(
        HANG_GUARD,
        handle_remote_stop(
            &fx.host,
            &peer(),
            ThreadId::from(ORIGIN_THREAD),
            fx.child.clone(),
            None,
            None,
            None,
        ),
    )
    .await
    .expect("the peer's stop must answer while the engine's turn start is still held");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the peer's stop answered before the engine's start was released"
    );
    let SurfaceResult::Ok { value, .. } = answer else {
        panic!("stop_thread failed: {answer:?}");
    };
    assert_eq!(value, json!({ "threadId": fx.child, "stoppedRunId": run }));

    hold.release();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(
        done.stopped_by, None,
        "a peer's stop is not a person's stop: {done:?}"
    );
    assert_nothing_left(&fx.host, &fx.child).await;
    assert_eq!(
        fx.fake.turn_texts(&fx.child).len(),
        1,
        "no turn starts after the stop"
    );
    fx.host.shutdown().await;
}
