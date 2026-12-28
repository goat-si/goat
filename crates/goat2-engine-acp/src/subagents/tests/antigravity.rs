use super::*;

fn started_subagent_items(out: &[EngineEvent]) -> Vec<(String, TurnItem)> {
    out.iter()
        .filter_map(|e| match e {
            EngineEvent::ItemStarted { turn_id, item }
                if matches!(item.body, TurnItemBody::Subagent { .. }) =>
            {
                Some((turn_id.clone(), (**item).clone()))
            }
            _ => None,
        })
        .collect()
}

fn progress_of(item: &TurnItem) -> Option<String> {
    match &item.body {
        TurnItemBody::Subagent { progress, .. } => progress.clone(),
        _ => None,
    }
}

#[test]
fn antigravity_subagents_emit_live_item_started_deduped_and_complete_on_turn_completion() {
    let flavor = crate::agents::antigravity::Antigravity::default();
    assert!(flavor.subagents_complete_on_turn_completion());
    let mut tracker = SubagentTracker::default();
    tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
    tracker.set_session("root");
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-1",
        0,
    );
    let mut out = Vec::new();
    let child_uuid = "f35081eb-9caf-4a72-97e3-0b8a33c7f023";
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        let launch = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_sub_1",
            "title": "Run invoke_subagent",
            "kind": "other",
            "status": "in_progress",
            "rawInput": {"Role": "researcher", "Prompt": "Inspect scripts"}
        });
        assert_eq!(
            tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out),
            ToolRoute::Handled
        );
        let started = started_subagent_items(&out);
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].0, "turn-1");
        assert_eq!(started[0].1.status, TurnItemStatus::Running);
        assert!(started[0].1.completed_at.is_none());
        assert_eq!(started[0].1.title.as_deref(), Some("researcher"));
        assert_eq!(progress_of(&started[0].1), None);

        // Dispatch completes with camelCase conversationId, same visible fields -> no duplicate ItemStarted!
        let dispatched = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_sub_1",
            "status": "completed",
            "rawOutput": format!(
                "Created the following subagent:\n{{\n  \"conversationId\": \"{child_uuid}\"\n}}"
            )
        });
        assert_eq!(
            tracker.root_tool(&flavor, false, &dispatched, &mut turn, &mut out),
            ToolRoute::Handled
        );
        assert_eq!(
            started_subagent_items(&out).len(),
            1,
            "identical running snapshot must not spam duplicate ItemStarted"
        );
        assert!(subagent_items(&out).is_empty());

        // Child tool update updates live progress and re-emits ItemStarted.
        let child_cmd = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": format!("{child_uuid}:call_child_1"),
            "title": "run_command",
            "kind": "execute",
            "status": "in_progress",
            "rawInput": {"command": "ls -la .../scripts"}
        });
        tracker.child_update(&flavor, false, child_uuid, &child_cmd, &mut turn, &mut out);
        let started = started_subagent_items(&out);
        assert_eq!(started.len(), 2);
        assert_eq!(
            progress_of(&started[1].1).as_deref(),
            Some("ls -la .../scripts")
        );
        assert!(started[1].1.completed_at.is_none());
        assert_eq!(started[1].1.id, started[0].1.id);

        // Duplicate tool_call_update with unchanged label does not spam ItemStarted.
        let child_done = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": format!("{child_uuid}:call_child_1"),
            "status": "completed"
        });
        tracker.child_update(&flavor, false, child_uuid, &child_done, &mut turn, &mut out);
        assert_eq!(started_subagent_items(&out).len(), 2);
    }

    // Turn completion transitions remaining Antigravity running subagents to Completed and writes ItemCompleted.
    out.clear();
    tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
    assert!(matches!(
        &out[0],
        EngineEvent::SubagentUpdate {
            subagent_id,
            status: TurnItemStatus::Completed,
            ..
        } if subagent_id == "call_sub_1"
    ));
    let written = subagent_items(&out);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].0, "turn-1");
    assert_eq!(written[0].1.status, TurnItemStatus::Completed);
    assert!(written[0].1.completed_at.is_some());
    assert_eq!(
        progress_of(&written[0].1).as_deref(),
        Some("ls -la .../scripts")
    );
    assert!(
        tracker.subagents.is_empty(),
        "settled Completed subagents must be pruned"
    );

    // Non-Done turn settlement still marks remaining Antigravity running subagents Interrupted.
    let mut projector_2 = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-2",
        2,
    );
    out.clear();
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-2",
            projector: &mut projector_2,
        });
        let launch = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_sub_2",
            "title": "Run invoke_subagent",
            "kind": "other",
            "status": "in_progress",
            "rawInput": {"Role": "reviewer", "Prompt": "Check diff"}
        });
        assert_eq!(
            tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out),
            ToolRoute::Handled
        );
    }
    out.clear();
    tracker.turn_settled(&flavor, "turn-2", false, false, &mut out);
    let written = subagent_items(&out);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].0, "turn-2");
    assert_eq!(written[0].1.status, TurnItemStatus::Interrupted);
    assert!(tracker.subagents.is_empty());
}

