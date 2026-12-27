//! End-to-end integration tests for PRD Part 2 (02-queued-turns-goals-and-checkpoints):
//! - 5 queued-turn RPCs (`hold_queue`, `reorder_queued`, `edit_queued`, `cancel_queued`, `list_queued`)
//!   with monotonic `queueRevision` CAS and persistence across host restart.
//! - 1-Click Goal control (`goal_control`, `goal.pause`, `goal.resume`) and automatic goal pause on `USER_STOP`.
//! - `create_side_chat` / `thread.side_chat.create` sequential titles, depth-1 guard, and workspace inheritance.
//! - `pre_compact_fork` / `thread.pre_compact_fork` 65% threshold, `force: true`, 9-section structured
//!   checkpoint summary with secret redaction, and `CheckpointSummary` handoff delivery without double-injection.

use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::{path::Path, sync::Arc, time::Duration};

use goat2_contracts::{
    Actor, ClientFrame, CreationSource, GoalUpdated, HandoffStrategy, InputMode, ItemCompleted,
    LogEvent, ModelSelection, ProviderGoal, ProviderGoalStatus, ThreadKind, TurnItem, TurnItemBody,
    TurnItemStatus, UserMessageInputIntent,
};
use goat2_host::{
    api::{Caller, McpHost, SurfaceResult, WsHost},
    core::{Host, HostOptions},
    engine::fake::{FakeEngine, FakeScript},
    stall::StallRecorder,
    store::LaneAStore,
};
use serde_json::json;

fn test_model() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "test-model".into(),
        options: None,
    }
}

async fn open_host(data_dir: &Path, generation: u64, fake: FakeEngine, default_cwd: &Path) -> Host {
    let (store, report) = LaneAStore::open(data_dir).unwrap();
    let mut opts = HostOptions::new(
        data_dir.to_path_buf(),
        generation,
        "ui-token".into(),
        default_cwd.display().to_string(),
    );
    opts.child_coalesce = Duration::from_millis(30);
    opts.collect_window = Duration::from_millis(30);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake),
        StallRecorder::open(data_dir).unwrap(),
    )
    .unwrap();
    let settled = report
        .settled
        .iter()
        .map(|s| s.thread_id.clone().into())
        .collect::<Vec<_>>();
    host.start(&settled).await.unwrap();
    host
}

async fn eventually(label: &str, mut cond: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !cond() {
            // discipline-allow: test-fixed-sleep bounded 20s polling helper for in-process FakeEngine state
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for: {label}"));
}

fn start_thread(
    req_id: &str,
    key: &str,
    title: &str,
    cwd: &Path,
    text: Option<&str>,
) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        machine: None,
        req_id: req_id.into(),
        client_request_id: key.into(),
        kind: ThreadKind::User,
        title: Some(title.into()),
        text: text.map(str::to_owned),
        attachments: None,
        context_records: None,
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(test_model()),
        mode: None,
        runtime_mode: None,
        interaction_mode: None,
        cwd: Some(cwd.display().to_string()),
        project_id: None,
        workspace_strategy: None,
    }
}

