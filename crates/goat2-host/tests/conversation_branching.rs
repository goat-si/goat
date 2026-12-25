//! End-to-end tests for in-thread Conversation Rewind & Turn Branching (`< 1/2 >`):
//! - Track B universal carryover (provider without native turn-fork) isolates active-branch
//!   context so inactive branch text never leaks into the fresh provider session.
//! - Track A native turn-fork (provider with `can_fork_thread` + `can_fork_from_turn`) invokes
//!   native fork at the parent turn and binds the forked native `engineRef`.
//! - Sibling branch switching (`switch_branch`) restores proven `NativeResume` or falls back to
//!   `ContextCarryover`, and active runs refuse rewind/switch cleanly.

use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BranchExecutionMode, ClientFrame, EngineConfig, FollowUpMode, LogEvent, ModelSelection,
    NativeRefStrength, ProviderCapabilities, ProviderInstanceId, RunId, RuntimeMode, ThreadCreated,
    ThreadId, ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};

async fn open(path: &Path, generation: u64, fake: &FakeEngine) -> Host {
    let opts = HostOptions {
        bot_runtime: Some(goat2_host::bot::runtime::BotService::FACTORY),
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(
            path.to_path_buf(),
            generation,
            "ui-token".into(),
            "/tmp".into(),
        )
    };
    let (store, _) = LaneAStore::open(path).unwrap();
    let stall = StallRecorder::open(path).unwrap();
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

fn create_thread(path: &Path, id: &ThreadId) {
    let (store, _) = LaneAStore::open(path).unwrap();
    store
        .create(
            id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "branch-test".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: ProviderInstanceId::new("codex"),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId::new("codex"),
                        model: "gpt-6.1-terra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
}

async fn command(host: &Host, frame: serde_json::Value) -> goat2_contracts::CommandValue {
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    host.command(frame).await.unwrap()
}

async fn send(host: &Host, id: &ThreadId, key: &str, text: &str) {
    command(
        host,
        serde_json::json!({
            "type": "send_input",
            "reqId": format!("req-{key}"),
            "clientRequestId": key,
            "threadId": id,
            "text": text,
            "mode": "followup",
        }),
    )
    .await;
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll of host state (10 s cap), no child output read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn idle_after(host: &Host, id: &ThreadId, runs: u64) -> bool {
    host.store()
        .fold(id)
        .is_some_and(|f| f.active_run_id.is_none() && f.counters.runs >= runs)
}

fn run_ids(host: &Host, id: &ThreadId) -> Vec<RunId> {
    host.store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::RunStarted(r) => Some(r.run_id),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn track_b_rewind_isolates_active_branch_and_switches_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("thr_branch_track_b");
    create_thread(dir.path(), &id);

    let fake = FakeEngine::new(FakeScript::default());
    let host = open(dir.path(), 1, &fake).await;

    send(&host, &id, "t1", "SEED_ALPHA keep this context").await;
    eventually("run 1 done", || idle_after(&host, &id, 1)).await;
    send(&host, &id, "t2", "WRONG_BRANCH_SECRET_TOKEN discard me").await;
    eventually("run 2 done", || idle_after(&host, &id, 2)).await;

    let runs = run_ids(&host, &id);
    assert_eq!(runs.len(), 2);
    let (r1, r2) = (runs[0].clone(), runs[1].clone());

    // Rewind before Turn 2 and send an edited prompt on a provider without native turn-fork.
    let val = command(
        &host,
        serde_json::json!({
            "type": "rewind_branch",
            "reqId": "req-rewind-1",
            "clientRequestId": "cli-rewind-1",
            "threadId": id,
            "targetRunId": r2,
            "newText": "BRANCH_B_PROMPT fresh direction",
        }),
    )
    .await;
    let res = val.branch_switched.expect("branchSwitched result");
    assert!(res.switched);
    assert_eq!(res.active_head_run_id, Some(r1.clone()));
    assert_eq!(res.execution_mode, BranchExecutionMode::ContextCarryover);
    assert!(res.input_id.is_some());

    eventually("run 3 done", || idle_after(&host, &id, 3)).await;
    let runs_after = run_ids(&host, &id);
    assert_eq!(runs_after.len(), 3);
    let r3 = runs_after[2].clone();

    // Verify Track B carryover prompt carried Turn 1 and leaked ZERO bytes from Branch 1 (Turn 2).
    let turn3_prompt = fake.turn_texts(&id).pop().expect("turn 3 prompt");
    assert!(
        turn3_prompt.contains("SEED_ALPHA keep this context"),
        "expected Turn 1 prefix in Track B carryover prompt, got: {turn3_prompt}"
    );
    assert!(
        turn3_prompt.contains("BRANCH_B_PROMPT fresh direction"),
        "expected edited prompt in Turn 3, got: {turn3_prompt}"
    );
    assert!(
        !turn3_prompt.contains("WRONG_BRANCH_SECRET_TOKEN"),
        "inactive branch text leaked into Track B carryover prompt: {turn3_prompt}"
    );

    // Pending carryover must be cleared after confirmed ordinary delivery.
    let fold = host.store().fold(&id).unwrap();
    let bs = fold.branch_state.expect("branch_state present");
    assert_eq!(bs.pending_carryover, None);
    assert_eq!(bs.active_head_run_id, Some(r3.clone()));

    // Switch back to sibling Branch 1 (r2), then back to Branch 2 (r3).
    let sw1 = command(
        &host,
        serde_json::json!({
            "type": "switch_branch",
            "reqId": "req-sw-1",
            "clientRequestId": "cli-sw-1",
            "threadId": id,
            "targetRunId": r2,
        }),
    )
    .await
    .branch_switched
    .expect("switch 1 result");
    assert!(sw1.switched);
    assert_eq!(sw1.active_head_run_id, Some(r2.clone()));

    let sw2 = command(
        &host,
        serde_json::json!({
            "type": "switch_branch",
            "reqId": "req-sw-2",
            "clientRequestId": "cli-sw-2",
            "threadId": id,
            "targetRunId": r3,
        }),
    )
    .await
    .branch_switched
    .expect("switch 2 result");
    assert!(sw2.switched);
    assert_eq!(sw2.active_head_run_id, Some(r3.clone()));
}

#[tokio::test]
async fn track_a_rewind_uses_native_turn_fork_when_supported() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("thr_branch_track_a");
    create_thread(dir.path(), &id);

    let fake = FakeEngine::new(FakeScript::default());
    let mut caps: ProviderCapabilities = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/provider_capabilities/example.json"
    ))
    .unwrap();
    caps.identity.native_thread_ids = NativeRefStrength::Strong;
    caps.identity.native_turn_ids = NativeRefStrength::Strong;
    caps.threads.can_fork_thread = true;
    caps.threads.can_fork_from_turn = true;
    fake.set_fork_capabilities(caps);

    let host = open(dir.path(), 1, &fake).await;
    send(&host, &id, "a1", "First turn").await;
    eventually("run 1 done", || idle_after(&host, &id, 1)).await;
    send(&host, &id, "a2", "Second turn to rewind").await;
    eventually("run 2 done", || idle_after(&host, &id, 2)).await;

    let runs = run_ids(&host, &id);
    let (r1, r2) = (runs[0].clone(), runs[1].clone());
    let driver = host
        .store()
        .card(&id)
        .unwrap()
        .engine_ref
        .expect("engine_ref after runs")
        .driver;
    fake.set_fork_result(Ok(goat2_contracts::EngineRef {
        driver,
        id: "forked-native-1".into(),
    }));

    // Rewind-only (no newText): stays idle at r1 with NativeFork mode and fresh native engineRef.
    let res = command(
        &host,
        serde_json::json!({
            "type": "rewind_branch",
            "reqId": "req-native-rewind",
            "clientRequestId": "cli-native-rewind",
            "threadId": id,
            "targetRunId": r2,
        }),
    )
    .await
    .branch_switched
    .expect("branchSwitched result");
    assert!(res.switched);
    assert_eq!(res.active_head_run_id, Some(r1));
    assert_eq!(res.execution_mode, BranchExecutionMode::NativeFork);
    assert_eq!(res.input_id, None);
    assert_eq!(fake.fork_specs().len(), 1);
    assert_eq!(
        host.store().card(&id).unwrap().engine_ref.map(|r| r.id),
        Some("forked-native-1".into())
    );
    assert_eq!(
        host.store()
            .fold(&id)
            .unwrap()
            .branch_state
            .unwrap()
            .pending_carryover,
        None
    );
}