#[test]
fn early_child_tool_is_buffered_until_conversation_id_binds() {
    let flavor = crate::agents::antigravity::Antigravity::default();
    let mut tracker = SubagentTracker::default();
    tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
    tracker.set_session("root");
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-1",
        0,
    );
    let mut out = Vec::new();
    let child_uuid_upper = "BCCF2EF6-9CAF-4A72-97E3-0B8A33C7F023";
    let child_uuid_lower = "bccf2ef6-9caf-4a72-97e3-0b8a33c7f023";
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        let launch = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_early_1",
            "title": "Run invoke_subagent",
            "kind": "other",
            "status": "in_progress",
            "rawInput": {"Role": "explorer", "Prompt": "List files"}
        });
        assert_eq!(
            tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out),
            ToolRoute::Handled
        );
        // Child tool arrives before invoke_subagent completes, with uppercase UUID normalized
        // via `subagent_tool_session`.
        let early_tool = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": format!("{child_uuid_upper}:call_99"),
            "title": "ls -la .../scripts",
            "kind": "execute",
            "status": "in_progress"
        });
        let child_session = flavor.subagent_tool_session(&early_tool).unwrap();
        assert_eq!(child_session, child_uuid_lower);
        tracker.child_update(
            &flavor,
            false,
            &child_session,
            &early_tool,
            &mut turn,
            &mut out,
        );
        assert_eq!(started_subagent_items(&out).len(), 1);

        // Unknown child tool never produces any event.
        let unknown_uuid = "11111111-2222-3333-4444-555555555555";
        let unknown_tool = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": format!("{unknown_uuid}:call_ghost"),
            "title": "echo ghost",
            "kind": "execute",
            "status": "in_progress"
        });
        tracker.child_update(
            &flavor,
            false,
            unknown_uuid,
            &unknown_tool,
            &mut turn,
            &mut out,
        );
        assert_eq!(started_subagent_items(&out).len(), 1);

        // Now invoke_subagent completes with mixed-case conversationId -> matches lowercase
        // pending_child entry and replays buffered child tool!
        let dispatched = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_early_1",
            "status": "completed",
            "content": [{
                "type": "content",
                "content": {
                    "type": "text",
                    "text": format!("Created the following subagent:\n{{\"conversationId\": \"{child_uuid_upper}\"}}")
                }
            }]
        });
        assert_eq!(
            tracker.root_tool(&flavor, false, &dispatched, &mut turn, &mut out),
            ToolRoute::Handled
        );
        let started = started_subagent_items(&out);
        assert_eq!(started.len(), 2);
        assert_eq!(
            progress_of(&started[1].1).as_deref(),
            Some("ls -la .../scripts")
        );
    }
    out.clear();
    tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
    let written = subagent_items(&out);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].1.status, TurnItemStatus::Completed);
    assert_eq!(
        progress_of(&written[0].1).as_deref(),
        Some("ls -la .../scripts")
    );
    assert!(
        tracker.pending_child.is_empty(),
        "unclaimed pending_child entries must be cleared on turn_settled"
    );
}

#[test]
fn unclaimed_pending_child_cleared_on_turn_settled_does_not_starve_future_turns() {
    let flavor = crate::agents::antigravity::Antigravity::default();
    let mut tracker = SubagentTracker::default();
    tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
    tracker.set_session("root");
    let mut out = Vec::new();

    // Fill pending_child up to MAX_PENDING_CHILDREN with unclaimed UUIDs in turn-1.
    let mut projector_1 = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-1",
        0,
    );
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector_1,
        });
        for i in 0..MAX_PENDING_CHILDREN {
            let uuid = format!("{i:08x}-2222-3333-4444-555555555555");
            let update = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": format!("{uuid}:call_{i}"),
                "title": format!("orphan {i}"),
                "kind": "execute",
                "status": "in_progress"
            });
            tracker.child_update(&flavor, false, &uuid, &update, &mut turn, &mut out);
        }
        assert_eq!(tracker.pending_child.len(), MAX_PENDING_CHILDREN);
    }
    tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
    assert!(
        tracker.pending_child.is_empty(),
        "turn_settled must clear unclaimed pending_child entries"
    );

    // Turn-2 can still buffer an early child tool and replay it upon binding.
    let mut projector_2 = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-2",
        1,
    );
    out.clear();
    let turn2_uuid = "99999999-2222-3333-4444-555555555555";
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-2",
            projector: &mut projector_2,
        });
        let launch = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_turn2_sub",
            "title": "Run invoke_subagent",
            "kind": "other",
            "status": "in_progress",
            "rawInput": {"Role": "worker", "Prompt": "Run turn-2 task"}
        });
        tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out);
        let early = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": format!("{turn2_uuid}:call_1"),
            "title": "turn-2 child tool",
            "kind": "execute",
            "status": "in_progress"
        });
        tracker.child_update(&flavor, false, turn2_uuid, &early, &mut turn, &mut out);
        let dispatched = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_turn2_sub",
            "status": "completed",
            "rawOutput": {"conversationId": turn2_uuid}
        });
        tracker.root_tool(&flavor, false, &dispatched, &mut turn, &mut out);
        let started = started_subagent_items(&out);
        assert_eq!(started.len(), 2);
        assert_eq!(
            progress_of(&started[1].1).as_deref(),
            Some("turn-2 child tool")
        );
    }
}

#[test]
fn exited_clears_held_and_launch_tools() {
    let flavor = crate::agents::antigravity::Antigravity::default();
    let mut tracker = SubagentTracker::default();
    tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
    tracker.set_session("root");
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-1",
        0,
    );
    let mut out = Vec::new();
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        let launch = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_sub_1",
            "title": "Run invoke_subagent",
            "kind": "other",
            "status": "in_progress",
            "rawInput": {"Role": "worker", "Prompt": "Do work"}
        });
        tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out);
    }
    tracker.held_tools.insert(
        "held-1".into(),
        ToolState {
            tool_call_id: "held-1".into(),
            title: Some("Pending tool".into()),
            status: Some("in_progress".into()),
            ..Default::default()
        },
    );
    tracker.launch_tools.insert("call_sub_1".into());
    tracker.exited(&mut out);
    assert!(
        tracker.held_tools.is_empty(),
        "held_tools must be cleared on exit"
    );
    assert!(
        tracker.launch_tools.is_empty(),
        "launch_tools must be cleared on exit"
    );
}