#[tokio::test]
async fn queue_rpcs_cas_monotonic_across_hold_edit_reorder_cancel_list_and_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let work_dir = tmp.path().join("work");
    std::fs::create_dir(&work_dir).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = open_host(tmp.path(), 1, fake.clone(), &work_dir).await;

    let started = host
        .command(start_thread(
            "r1",
            "k1",
            "Queue CAS",
            &work_dir,
            Some("turn 1"),
        ))
        .await
        .unwrap();
    let tid = started.thread_id.unwrap();
    eventually("turn 1 active", || fake.active_turn(&tid).is_some()).await;

    // Enqueue two follow-ups while turn 1 runs.
    let q1 = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "r2".into(),
            client_request_id: "k2".into(),
            thread_id: tid.clone(),
            text: "first queued".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();
    let q2 = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "r3".into(),
            client_request_id: "k3".into(),
            thread_id: tid.clone(),
            text: "second queued".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();

    // 1. list_queued returns live revision, held=false, and both queued items in order.
    let listed = host
        .command(ClientFrame::ListQueued {
            machine: None,
            req_id: "r4".into(),
            client_request_id: "k4".into(),
            thread_id: tid.clone(),
        })
        .await
        .unwrap();
    let snap1 = listed.queue_state.expect("queue_state on list_queued");
    assert!(!snap1.held);
    assert_eq!(snap1.queued_inputs.len(), 2);
    let rev1 = snap1.queue_revision;

    // 2. hold_queue with matching expectedQueueRevision succeeds and strictly bumps queueRevision.
    let held_res = host
        .command(ClientFrame::HoldQueue {
            machine: None,
            req_id: "r5".into(),
            client_request_id: "k5".into(),
            thread_id: tid.clone(),
            held: Some(true),
            expected_queue_revision: Some(rev1),
        })
        .await
        .unwrap();
    let snap2 = held_res.queue_state.expect("queue_state on hold_queue");
    assert!(snap2.held);
    assert!(snap2.queue_revision > rev1);
    let rev2 = snap2.queue_revision;

    // 3. Stale CAS on edit_queued is rejected with queue_revision_mismatch + structured details.
    let stale_err = host
        .command(ClientFrame::EditQueued {
            machine: None,
            req_id: "r6".into(),
            client_request_id: "k6".into(),
            thread_id: tid.clone(),
            input_id: q1.clone(),
            text: "stale edit".into(),
            expected_queue_revision: Some(rev1),
        })
        .await
        .unwrap_err();
    assert_eq!(stale_err.reason, "queue_revision_mismatch");
    assert!(stale_err.retryable);
    assert_eq!(
        stale_err.details,
        Some(json!({
            "expectedQueueRevision": rev1,
            "currentQueueRevision": rev2,
        }))
    );

    // 4. edit_queued with fresh rev2 succeeds and bumps revision.
    let edit_res = host
        .command(ClientFrame::EditQueued {
            machine: None,
            req_id: "r7".into(),
            client_request_id: "k7".into(),
            thread_id: tid.clone(),
            input_id: q1.clone(),
            text: "updated first".into(),
            expected_queue_revision: Some(rev2),
        })
        .await
        .unwrap();
    let rev3 = edit_res.queue_state.unwrap().queue_revision;
    assert!(rev3 > rev2);

    // 5. reorder_queued with rev3 reverses [q2, q1] and bumps revision.
    let reorder_res = host
        .command(ClientFrame::ReorderQueued {
            machine: None,
            req_id: "r8".into(),
            client_request_id: "k8".into(),
            thread_id: tid.clone(),
            input_ids: vec![q2.clone(), q1.clone()],
            expected_queue_revision: Some(rev3),
        })
        .await
        .unwrap();
    let snap4 = reorder_res.queue_state.unwrap();
    assert_eq!(
        snap4
            .queued_inputs
            .iter()
            .map(|i| i.input_id.clone())
            .collect::<Vec<_>>(),
        vec![q2.clone(), q1.clone()]
    );
    assert!(snap4.queue_revision > rev3);
    let rev4 = snap4.queue_revision;

    // 6. cancel_queued with rev4 removes q2 and bumps revision.
    let cancel_res = host
        .command(ClientFrame::CancelQueued {
            machine: None,
            req_id: "r9".into(),
            client_request_id: "k9".into(),
            thread_id: tid.clone(),
            input_id: q2.clone(),
            expected_queue_revision: Some(rev4),
        })
        .await
        .unwrap();
    let snap5 = cancel_res.queue_state.unwrap();
    assert_eq!(snap5.queued_inputs.len(), 1);
    assert_eq!(snap5.queued_inputs[0].input_id, q1);
    assert_eq!(snap5.queued_inputs[0].text, "updated first");
    assert!(snap5.queue_revision > rev4);
    let rev5 = snap5.queue_revision;

    // Complete turn 1 and restart host: queueRevision and held flag must NOT regress across restart.
    fake.finish_turn(&tid, "done");
    eventually("turn 1 finished", || {
        host.runtime_of(&tid).and_then(|r| r.active_run).is_none()
    })
    .await;
    host.shutdown().await;
    drop(host);

    let host2 = open_host(
        tmp.path(),
        2,
        FakeEngine::new(FakeScript::default()),
        &work_dir,
    )
    .await;
    let listed2 = host2
        .command(ClientFrame::ListQueued {
            machine: None,
            req_id: "r10".into(),
            client_request_id: "k10".into(),
            thread_id: tid.clone(),
        })
        .await
        .unwrap();
    let snap_after_restart = listed2.queue_state.unwrap();
    assert!(snap_after_restart.held);
    assert!(snap_after_restart.queue_revision >= rev5);
    host2.shutdown().await;
}

