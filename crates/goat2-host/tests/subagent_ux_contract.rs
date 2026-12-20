//! SA-H: Subagent parity host contract tests.
//!
//! Verifies:
//! 1. Default `HostOptions::new` admits 32 concurrent children per parent (matching GOAT 1's owner
//!    profile `maxLanes: 32`) and refuses the 33rd with a `child_budget` message naming `32` on
//!    both the MCP (`thread.start`) and WebSocket (`start_thread`) paths while keeping
//!    `MAX_CONCURRENT_STARTS = 2` intact.
//! 2. The web contract for child rows holds end-to-end: child `ThreadCard` fields (`parent`,
//!    `kind`, `engine`), parent `child.started` persisted before the child run begins, and parent
//!    `child.reported` persisted before the wake `input.accepted` with
//!    `from: { kind: "child", threadId }`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ChildResultStatus, ClientFrame, InputSource, LogEvent, ModelSelection, ThreadId, ThreadKind,
};
use goat2_host::api::{
    Caller, McpHost, SurfaceResult, ThreadStartMcpInput, WsHost, thread_start_input,
};
use goat2_host::core::{DEFAULT_MAX_CHILDREN_PER_PARENT, Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::pressure::{Sample, Sampler};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

const WAIT: Duration = Duration::from_secs(30);

/// Deterministic quiet host pressure sampler so admission never depends on the CI/dev machine load.
#[derive(Debug)]
struct QuietMachine;

impl Sampler for QuietMachine {
    fn sample(&self) -> Sample {
        Sample {
            load_per_core: Some(0.1),
            memory_free_ratio: Some(0.8),
            ..Sample::default()
        }
    }
}

struct World {
    host: Host,
    fake: FakeEngine,
    _dir: tempfile::TempDir,
}

async fn world_with_default_child_cap() -> World {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    // Deliberately do NOT override `max_children` or `max_starts` — test production defaults.
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        pressure_sampler: Some(Arc::new(QuietMachine)),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    World {
        host,
        fake,
        _dir: dir,
    }
}

async fn start_parent(w: &World, key: &str) -> (ThreadId, Caller) {
    let parent_id = w
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("req-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some("parent".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("coordinate children".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("parent threadId");

    let start = Instant::now();
    let token = loop {
        let found = w.fake.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == parent_id => Some(mcp_token),
            _ => None,
        });
        if let Some(token) = found {
            break token;
        }
        assert!(start.elapsed() < WAIT, "parent engine never started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    let grant = w.host.mcp().grant(&token).expect("valid parent mcp token");
    let start = Instant::now();
    let caller = loop {
        match w.host.mcp().caller(&grant).await {
            Ok(caller) => break caller,
            Err(_) if start.elapsed() < WAIT => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("parent caller never became active: {err:?}"),
        }
    };
    (parent_id, caller)
}

fn child_id_of(result: &SurfaceResult) -> ThreadId {
    match result {
        SurfaceResult::Ok { value, .. } => ThreadId::new(
            value["started"]["childThreadId"]
                .as_str()
                .expect("started.childThreadId")
                .to_owned(),
        ),
        other => panic!("expected SurfaceResult::Ok, got {other:?}"),
    }
}

async fn eventually(label: &str, mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < WAIT, "timed out waiting for: {label}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_parent_admits_32_children_and_refuses_the_33rd_with_a_message_naming_32() {
    let w = world_with_default_child_cap().await;
    assert_eq!(DEFAULT_MAX_CHILDREN_PER_PARENT, 32);
    assert_eq!(
        w.host.options().max_children,
        DEFAULT_MAX_CHILDREN_PER_PARENT
    );
    let (parent_id, caller) = start_parent(&w, "parent-32-cap").await;

    let mut children = Vec::with_capacity(32);
    let mut seen = HashSet::new();
    for i in 0..32 {
        let res = w
            .host
            .mcp()
            .thread_start(
                &caller,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: format!("worker task {i}"),
                    ..thread_start_input("")
                },
            )
            .await;
        let cid = child_id_of(&res);
        assert!(seen.insert(cid.clone()), "duplicate child id {cid}");
        children.push(cid);
    }
    assert_eq!(children.len(), 32);

    // 33rd child via MCP `thread.start` must be refused with a message naming 32.
    let refused_mcp = w
        .host
        .mcp()
        .thread_start(
            &caller,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "worker task 33".into(),
                ..thread_start_input("")
            },
        )
        .await;
    match refused_mcp {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "child_budget");
            assert!(error.retryable);
            assert_eq!(
                error.message,
                "this thread already runs 32 children; wait for one to finish"
            );
        }
        other => panic!("expected child_budget refusal on 33rd MCP start, got {other:?}"),
    }

    // 33rd child via WebSocket `start_thread` must also refuse with the dynamic message naming 32.
    let refused_ws = w
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "req-ws-33".into(),
            client_request_id: "ws-child-33".into(),
            kind: ThreadKind::Worker,
            title: Some("worker 33".into()),
            bot_id: None,
            parent: Some(parent_id.clone()),
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("ws worker 33".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect_err("expected child_budget refusal on 33rd WS start_thread");
    assert_eq!(refused_ws.reason, "child_budget");
    assert!(refused_ws.retryable);
    assert_eq!(
        refused_ws.message,
        "this thread already runs 32 children; wait for one to finish"
    );

    // `MAX_CONCURRENT_STARTS` (2) remains enforced even with 32 admitted children.
    assert!(
        w.fake.max_concurrent_starts() <= goat2_contracts::limits::MAX_CONCURRENT_STARTS,
        "max_concurrent_starts exceeded cap: {}",
        w.fake.max_concurrent_starts()
    );

    // Finishing one active child frees a slot and admits the 33rd child.
    let mut running_child = None;
    eventually("at least one child running", || {
        running_child = children
            .iter()
            .find(|cid| w.fake.active_turn(cid).is_some())
            .cloned();
        running_child.is_some()
    })
    .await;
    let done_child = running_child.unwrap();
    assert!(w.fake.finish_turn(&done_child, "freed slot"));

    let deadline = Instant::now() + WAIT;
    let admitted_33rd = loop {
        match w
            .host
            .mcp()
            .thread_start(
                &caller,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "worker task 33 after slot freed".into(),
                    ..thread_start_input("")
                },
            )
            .await
        {
            SurfaceResult::Ok { value, .. } => {
                break ThreadId::new(
                    value["started"]["childThreadId"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                );
            }
            SurfaceResult::Error { error } if error.reason == "child_budget" => {
                assert!(
                    error.message.contains("32"),
                    "unexpected budget message: {}",
                    error.message
                );
                assert!(Instant::now() < deadline, "33rd child never admitted");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            other => panic!("unexpected result retrying 33rd child: {other:?}"),
        }
    };
    assert!(!seen.contains(&admitted_33rd));

    w.host.shutdown().await;
}

#[tokio::test]
async fn the_web_contract_for_child_rows_holds() {
    let w = world_with_default_child_cap().await;
    let (parent_id, caller) = start_parent(&w, "parent-web-contract").await;

    // Hold engine starts so we can prove `child.started` lands in the parent log BEFORE the child
    // even starts its run.
    w.fake.hold_starts(true);

    let task = "audit subagent row contract";
    let started = w
        .host
        .mcp()
        .thread_start(
            &caller,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: task.into(),
                ..thread_start_input("")
            },
        )
        .await;
    let child_id = child_id_of(&started);

    // (a) Child card carries parent.threadId == caller, kind == Worker, engine.providerInstanceId & model.
    let card = w.host.store().card(&child_id).expect("child card exists");
    assert_eq!(card.kind, ThreadKind::Worker);
    assert_eq!(
        card.parent.as_ref().map(|p| &p.thread_id),
        Some(&parent_id),
        "child card parent.threadId must match caller"
    );
    assert_eq!(card.engine.provider_instance_id.as_str(), "codex");
    assert_eq!(card.engine.model_selection.model, "gpt-6.1-terra");

    let card_wire = serde_json::to_value(&card).expect("serialize child card");
    assert_eq!(card_wire["kind"], "worker");
    assert_eq!(card_wire["parent"]["threadId"], parent_id.as_str());
    assert_eq!(card_wire["engine"]["providerInstanceId"], "codex");
    assert_eq!(
        card_wire["engine"]["modelSelection"]["model"],
        "gpt-6.1-terra"
    );

    // (b) `child.started { childThreadId, task }` is persisted in the parent log before child run.
    let child_lines_before_run = w.host.store().read_after(&child_id, 0).unwrap();
    assert!(
        !child_lines_before_run
            .iter()
            .any(|l| matches!(l.event, LogEvent::RunStarted(_))),
        "child run should not have started while engine starts are held"
    );
    let parent_lines_before_run = w.host.store().read_after(&parent_id, 0).unwrap();
    let started_event = parent_lines_before_run
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::ChildStarted(cs) if cs.child_thread_id == child_id => Some(cs),
            _ => None,
        })
        .expect("child.started must exist in parent log before child runs");
    assert_eq!(started_event.task, task);

    let started_wire = serde_json::to_value(LogEvent::ChildStarted(started_event.clone()))
        .expect("serialize child.started");
    assert_eq!(started_wire["type"], "child.started");
    assert_eq!(started_wire["childThreadId"], child_id.as_str());
    assert_eq!(started_wire["task"], task);

    // Release child start, finish parent's initial turn, then finish the child's run.
    w.fake.hold_starts(false);
    eventually("child active turn", || {
        w.fake.active_turn(&child_id).is_some()
    })
    .await;
    assert!(w.fake.finish_turn(&parent_id, "waiting for child"));
    let summary = "all subagent row checks passed";
    assert!(w.fake.finish_turn(&child_id, summary));

    // (c) `child.reported { childThreadId, status, summary }` precedes wake `input.accepted`
    //     with `from: { kind: "child", threadId }`.
    eventually("parent child.reported + wake input.accepted", || {
        let lines = w.host.store().read_after(&parent_id, 0).unwrap();
        let has_reported = lines.iter().any(
            |l| matches!(&l.event, LogEvent::ChildReported(r) if r.child_thread_id == child_id),
        );
        let has_wake = lines.iter().any(|l| {
            matches!(
                &l.event,
                LogEvent::InputAccepted(i)
                    if matches!(&i.from, InputSource::Child { thread_id } if thread_id == &child_id)
            )
        });
        has_reported && has_wake
    })
    .await;

    let parent_lines = w.host.store().read_after(&parent_id, 0).unwrap();
    let started_pos = parent_lines
        .iter()
        .position(
            |l| matches!(&l.event, LogEvent::ChildStarted(cs) if cs.child_thread_id == child_id),
        )
        .expect("child.started position");
    let reported_pos = parent_lines
        .iter()
        .position(
            |l| matches!(&l.event, LogEvent::ChildReported(r) if r.child_thread_id == child_id),
        )
        .expect("child.reported position");
    let wake_pos = parent_lines
        .iter()
        .position(|l| {
            matches!(
                &l.event,
                LogEvent::InputAccepted(i)
                    if matches!(&i.from, InputSource::Child { thread_id } if thread_id == &child_id)
            )
        })
        .expect("wake input.accepted position");

    assert!(
        started_pos < reported_pos,
        "child.started ({started_pos}) must precede child.reported ({reported_pos})"
    );
    assert!(
        reported_pos < wake_pos,
        "child.reported ({reported_pos}) must precede wake input.accepted ({wake_pos})"
    );

    let LogEvent::ChildReported(reported) = &parent_lines[reported_pos].event else {
        unreachable!();
    };
    assert_eq!(reported.child_thread_id, child_id);
    assert_eq!(reported.status, ChildResultStatus::Completed);
    assert_eq!(reported.summary, summary);

    let reported_wire =
        serde_json::to_value(&parent_lines[reported_pos].event).expect("serialize child.reported");
    assert_eq!(reported_wire["type"], "child.reported");
    assert_eq!(reported_wire["childThreadId"], child_id.as_str());
    assert_eq!(reported_wire["status"], "completed");
    assert_eq!(reported_wire["summary"], summary);

    let wake_wire =
        serde_json::to_value(&parent_lines[wake_pos].event).expect("serialize wake input.accepted");
    assert_eq!(wake_wire["type"], "input.accepted");
    assert_eq!(wake_wire["from"]["kind"], "child");
    assert_eq!(wake_wire["from"]["threadId"], child_id.as_str());

    w.host.shutdown().await;
}