#[test]
fn detail_for_item_captures_live_and_finished_steps_with_redaction() {
    let flavor = crate::agents::antigravity::Antigravity::default();
    let mut tracker = SubagentTracker::default();
    tracker.configure(ThreadId::new("t-acp"), "antigravity", "antigravity");
    tracker.set_session("root-1");
    let mut projector =
        TurnProjector::new(ThreadId::new("t-acp"), "antigravity", "root-1", "turn-1", 0);
    let mut out = Vec::new();
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        tracker.apply(
            &flavor,
            SubagentUpdate {
                native_task_id: "task-1".into(),
                child_session_id: Some("child-sess-1".into()),
                prompt: "Audit secret-token-abc".into(),
                title: Some("Auditor".into()),
                model: Some("gemini-3-pro".into()),
                status: TurnItemStatus::Running,
                result: None,
            },
            &mut turn,
            &mut out,
        );
        tracker.child_update(
            &flavor,
            true,
            "child-sess-1",
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-1",
                "title": "Read README.md",
                "status": "completed"
            }),
            &mut turn,
            &mut out,
        );
        tracker.child_update(
            &flavor,
            true,
            "child-sess-1",
            &json!({
                "sessionUpdate": "agent_message_chunk",
                "messageId": "m-1",
                "content": { "type": "text", "text": "Checked secret-token-abc safely." }
            }),
            &mut turn,
            &mut out,
        );
    }
    let item_id = "turn-1:subagent:task-1";
    let live_detail = tracker
        .detail_for_item(item_id, &|s| s.replace("secret-token-abc", "[REDACTED]"))
        .expect("live fallback detail");
    assert_eq!(live_detail.model.as_deref(), Some("gemini-3-pro"));
    assert_eq!(live_detail.activity.steps.len(), 3);
    assert!(
        live_detail.activity.steps[0]
            .text
            .as_deref()
            .unwrap()
            .contains("[REDACTED]")
    );
    assert_eq!(
        live_detail.activity.steps[1].tools.as_deref(),
        Some(&["Read README.md".to_string()][..])
    );
    assert!(
        live_detail.activity.steps[2]
            .text
            .as_deref()
            .unwrap()
            .contains("[REDACTED]")
    );
    // Settle and prune: finished_details still serves the detail.
    let mut no_turn: Option<TurnRef<'_>> = None;
    tracker.child_state(
        &flavor,
        "child-sess-1",
        TurnItemStatus::Completed,
        Some("Done".into()),
        &mut no_turn,
        &mut out,
    );
    let settled = tracker
        .detail_for_item(item_id, &|s| s.replace("secret-token-abc", "[REDACTED]"))
        .expect("finished fallback detail");
    assert_eq!(settled.result.as_deref(), Some("Done"));
    assert_eq!(settled.activity.steps.len(), 3);
}
fn agy_tracker() -> SubagentTracker {
    let mut tracker = SubagentTracker::default();
    tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
    tracker.set_session(AGY_ROOT);
    tracker
}

const AGY_ROOT: &str = "7c1d5a3e-2b4f-4c6d-8e9f-0a1b2c3d4e5f";

/// Launch an agy subagent and bind its child session in turn-1.
fn agy_launch(
    flavor: &dyn AcpFlavor,
    tracker: &mut SubagentTracker,
    turn: &mut Option<TurnRef<'_>>,
    call: &str,
    child: &str,
) {
    let mut out = Vec::new();
    for update in [
        json!({"sessionUpdate": "tool_call", "toolCallId": call, "title": "Run invoke_subagent", "kind": "other",
            "status": "in_progress", "rawInput": {"Role": "auditor", "Prompt": "Audit"}}),
        json!({"sessionUpdate": "tool_call_update", "toolCallId": call, "status": "completed",
            "rawOutput": {"conversationId": child}}),
    ] {
        tracker.root_tool(flavor, false, &update, turn, &mut out);
    }
}

fn agy_report(child: &str, message: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": format!("{child}:call_send"), "title": "Run send_message",
        "kind": "other", "status": "completed", "rawInput": {"Recipient": AGY_ROOT, "Message": message}})
}

fn agy_wake(child: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": "call_wake", "title": "Run send_message", "kind": "other",
        "status": "in_progress", "rawInput": {"Recipient": child.to_ascii_uppercase(), "Message": "One more check"}})
}

fn the_due(tracker: &SubagentTracker) -> (String, u64) {
    let due = tracker
        .idle_watch_due("turn-1", i64::MAX, 0)
        .expect("a running child is watched");
    assert_eq!(due.bound.len(), 1, "{due:?}");
    due.bound[0].clone()
}