#[tokio::test]
async fn user_stop_auto_pauses_active_goal_while_non_person_stop_does_not() {
    let tmp = tempfile::tempdir().unwrap();
    let work_dir = tmp.path().join("work");
    std::fs::create_dir(&work_dir).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = open_host(tmp.path(), 1, fake.clone(), &work_dir).await;

    let started = host
        .command(start_thread(
            "r1",
            "k1",
            "Goal Stop",
            &work_dir,
            Some("run goal"),
        ))
        .await
        .unwrap();
    let tid = started.thread_id.unwrap();
    eventually("run active", || fake.active_turn(&tid).is_some()).await;

    // Seed an active ProviderGoal on the thread card.
    let active_goal: ProviderGoal = serde_json::from_value(json!({
        "objective": "Ship PRD Part 2",
        "status": "active"
    }))
    .unwrap();
    host.append(
        &tid,
        vec![LogEvent::GoalUpdated(GoalUpdated {
            goal: Some(active_goal),
        })],
    )
    .unwrap();
    assert_eq!(
        host.store()
            .card(&tid)
            .unwrap()
            .goal
            .as_ref()
            .map(|g| g.status.clone()),
        Some(ProviderGoalStatus::Active)
    );

    // Non-person stop (hold=false) must NOT auto-pause the goal.
    let _ = host.stop_thread(&tid, false).await.unwrap();
    assert_eq!(
        host.store()
            .card(&tid)
            .unwrap()
            .goal
            .as_ref()
            .map(|g| g.status.clone()),
        Some(ProviderGoalStatus::Active)
    );

    // Person StopThread (`USER_STOP`) MUST auto-pause the active goal.
    let _ = host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r2".into(),
            client_request_id: "k2".into(),
            thread_id: tid.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    assert_eq!(
        host.store()
            .card(&tid)
            .unwrap()
            .goal
            .as_ref()
            .map(|g| g.status.clone()),
        Some(ProviderGoalStatus::Paused)
    );
    host.shutdown().await;
}

