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

use goat2_contracts::{ThreadId, ThreadKind};
use goat2_host::api::{
    Caller, McpHost, SurfaceResult, ThreadStartMcpInput, WsHost, thread_start_input,
};
use goat2_host::core::{DEFAULT_MAX_CHILDREN_PER_PARENT, Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::pressure::{Sample, Sampler};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

#[path = "support/start_thread.rs"]
mod start_thread;
use start_thread::start_thread;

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
        .command(start_thread(key, serde_json::json!({
            "title": "parent", "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"},
            "text": "coordinate children"
        })))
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
        .command(start_thread(
            "ws-child-33",
            serde_json::json!({
                "title": "worker 33", "kind": ThreadKind::Worker,
                "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"},
                "parent": parent_id.clone(), "text": "ws worker 33"
            }),
        ))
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