/// Review P1 (2026-12-11): the idle watch reads a child's record off the lock; a read taken
/// before the child's next wire step or for another turn is stale and never completes the
/// subagent. A fresh read completes it with its report as the result.
#[test]
fn a_stale_idle_read_never_completes_an_antigravity_child() {
    let flavor = crate::agents::antigravity::Antigravity::default();
    let mut tracker = agy_tracker();
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-1",
        0,
    );
    let child = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    let keep = |text: &str| text.to_owned();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    agy_launch(&flavor, &mut tracker, &mut turn, "call_inv", child);
    tracker.child_update(
        &flavor,
        false,
        child,
        &agy_report(child, "Audit complete."),
        &mut turn,
        &mut out,
    );
    let (picked, seen) = the_due(&tracker);
    assert_eq!(picked, child);
    let read = |turn_id, seen_activity| IdleRead {
        turn_id,
        child,
        seen_activity,
        final_response: Some("last answer".into()),
        model: None,
        step_offset: 0,
        stopped: false,
        permanent_stop: false,
    };

    // The child acts again after the read was taken: that read is stale.
    let step = json!({"sessionUpdate": "tool_call", "toolCallId": format!("{child}:call_more"), "title": "view_file",
        "kind": "read", "status": "in_progress"});
    tracker.child_update(&flavor, false, child, &step, &mut turn, &mut out);
    out.clear();
    tracker.child_idle(&flavor, read("turn-1", seen), &keep, &mut turn, &mut out);
    assert!(subagent_items(&out).is_empty(), "{out:?}");

    // A read for another turn does not apply; a fresh one completes it with its report.
    let (_, seen) = the_due(&tracker);
    tracker.child_idle(&flavor, read("turn-2", seen), &keep, &mut turn, &mut out);
    assert!(subagent_items(&out).is_empty(), "{out:?}");
    tracker.child_idle(&flavor, read("turn-1", seen), &keep, &mut turn, &mut out);
    let finished = subagent_items(&out);
    assert_eq!(finished.len(), 1, "{out:?}");
    assert_eq!(finished[0].0, "turn-1");
    assert_eq!(finished[0].1.status, TurnItemStatus::Completed);
    assert_eq!(
        result_of(&finished[0].1).as_deref(),
        Some("Audit complete.")
    );
    assert!(!tracker.blocks_turn("turn-1"));
    assert_eq!(tracker.idle_watch_due("turn-1", i64::MAX, 0), None);
}

/// A child its parent stopped never wakes again: a read saying so ends it as stopped
/// (`Cancelled`) with its report, even when the child acted after the read was taken, and it
/// no longer holds the turn. Only a read for its own turn applies.
#[test]
fn a_stopped_antigravity_child_ends_as_stopped_with_its_report() {
    let flavor = crate::agents::antigravity::Antigravity::default();
    let mut tracker = agy_tracker();
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-1",
        0,
    );
    let child = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    let keep = |text: &str| text.to_owned();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    agy_launch(&flavor, &mut tracker, &mut turn, "call_inv", child);
    tracker.child_update(
        &flavor,
        false,
        child,
        &agy_report(child, "Partial findings."),
        &mut turn,
        &mut out,
    );
    let (_, seen) = the_due(&tracker);
    let step = json!({"sessionUpdate": "tool_call", "toolCallId": format!("{child}:call_more"), "title": "view_file",
        "kind": "read", "status": "in_progress"});
    tracker.child_update(&flavor, false, child, &step, &mut turn, &mut out);
    let read = |turn_id| IdleRead {
        turn_id,
        child,
        seen_activity: seen,
        final_response: None,
        model: None,
        step_offset: u64::MAX,
        stopped: true,
        permanent_stop: true,
    };
    out.clear();
    tracker.child_idle(&flavor, read("turn-2"), &keep, &mut turn, &mut out);
    assert!(subagent_items(&out).is_empty(), "{out:?}");
    tracker.child_idle(&flavor, read("turn-1"), &keep, &mut turn, &mut out);
    let finished = subagent_items(&out);
    assert_eq!(finished.len(), 1, "{out:?}");
    assert_eq!(finished[0].1.status, TurnItemStatus::Cancelled);
    assert_eq!(
        result_of(&finished[0].1).as_deref(),
        Some("Partial findings.")
    );
    assert!(!tracker.blocks_turn("turn-1"));
}