#[tokio::test]
async fn side_chat_create_and_pre_compact_fork_with_redacted_9_section_summary() {
    let tmp = tempfile::tempdir().unwrap();
    let work_dir = tmp.path().join("work");
    std::fs::create_dir(&work_dir).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = open_host(tmp.path(), 1, fake.clone(), &work_dir).await;

    let started = host
        .command(start_thread(
            "r1",
            "k1",
            "Main Architecture",
            &work_dir,
            None,
        ))
        .await
        .unwrap();
    let tid = started.thread_id.unwrap();

    // Create two side chats without explicit titles -> Side 1, Side 2.
    let sc1 = host
        .command(ClientFrame::CreateSideChat {
            machine: None,
            req_id: "r2".into(),
            client_request_id: "k2".into(),
            thread_id: tid.clone(),
            title: None,
            prompt: None,
            model_selection: None,
            context_records: None,
        })
        .await
        .unwrap();
    let sc1_info = sc1.side_chat.expect("side_chat payload");
    assert_eq!(sc1_info.title, "Side 1");
    assert_eq!(sc1_info.parent_thread_id, tid);

    let sc2 = host
        .command(ClientFrame::CreateSideChat {
            machine: None,
            req_id: "r3".into(),
            client_request_id: "k3".into(),
            thread_id: tid.clone(),
            title: None,
            prompt: None,
            model_selection: None,
            context_records: None,
        })
        .await
        .unwrap();
    assert_eq!(sc2.side_chat.unwrap().title, "Side 2");

    // Depth-1 guard: side chat of a side chat is refused.
    let depth_err = host
        .command(ClientFrame::CreateSideChat {
            machine: None,
            req_id: "r4".into(),
            client_request_id: "k4".into(),
            thread_id: sc1_info.thread_id.clone(),
            title: None,
            prompt: None,
            model_selection: None,
            context_records: None,
        })
        .await
        .unwrap_err();
    assert_eq!(depth_err.reason, "not_allowed");

    // Pre-compact fork below 65% without force is refused.
    let below_err = host
        .command(ClientFrame::PreCompactFork {
            machine: None,
            req_id: "r5".into(),
            client_request_id: "k5".into(),
            thread_id: tid.clone(),
            title: None,
            force: Some(false),
        })
        .await
        .unwrap_err();
    assert_eq!(below_err.reason, "not_allowed");

    // Record a message containing an OpenAI-style secret and a blobs/ path, plus 70% token usage.
    let run_started: LogEvent = serde_json::from_value(json!({
        "type": "run.started",
        "runId": "run-1",
        "inputIds": [],
        "generation": 1
    }))
    .unwrap();
    let user_msg = LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: "run-1".into(),
        item: TurnItem {
            id: "item-u1".into(),
            thread_id: tid.clone(),
            run_id: Some("run-1".into()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 1,
            status: TurnItemStatus::Completed,
            title: None,
            started_at: None,
            completed_at: Some("2026-12-13T00:00:00Z".into()),
            updated_at: "2026-12-13T00:00:00Z".into(),
            body: TurnItemBody::UserMessage {
                created_by: Actor::User,
                creation_source: CreationSource::Web,
                message_id: "msg-u1".into(),
                sender_thread_id: None,
                input_intent: UserMessageInputIntent::TurnStart,
                text: "Fix auth using sk-proj-1234567890abcdefghijklmnop and inspect blobs/internal.txt".into(),
                attachments: Vec::new(),
            },
        },
        engine_locator: None,
        blob: None,
        full_item: None,
    }));
    let run_finished: LogEvent = serde_json::from_value(json!({
        "type": "run.finished",
        "runId": "run-1",
        "outcome": "completed",
        "tokenUsage": {
            "usedTokens": 70000,
            "maxTokens": 100000,
            "lastUsedTokens": 70000
        }
    }))
    .unwrap();
    host.append(&tid, vec![run_started, user_msg, run_finished])
        .unwrap();

    // Card overlay now recommends pre-compaction (>= 65%).
    let overlaid = host.serve_card(host.store().card(&tid).unwrap());
    assert!(overlaid.pre_compaction_recommended);

    // Pre-compact fork now succeeds without force, creates a fresh fork (`engine_ref: None`) with
    // `CheckpointSummary` pending handoff and redacted 9-section summary!
    let forked = host
        .command(ClientFrame::PreCompactFork {
            machine: None,
            req_id: "r6".into(),
            client_request_id: "k6".into(),
            thread_id: tid.clone(),
            title: None,
            force: None,
        })
        .await
        .unwrap();
    let result = forked.pre_compact_fork.expect("pre_compact_fork payload");
    assert_eq!(result.source_thread_id, tid);
    assert!(result.usage_ratio >= 0.65);
    assert!(
        result
            .rendered_markdown
            .contains("## 1. Primary Request and Intent")
    );
    assert!(result.rendered_markdown.contains("## 8. Current Work"));
    assert!(
        !result
            .rendered_markdown
            .contains("sk-proj-1234567890abcdefghijklmnop")
    );
    assert!(!result.rendered_markdown.contains("blobs/internal.txt"));

    let fork_card = host.store().card(&result.thread_id).unwrap();
    assert!(fork_card.engine_ref.is_none());
    assert!(fork_card.handoff_pending.is_some());
    let fork_fold = host.store().fold(&result.thread_id).unwrap();
    assert_eq!(
        fork_fold
            .pending_handoff
            .as_ref()
            .map(|h| h.strategy.clone()),
        Some(HandoffStrategy::CheckpointSummary)
    );

    // Send the first turn on the pre-compaction fork and prove the 9-section checkpoint summary
    // is delivered ONCE (no portable_fork_payload double-injection) and pending_handoff clears.
    let _ = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "r7".into(),
            client_request_id: "k7".into(),
            thread_id: result.thread_id.clone(),
            text: "Continue from checkpoint".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    eventually("fork first turn completed", || {
        host.store()
            .fold(&result.thread_id)
            .map(|f| f.pending_handoff.is_none() && f.counters.runs >= 1)
            .unwrap_or(false)
    })
    .await;
    let fork_turn_texts: Vec<String> = fake
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            goat2_host::engine::fake::FakeCall::Turn {
                thread_id, texts, ..
            } if thread_id == result.thread_id => Some(texts),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        fork_turn_texts.len(),
        1,
        "expected single combined input (no portable_fork double-injection), got: {fork_turn_texts:?}"
    );
    assert!(
        fork_turn_texts[0].contains("## 1. Primary Request and Intent"),
        "missing 9-section checkpoint summary in delivered turn: {}",
        fork_turn_texts[0]
    );
    assert!(
        fork_turn_texts[0].contains("Fix auth"),
        "missing source-thread content in delivered checkpoint summary: {}",
        fork_turn_texts[0]
    );
    assert!(
        fork_turn_texts[0].contains("[redacted-blob]/internal.txt"),
        "missing redacted blob marker from source thread in delivered checkpoint summary: {}",
        fork_turn_texts[0]
    );
    assert!(
        fork_turn_texts[0].contains("Continue from checkpoint"),
        "missing user prompt in delivered turn"
    );
    assert!(
        !fork_turn_texts[0].contains("sk-proj-1234567890abcdefghijklmnop"),
        "secret leaked into delivered handoff turn"
    );

    // Verify MCP extra_dispatch handles `thread.queue.{hold,list}`, `goal.{pause,resume}`,
    // `thread.side_chat.create`, and `thread.pre_compact_fork`.
    let fake_live = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host_mcp = open_host(&tmp.path().join("mcp"), 1, fake_live.clone(), &work_dir).await;
    let started_mcp = host_mcp
        .command(start_thread(
            "m1",
            "mk1",
            "MCP Parent",
            &work_dir,
            Some("active caller"),
        ))
        .await
        .unwrap();
    let mcp_tid = started_mcp.thread_id.unwrap();
    eventually("mcp caller turn active", || {
        fake_live.active_turn(&mcp_tid).is_some()
    })
    .await;
    // Create a child thread, run one quick turn so it has a provider session, then test `goal.pause` + `goal.resume`.
    let child_started = host_mcp
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            machine: None,
            req_id: "m-child".into(),
            client_request_id: "mk-child".into(),
            kind: ThreadKind::Worker,
            title: Some("MCP Goal Child".into()),
            text: Some("init child session".into()),
            attachments: None,
            context_records: None,
            bot_id: None,
            parent: Some(mcp_tid.clone()),
            side_chat_of: None,
            model_selection: Some(test_model()),
            mode: None,
            runtime_mode: None,
            interaction_mode: None,
            cwd: Some(work_dir.display().to_string()),
            project_id: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();
    let child_tid = child_started.thread_id.unwrap();
    eventually("child initial turn active", || {
        fake_live.active_turn(&child_tid).is_some()
    })
    .await;
    fake_live.finish_turn(&child_tid, "initialized");
    eventually("child initial turn finished", || {
        host_mcp
            .runtime_of(&child_tid)
            .and_then(|r| r.active_run)
            .is_none()
    })
    .await;
    let mcp_goal: ProviderGoal = serde_json::from_value(json!({
        "objective": "Verify MCP goal controls",
        "status": "active"
    }))
    .unwrap();
    host_mcp
        .append(
            &child_tid,
            vec![LogEvent::GoalUpdated(GoalUpdated {
                goal: Some(mcp_goal),
            })],
        )
        .unwrap();
    let rt = host_mcp.runtime_of(&mcp_tid).unwrap();
    let caller = Caller {
        thread_id: mcp_tid.clone(),
        run_id: rt.active_run.unwrap(),
        process_generation: rt.process_generation,
        kind: ThreadKind::User,
    };
    let mcp_hold = host_mcp
        .mcp()
        .dispatch_extra(
            &caller,
            "queue.hold",
            json!({ "threadId": mcp_tid, "held": true, "clientRequestId": "mcp-hold-1" }),
        )
        .await;
    assert!(
        matches!(mcp_hold, Some(SurfaceResult::Ok { .. })),
        "unexpected mcp_hold: {mcp_hold:?}"
    );
    let mcp_list = host_mcp
        .mcp()
        .dispatch_extra(&caller, "queue.list", json!({ "threadId": mcp_tid }))
        .await;
    match mcp_list {
        Some(SurfaceResult::Ok { value, .. }) => {
            assert_eq!(value["held"], true);
            assert!(value["queueRevision"].as_u64().unwrap_or(0) > 0);
        }
        other => panic!("unexpected mcp_list: {other:?}"),
    }
    let mcp_pause = host_mcp
        .mcp()
        .dispatch_extra(
            &caller,
            "goal.pause",
            json!({ "threadId": child_tid, "clientRequestId": "mcp-goal-pause-1" }),
        )
        .await;
    assert!(
        matches!(mcp_pause, Some(SurfaceResult::Ok { .. })),
        "unexpected mcp_pause: {mcp_pause:?}"
    );
    assert_eq!(
        host_mcp
            .store()
            .card(&child_tid)
            .unwrap()
            .goal
            .as_ref()
            .map(|g| g.status.clone()),
        Some(ProviderGoalStatus::Paused)
    );
    let mcp_resume = host_mcp
        .mcp()
        .dispatch_extra(
            &caller,
            "goal.resume",
            json!({ "threadId": child_tid, "clientRequestId": "mcp-goal-resume-1" }),
        )
        .await;
    assert!(
        matches!(mcp_resume, Some(SurfaceResult::Ok { .. })),
        "unexpected mcp_resume: {mcp_resume:?}"
    );
    assert_eq!(
        host_mcp
            .store()
            .card(&child_tid)
            .unwrap()
            .goal
            .as_ref()
            .map(|g| g.status.clone()),
        Some(ProviderGoalStatus::Active)
    );
    let mcp_sc = host_mcp
        .mcp()
        .dispatch_extra(
            &caller,
            "thread.side_chat.create",
            json!({ "threadId": mcp_tid, "title": "MCP Side", "clientRequestId": "mcp-sc-1" }),
        )
        .await;
    assert!(
        matches!(mcp_sc, Some(SurfaceResult::Ok { .. })),
        "unexpected mcp_sc: {mcp_sc:?}"
    );
    let mcp_fork = host_mcp
        .mcp()
        .dispatch_extra(
            &caller,
            "thread.pre_compact_fork",
            json!({ "threadId": mcp_tid, "force": true, "clientRequestId": "mcp-fork-1" }),
        )
        .await;
    assert!(
        matches!(mcp_fork, Some(SurfaceResult::Ok { .. })),
        "unexpected mcp_fork: {mcp_fork:?}"
    );

    host_mcp.shutdown().await;
    host.shutdown().await;
}