/// Review round 2 (2026-12-11): a message that wakes an agy child must not let the record's
/// old DONE complete it, however long agy takes to start the new work. Only a DONE line written
/// after the wake counts, the report from before the wake is dropped, and a child whose record
/// length cannot be told waits for the turn's end.
#[cfg(unix)]
#[test]
fn a_woken_antigravity_child_completes_only_from_a_record_line_written_after_the_wake() {
    use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
    use crate::agents::antigravity_auth::AntigravityProfile;
    let dir = tempfile::tempdir().unwrap();
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "agy".into(),
                harness_path: None,
                version: Some("1.5.28".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(dir.path(), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(HashMap::new()),
        }),
        ..Default::default()
    };
    let child = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    let logs = dir.path().join(format!(
        "antigravity-acp/brain/{child}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&logs).unwrap();
    let record = logs.join("transcript.jsonl");
    let append = |steps: &[Value]| {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&record)
            .unwrap();
        for step in steps {
            writeln!(file, "{step}").unwrap();
        }
    };
    let done = |text: &str| json!({"type": "PLANNER_RESPONSE", "status": "DONE", "content": text, "tool_calls": []});
    append(&[
        json!({"type": "USER_INPUT", "status": "DONE", "content": "Audit"}),
        done("First answer."),
    ]);

    let mut tracker = agy_tracker();
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-1",
        0,
    );
    let keep = |text: &str| text.to_owned();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    agy_launch(&flavor, &mut tracker, &mut turn, "call_inv", child);
    tracker.child_update(
        &flavor,
        false,
        child,
        &agy_report(child, "First report."),
        &mut turn,
        &mut out,
    );
    // The parent wakes the child before the watch completed it; agy has not written the new
    // input yet, and the quiet window has long passed when the watch reads.
    tracker.root_tool(&flavor, false, &agy_wake(child), &mut turn, &mut out);
    let mut complete = |tracker: &mut SubagentTracker, out: &mut Vec<EngineEvent>| {
        let (picked, seen_activity) = the_due(tracker);
        let idle = flavor
            .subagent_child_idle("root", &picked, &keep)
            .expect("the record's last line is a DONE answer");
        tracker.child_idle(
            &flavor,
            IdleRead {
                turn_id: "turn-1",
                child,
                seen_activity,
                final_response: idle.final_response,
                model: idle.model,
                step_offset: idle.step_offset,
                stopped: false,
                permanent_stop: false,
            },
            &keep,
            &mut turn,
            out,
        );
    };
    out.clear();
    complete(&mut tracker, &mut out);
    assert!(
        subagent_items(&out).is_empty(),
        "the old DONE completed a woken child: {out:?}"
    );

    // The child takes the message, works and answers again: that DONE counts.
    append(&[
        json!({"type": "USER_INPUT", "status": "DONE", "content": "One more check"}),
        done("Second answer."),
    ]);
    complete(&mut tracker, &mut out);
    let finished = subagent_items(&out);
    assert_eq!(finished.len(), 1, "{out:?}");
    assert_eq!(finished[0].1.status, TurnItemStatus::Completed);
    assert_eq!(result_of(&finished[0].1).as_deref(), Some("Second answer."));

    // Without a readable record length the woken child is left to the turn's end.
    let other = "b2c3d4e5-f6a7-4b8c-9d0e-1f2a3b4c5d6e";
    let unknown = crate::agents::antigravity::Antigravity::default();
    agy_launch(&unknown, &mut tracker, &mut turn, "call_inv_2", other);
    tracker.root_tool(&unknown, false, &agy_wake(other), &mut turn, &mut out);
    out.clear();
    let (_, seen_activity) = the_due(&tracker);
    tracker.child_idle(
        &unknown,
        IdleRead {
            turn_id: "turn-1",
            child: other,
            seen_activity,
            final_response: None,
            model: None,
            step_offset: u64::MAX - 1,
            stopped: false,
            permanent_stop: false,
        },
        &keep,
        &mut turn,
        &mut out,
    );
    assert!(subagent_items(&out).is_empty(), "{out:?}");
    tracker.turn_settled(&unknown, "turn-1", true, false, &mut out);
    assert_eq!(
        subagent_items(&out)
            .iter()
            .map(|(_, item)| item.status.clone())
            .collect::<Vec<_>>(),
        vec![TurnItemStatus::Completed]
    );
}
/// Final review P1s (2026-12-11): a child's report is redacted whole before it is cut, so a
/// secret across the cut leaves no prefix; and a child the watch completed reopens (running,
/// result cleared, live again) when the parent wakes it in the same turn, then ends again.
#[test]
fn an_agy_report_is_redacted_before_its_cut_and_a_woken_completed_child_reopens() {
    let flavor = crate::agents::antigravity::Antigravity::default();
    let mut tracker = agy_tracker();
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-1",
        0,
    );
    let child = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    let keep = |text: &str| text.to_owned();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    agy_launch(&flavor, &mut tracker, &mut turn, "call_inv", child);
    // A GitHub token that starts 15 units before the cut: cut first, its prefix would stay.
    let budget = REPORT_MAX_UTF16 - TOOL_OUTPUT_TRUNCATED_MARKER.encode_utf16().count();
    let report = format!("{} github_pat_{}", "x".repeat(budget - 15), "A".repeat(30));
    tracker.child_update(
        &flavor,
        false,
        child,
        &agy_report(child, &report),
        &mut turn,
        &mut out,
    );
    let (_, seen_activity) = the_due(&tracker);
    let read = |seen_activity| IdleRead {
        turn_id: "turn-1",
        child,
        seen_activity,
        final_response: None,
        model: None,
        step_offset: 0,
        stopped: false,
        permanent_stop: false,
    };
    out.clear();
    tracker.child_idle(&flavor, read(seen_activity), &keep, &mut turn, &mut out);
    let finished = subagent_items(&out);
    assert_eq!(finished.len(), 1, "{out:?}");
    let result = result_of(&finished[0].1).expect("the report is the result");
    assert!(
        !result.contains("github_pat_"),
        "a token prefix survived the cut"
    );
    assert!(result.encode_utf16().count() <= REPORT_MAX_UTF16);
    let item_id = finished[0].1.id.clone();

    // The parent wakes the completed child: it runs again, live, without its old result.
    out.clear();
    tracker.root_tool(&flavor, false, &agy_wake(child), &mut turn, &mut out);
    assert!(out.iter().any(|e| matches!(e,
        EngineEvent::SubagentUpdate { subagent_id, status: TurnItemStatus::Running, .. } if subagent_id == "call_inv")));
    let restarted = started_subagent_items(&out);
    assert_eq!(restarted.len(), 1, "{out:?}");
    assert_eq!(restarted[0].1.id, item_id);
    assert_eq!(restarted[0].1.status, TurnItemStatus::Running);
    assert_eq!(result_of(&restarted[0].1), None);
    assert!(tracker.blocks_turn("turn-1"));
    // Its record length is unknown here, so no idle read completes it; the turn's end does.
    let (_, seen_activity) = the_due(&tracker);
    out.clear();
    tracker.child_idle(&flavor, read(seen_activity), &keep, &mut turn, &mut out);
    assert!(subagent_items(&out).is_empty(), "{out:?}");
    tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
    let ended = subagent_items(&out);
    assert_eq!(ended.len(), 1, "{out:?}");
    assert_eq!(ended[0].1.id, item_id);
    assert_eq!(ended[0].1.status, TurnItemStatus::Completed);
}

#[cfg(unix)]
#[test]
fn unbound_subagent_is_watched_and_honors_pre_discovery_wake_floor_and_preexisting_exclusion() {
    use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
    use crate::agents::antigravity_auth::AntigravityProfile;
    let dir = tempfile::tempdir().unwrap();
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "agy".into(),
                harness_path: None,
                version: Some("1.5.28".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(dir.path(), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(HashMap::new()),
        }),
        ..Default::default()
    };
    let stale = "00000001-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    let child = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
    let logs = dir.path().join(format!(
        "antigravity-acp/brain/{child}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&logs).unwrap();
    let record = logs.join("transcript.jsonl");
    let first_line = format!(
        "{}\n",
        json!({"type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high", "content": "Round 1.", "tool_calls": []})
    );
    std::fs::write(&record, &first_line).unwrap();
    let floor = first_line.len() as u64;

    let mut tracker = agy_tracker();
    tracker.record_preexisting_children(HashSet::from([stale.to_owned()]));
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "root",
        "turn-1",
        0,
    );
    let keep = |text: &str| text.to_owned();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    // Launch invoke_subagent with NO rawOutput/conversationId (real agy wire shape).
    let launch = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "call_inv_unbound",
        "title": "Run invoke_subagent",
        "kind": "other",
        "status": "in_progress",
        "rawInput": {"Role": "Auditor", "Prompt": "Audit diff"}
    });
    assert_eq!(
        tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out),
        ToolRoute::Handled
    );
    let dispatched = json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "call_inv_unbound",
        "status": "completed"
    });
    assert_eq!(
        tracker.root_tool(&flavor, false, &dispatched, &mut turn, &mut out),
        ToolRoute::Handled
    );

    let due = tracker
        .idle_watch_due("turn-1", i64::MAX, 0)
        .expect("unbound subagent must still arm the idle watch");
    assert!(due.bound.is_empty());
    assert_eq!(due.unbound.len(), 1);
    assert_eq!(due.unbound[0].native_task_id, "call_inv_unbound");
    assert_eq!(due.unbound[0].role, "Auditor");
    assert!(due.excluded_children.contains(stale));
    let seen_before_wake = due.unbound[0].seen_activity;

    // Preexisting stale child id is refused even if handed to bind_discovered_child.
    assert!(!tracker.bind_discovered_child(
        &flavor,
        "turn-1",
        "call_inv_unbound",
        stale,
        &mut turn,
        &mut out,
    ));

    // Parent wakes `child` with `send_message` BEFORE disk discovery finishes binding it.
    tracker.root_tool(&flavor, false, &agy_wake(child), &mut turn, &mut out);

    // Now disk discovery binds `child`, then tries to apply the stale pre-wake DONE read.
    assert!(tracker.bind_discovered_child(
        &flavor,
        "turn-1",
        "call_inv_unbound",
        child,
        &mut turn,
        &mut out,
    ));
    out.clear();
    tracker.child_idle(
        &flavor,
        IdleRead {
            turn_id: "turn-1",
            child,
            seen_activity: seen_before_wake,
            final_response: Some("Round 1.".into()),
            model: Some("gemini-4-neon-high".into()),
            step_offset: 0,
            stopped: false,
            permanent_stop: false,
        },
        &keep,
        &mut turn,
        &mut out,
    );
    assert!(
        subagent_items(&out).is_empty(),
        "stale pre-wake DONE must not complete a child woken before discovery: {out:?}"
    );

    // A non-permanent CANCELED read with stale activity or offset < floor is ALSO rejected (P2-1).
    tracker.child_idle(
        &flavor,
        IdleRead {
            turn_id: "turn-1",
            child,
            seen_activity: seen_before_wake,
            final_response: None,
            model: None,
            step_offset: 0,
            stopped: true,
            permanent_stop: false,
        },
        &keep,
        &mut turn,
        &mut out,
    );
    assert!(
        subagent_items(&out).is_empty(),
        "non-permanent transcript CANCELED must respect seen_activity/idle_floor: {out:?}"
    );

    // Even a fresh activity count with an old step_offset (< floor) is rejected.
    let (_, seen_after_wake) = the_due(&tracker);
    tracker.child_idle(
        &flavor,
        IdleRead {
            turn_id: "turn-1",
            child,
            seen_activity: seen_after_wake,
            final_response: Some("Round 1.".into()),
            model: Some("gemini-4-neon-high".into()),
            step_offset: floor.saturating_sub(1),
            stopped: false,
            permanent_stop: false,
        },
        &keep,
        &mut turn,
        &mut out,
    );
    assert!(subagent_items(&out).is_empty(), "{out:?}");

    // A new DONE line written at or after `floor` completes with model and result.
    tracker.child_idle(
        &flavor,
        IdleRead {
            turn_id: "turn-1",
            child,
            seen_activity: seen_after_wake,
            final_response: Some("Round 2 complete.".into()),
            model: Some("gemini-4-neon-high".into()),
            step_offset: floor,
            stopped: false,
            permanent_stop: false,
        },
        &keep,
        &mut turn,
        &mut out,
    );
    let finished = subagent_items(&out);
    assert_eq!(finished.len(), 1, "{out:?}");
    assert_eq!(finished[0].1.status, TurnItemStatus::Completed);
    match &finished[0].1.body {
        TurnItemBody::Subagent {
            child_session_id,
            model,
            result,
            ..
        } => {
            assert_eq!(child_session_id.as_deref(), Some(child));
            assert_eq!(model.as_deref(), Some("gemini-4-neon-high"));
            assert_eq!(result.as_deref(), Some("Round 2 complete."));
        }
        other => panic!("expected Subagent body, got {other:?}"),
    }

    // P1-2: a late wire child_session_id binding (via `apply`) ALSO consumes `pending_wakes`, and
    // a buffered peer `send_message` replayed on `bind` wakes its target.
    let peer_a = "c3d4e5f6-a7b8-4c9d-0e1f-2a3b4c5d6e7f";
    let peer_b = "d4e5f6a7-b8c9-4d0e-1f2a-3b4c5d6e7f80";
    let logs_b = dir.path().join(format!(
        "antigravity-acp/brain/{peer_b}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&logs_b).unwrap();
    let rec_b = logs_b.join("transcript.jsonl");
    std::fs::write(&rec_b, &first_line).unwrap();
    let launch_b = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "call_inv_b",
        "title": "Run invoke_subagent",
        "kind": "other",
        "status": "in_progress",
        "rawInput": {"Role": "PeerB", "Prompt": "B"}
    });
    assert_eq!(
        tracker.root_tool(&flavor, false, &launch_b, &mut turn, &mut out),
        ToolRoute::Handled
    );
    // Parent wakes `peer_b` BEFORE wire rawOutput binds `peer_b`.
    tracker.root_tool(&flavor, false, &agy_wake(peer_b), &mut turn, &mut out);
    // Wire rawOutput now binds `peer_b` through `apply` -> `bind`: wake floor MUST apply!
    let bind_b = json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "call_inv_b",
        "status": "completed",
        "rawOutput": format!("Created:\n{{\"conversationId\": \"{peer_b}\"}}")
    });
    assert_eq!(
        tracker.root_tool(&flavor, false, &bind_b, &mut turn, &mut out),
        ToolRoute::Handled
    );
    let (_, seen_b) = the_due(&tracker);
    out.clear();
    tracker.child_idle(
        &flavor,
        IdleRead {
            turn_id: "turn-1",
            child: peer_b,
            seen_activity: seen_b,
            final_response: Some("Old".into()),
            model: None,
            step_offset: 0,
            stopped: false,
            permanent_stop: false,
        },
        &keep,
        &mut turn,
        &mut out,
    );
    assert!(
        subagent_items(&out).is_empty(),
        "wire bind must honor pending_wakes floor: {out:?}"
    );

    // P1-3: Buffered peer `send_message` from unbound `peer_a` targeting `peer_b` captures
    // `peer_b`'s wake floor on ARRIVAL (not later when `peer_a` binds). Even if `peer_b`
    // finishes its new work BEFORE `peer_a` binds, `peer_b`'s new DONE (>= arrival floor) must
    // still complete `peer_b`!
    let early_peer_send = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": format!("{peer_a}:call_msg_b"),
        "title": "Run send_message",
        "kind": "other",
        "status": "in_progress",
        "rawInput": {"Recipient": peer_b, "Message": "check again"}
    });
    tracker.child_update(
        &flavor,
        false,
        peer_a,
        &early_peer_send,
        &mut turn,
        &mut out,
    );
    let due_after_arrival = tracker
        .idle_watch_due("turn-1", i64::MAX, 0)
        .expect("peer_b watched");
    let seen_b_after_wake = due_after_arrival
        .bound
        .iter()
        .find(|(c, _)| c == peer_b)
        .map(|(_, a)| *a)
        .expect("peer_b is bound");
    assert!(
        seen_b_after_wake > seen_b,
        "buffered peer send_message must wake recipient immediately on frame arrival"
    );
    // `peer_b` finishes its new work BEFORE `peer_a` binds: write Round 2 starting at `floor`.
    let second_line = format!(
        "{}\n",
        json!({"type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high", "content": "Peer B Round 2.", "tool_calls": []})
    );
    std::fs::write(&rec_b, format!("{first_line}{second_line}")).unwrap();

    // NOW `peer_a` binds (replaying `early_peer_send`) AND receives a status-only completion
    // `tool_call_update` for that same `call_msg_b`: neither replay nor the post-bind status
    // update may re-wake `peer_b` or advance `peer_b`'s floor past `floor` (Round 2 P1-2).
    let launch_a = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "call_inv_a",
        "title": "Run invoke_subagent",
        "kind": "other",
        "status": "completed",
        "rawInput": {"Role": "PeerA", "Prompt": "A"},
        "rawOutput": format!("Created:\n{{\"conversationId\": \"{peer_a}\"}}")
    });
    tracker.root_tool(&flavor, false, &launch_a, &mut turn, &mut out);
    let post_bind_status_update = json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": format!("{peer_a}:call_msg_b"),
        "status": "completed"
    });
    tracker.child_update(
        &flavor,
        false,
        peer_a,
        &post_bind_status_update,
        &mut turn,
        &mut out,
    );
    // Old pre-wake DONE (offset 0 < floor) is STILL rejected.
    out.clear();
    tracker.child_idle(
        &flavor,
        IdleRead {
            turn_id: "turn-1",
            child: peer_b,
            seen_activity: seen_b_after_wake,
            final_response: Some("Round 1.".into()),
            model: None,
            step_offset: 0,
            stopped: false,
            permanent_stop: false,
        },
        &keep,
        &mut turn,
        &mut out,
    );
    assert!(
        subagent_items(&out).is_empty(),
        "pre-wake DONE must remain rejected after sender binds"
    );
    // Round 2 DONE (offset == floor, written before sender bound) MUST complete `peer_b`!
    tracker.child_idle(
        &flavor,
        IdleRead {
            turn_id: "turn-1",
            child: peer_b,
            seen_activity: seen_b_after_wake,
            final_response: Some("Peer B Round 2.".into()),
            model: Some("gemini-4-neon-high".into()),
            step_offset: floor,
            stopped: false,
            permanent_stop: false,
        },
        &keep,
        &mut turn,
        &mut out,
    );
    let finished_b = subagent_items(&out);
    assert_eq!(
        finished_b.len(),
        1,
        "recipient work finished before sender bound must complete cleanly: {out:?}"
    );
    assert_eq!(finished_b[0].1.status, TurnItemStatus::Completed);
    assert_eq!(
        result_of(&finished_b[0].1).as_deref(),
        Some("Peer B Round 2.")
    );

    // P1-2: `unbound_lookup_for_item` includes ALL active unbound siblings in the turn so detail
    // lookup preserves sibling ambiguity.
    for (call_id, prompt) in [("call_sib_a", "Audit"), ("call_sib_b", "Audit module B")] {
        let launch_sib = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": call_id,
            "title": "Run invoke_subagent",
            "kind": "other",
            "status": "completed",
            "rawInput": {"Role": "SibRole", "Prompt": prompt}
        });
        tracker.root_tool(&flavor, false, &launch_sib, &mut turn, &mut out);
    }
    let (target_id, siblings, _) = tracker
        .unbound_lookup_for_item("turn-1:subagent:call_sib_a")
        .expect("unbound lookup present");
    assert_eq!(target_id, "call_sib_a");
    let sib_ids: Vec<&str> = siblings.iter().map(|s| s.native_task_id.as_str()).collect();
    assert!(sib_ids.contains(&"call_sib_a"), "{sib_ids:?}");
    assert!(sib_ids.contains(&"call_sib_b"), "{sib_ids:?}");

    // P1-5: Wire-derived models containing session or shared-pattern secrets are redacted in
    // `apply`, `child_idle`, and `detail_for_item`.
    let secret_tok = "tok-super-secret-12345678";
    let redaction =
        std::sync::Arc::new(crate::tool_redaction::ToolRedaction::new(secret_tok, None));
    tracker.set_redaction(std::sync::Arc::clone(&redaction));
    let secret_child = "e5f6a7b8-c9d0-4e1f-2a3b-4c5d6e7f8091";
    out.clear();
    tracker.apply(
        &flavor,
        SubagentUpdate {
            native_task_id: "call_secret_model".into(),
            child_session_id: Some(secret_child.into()),
            prompt: "check".into(),
            title: Some("ModelAudit".into()),
            model: Some(format!("m-{secret_tok}-github_pat_{}", "Z".repeat(30))),
            status: TurnItemStatus::Running,
            result: None,
        },
        &mut turn,
        &mut out,
    );
    let detail = tracker
        .detail_for_item("turn-1:subagent:call_secret_model", &|t| {
            redaction.replace_all(t)
        })
        .expect("detail present");
    let detail_model = detail.model.as_deref().unwrap_or_default();
    assert!(!detail_model.contains(secret_tok), "{detail_model}");
    assert!(!detail_model.contains("github_pat_"), "{detail_model}");
    let (_, seen_secret) = tracker
        .idle_watch_due("turn-1", i64::MAX, 0)
        .unwrap()
        .bound
        .into_iter()
        .find(|(c, _)| c == secret_child)
        .unwrap();
    out.clear();
    tracker.child_idle(
        &flavor,
        IdleRead {
            turn_id: "turn-1",
            child: secret_child,
            seen_activity: seen_secret,
            final_response: Some("ok".into()),
            model: Some("gemini-4-neon-high".into()),
            step_offset: 0,
            stopped: false,
            permanent_stop: false,
        },
        &|t| redaction.replace_all(t),
        &mut turn,
        &mut out,
    );
    let finished_secret = subagent_items(&out);
    assert_eq!(finished_secret.len(), 1);
    if let TurnItemBody::Subagent { model, .. } = &finished_secret[0].1.body {
        let m = model.as_deref().unwrap_or_default();
        assert!(!m.contains(secret_tok), "{m}");
        assert!(!m.contains("github_pat_"), "{m}");
    } else {
        panic!("expected Subagent body");
    }
}

/// A native `run_workflow` call is one row: dispatched with a child it runs until that child ends,
/// and without one the call's own end is the workflow's.
#[test]
fn antigravity_workflows_are_tracked_as_child_work() {
    const CHILD: &str = "f35081eb-9caf-4a72-97e3-0b8a33c7f023";
    let flavor = crate::agents::antigravity::Antigravity::default();
    let mut tracker = SubagentTracker::default();
    tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
    tracker.set_session("root");
    let mut projector = projector();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    let mut out = Vec::new();
    let mut feed = |tracker: &mut SubagentTracker, update: Value, out: &mut Vec<EngineEvent>| {
        assert_eq!(
            tracker.root_tool(&flavor, false, &update, &mut turn, out),
            ToolRoute::Handled,
            "{update}"
        );
    };
    let call = |id: &str| {
        json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": "Run run_workflow",
            "kind": "other", "status": "in_progress",
            "rawInput": {"Name": "release-check", "Prompt": "Check the release"}})
    };
    feed(&mut tracker, call("wf-1"), &mut out);
    let started = started_subagent_items(&out);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].1.title.as_deref(), Some("release-check"));
    feed(
        &mut tracker,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "wf-1", "status": "completed",
            "rawOutput": {"conversationId": CHILD}}),
        &mut out,
    );
    assert!(subagent_items(&out).is_empty(), "its child still runs");
    assert_eq!(tracker.running_children("turn-1"), [CHILD.to_owned()]);

    out.clear();
    feed(&mut tracker, call("wf-2"), &mut out);
    feed(
        &mut tracker,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "wf-2", "status": "completed",
            "rawOutput": "All checks passed."}),
        &mut out,
    );
    let done = subagent_items(&out);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].1.status, TurnItemStatus::Completed);
    assert_eq!(result_of(&done[0].1).as_deref(), Some("All checks passed."));

    // An MCP tool of the same name is not the agent's.
    let mut mcp = call("wf-3");
    mcp["_meta"] = json!({"is_mcp_tool_call": true});
    assert!(matches!(
        tracker.root_tool(&flavor, false, &mcp, &mut turn, &mut out),
        ToolRoute::Project(_)
    ));
}
