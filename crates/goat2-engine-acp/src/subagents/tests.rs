mod antigravity;
mod images;

use super::*;
use crate::flavor::LaunchCommand;
use crate::registry::RegistryAgentFlavor;

fn tracker() -> SubagentTracker {
    let mut tracker = SubagentTracker::default();
    tracker.configure(ThreadId::new("thread-1"), "acpRegistry", "registry");
    tracker.set_session("root");
    tracker
}

fn flavor(agent: &str) -> RegistryAgentFlavor {
    RegistryAgentFlavor::new(
        agent,
        LaunchCommand::new("agent", Vec::<String>::new()),
        false,
    )
}

fn projector() -> TurnProjector {
    TurnProjector::new(
        ThreadId::new("thread-1"),
        "acpRegistry",
        "root",
        "turn-1",
        0,
    )
}

fn subagent_items(out: &[EngineEvent]) -> Vec<(String, TurnItem)> {
    out.iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { turn_id, item, .. }
                if matches!(item.body, TurnItemBody::Subagent { .. }) =>
            {
                Some((turn_id.clone(), (**item).clone()))
            }
            _ => None,
        })
        .collect()
}

fn result_of(item: &TurnItem) -> Option<String> {
    match &item.body {
        TurnItemBody::Subagent { result, .. } => result.clone(),
        _ => None,
    }
}

/// v1 claudeAcp.ts + adapter.ts:2335-2404, 2519-2526 (negotiated ACP v2).
#[test]
fn claude_v2_child_sessions_drive_the_subagent() {
    let flavor = flavor("claude-acp");
    let mut tracker = tracker();
    let mut projector = projector();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    let pending = json!({"sessionUpdate": "tool_call", "toolCallId": "toolu_1", "name": "Agent", "status": "pending"});
    assert_eq!(
        tracker.root_tool(&flavor, true, &pending, &mut turn, &mut out),
        ToolRoute::Handled
    );
    assert!(out.is_empty(), "a provisional Agent call is held");
    let input = json!({"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "in_progress", "rawInput": {"prompt": "find bugs", "description": "Bug hunt"}});
    assert_eq!(
        tracker.root_tool(&flavor, true, &input, &mut turn, &mut out),
        ToolRoute::Handled
    );
    assert!(
        matches!(
            &out[..],
            [
                EngineEvent::SubagentUpdate {
                    subagent_id,
                    status: TurnItemStatus::Running,
                    turn_id: Some(t),
                    ..
                },
                EngineEvent::ItemStarted { turn_id, item }
            ] if subagent_id == "toolu_1"
                && t == "turn-1"
                && turn_id == "turn-1"
                && item.status == TurnItemStatus::Running
                && item.completed_at.is_none()
                && matches!(&item.body, TurnItemBody::Subagent { subagent_id, .. } if subagent_id == "toolu_1")
        ),
        "{out:?}"
    );
    // The child replies before its delegation names it: buffered, then replayed on binding.
    let reply = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "found 2 bugs"}});
    tracker.child_update(&flavor, true, "child-s", &reply, &mut turn, &mut out);
    let delegation = json!({"sessionId": "child-s", "update": {"sessionUpdate": "session_message", "messageId": "toolu_1", "senderSessionId": "root", "content": [{"type": "text", "text": "find bugs"}]}});
    let event = flavor.extract_subagent_session_event(&delegation).unwrap();
    tracker.session_event(&flavor, event, &mut turn, &mut out);
    let idle = json!({"sessionId": "root", "update": {"sessionUpdate": "subagent_update", "sessionId": "child-s", "state": {"state": "idle", "stopReason": "end_turn"}}});
    let event = flavor.extract_subagent_session_event(&idle).unwrap();
    tracker.session_event(&flavor, event, &mut turn, &mut out);
    let written = subagent_items(&out);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].0, "turn-1");
    assert_eq!(written[0].1.status, TurnItemStatus::Completed);
    assert_eq!(result_of(&written[0].1).as_deref(), Some("found 2 bugs"));
    // G25 2C: the item carries the agent's child session and the run's length, and the
    // session can name the child for a transcript read (child id never taken from the item).
    assert!(
        matches!(&written[0].1.body, TurnItemBody::Subagent { child_session_id: Some(child), duration_ms: Some(_), .. } if child == "child-s"),
        "{:?}",
        written[0].1.body
    );
    assert_eq!(
        tracker
            .child_session_of_item(written[0].1.id.as_str())
            .as_deref(),
        Some("child-s")
    );
    // The tool's own completion repeats the same status: nothing new is written.
    let done = json!({"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "completed"});
    assert_eq!(
        tracker.root_tool(&flavor, true, &done, &mut turn, &mut out),
        ToolRoute::Handled
    );
    assert_eq!(subagent_items(&out).len(), 1);
    // Pruned once written: the finished child stays nameable for its transcript.
    assert_eq!(
        tracker
            .child_session_of_item("turn-1:subagent:toolu_1")
            .as_deref(),
        Some("child-s")
    );

    // On ACP v1 the same call is an ordinary tool (v1 adapter.ts:465-468).
    let mut v1 = SubagentTracker::default();
    let mut v1_projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "acpRegistry",
        "root",
        "turn-1",
        0,
    );
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut v1_projector,
    });
    assert!(matches!(
        v1.root_tool(&flavor, false, &input, &mut turn, &mut out),
        ToolRoute::Project(_)
    ));
}

/// v1 adapter.ts:3741-3775, 4675-4725, 4833-4851.
#[test]
fn background_subagents_outlive_a_completed_turn_only() {
    let flavor = flavor("github-copilot-cli");
    let launch = |id: &str| {
        json!({"sessionUpdate": "tool_call", "toolCallId": id, "status": "completed",
        "rawInput": {"agent_type": "explore", "prompt": "map", "mode": "background"}})
    };
    let mut tracker = tracker();
    let mut out = Vec::new();
    let mut projector = projector();
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        tracker.root_tool(&flavor, false, &launch("task-1"), &mut turn, &mut out);
    }
    out.clear();
    tracker.release_held_tools(&mut projector);
    assert!(
        projector.tool("task-1").is_none(),
        "the launch never becomes a tool"
    );
    tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
    assert!(
        out.is_empty(),
        "a completed turn leaves background agents running"
    );
    tracker.finish(
        &flavor,
        "copilot-task:task-1",
        TurnItemStatus::Completed,
        Some("mapped".into()),
        &mut None,
        &mut out,
    );
    assert!(matches!(
        &out[0],
        EngineEvent::SubagentUpdate {
            turn_id: None,
            status: TurnItemStatus::Completed,
            ..
        }
    ));
    let written = subagent_items(&out);
    assert_eq!(
        written[0].0, "turn-1",
        "written into the turn that started it"
    );
    assert_eq!(result_of(&written[0].1).as_deref(), Some("mapped"));
    // A second finish of a finished subagent changes nothing.
    out.clear();
    tracker.finish(
        &flavor,
        "copilot-task:task-1",
        TurnItemStatus::Failed,
        None,
        &mut None,
        &mut out,
    );
    assert!(out.is_empty());

    // An interrupted turn interrupts its running subagents; the process end interrupts the rest.
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "acpRegistry",
        "root",
        "turn-2",
        5,
    );
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-2",
            projector: &mut projector,
        });
        tracker.root_tool(&flavor, false, &launch("task-2"), &mut turn, &mut out);
    }
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "acpRegistry",
        "root",
        "turn-3",
        9,
    );
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-3",
            projector: &mut projector,
        });
        tracker.root_tool(&flavor, false, &launch("task-3"), &mut turn, &mut out);
    }
    out.clear();
    tracker.turn_settled(&flavor, "turn-2", false, false, &mut out);
    let written = subagent_items(&out);
    assert_eq!(written.len(), 1);
    assert_eq!(
        (written[0].0.as_str(), written[0].1.status.clone()),
        ("turn-2", TurnItemStatus::Interrupted)
    );
    out.clear();
    tracker.exited(&mut out);
    let written = subagent_items(&out);
    assert_eq!(written.len(), 1);
    assert_eq!(
        (written[0].0.as_str(), written[0].1.status.clone()),
        ("turn-3", TurnItemStatus::Interrupted)
    );
}

/// v1 adapter.ts:6544-6556, 4640-4670, 7874-7900 (Grok `preserveRuntimeOnSettledInterrupt`): a
/// turn interrupted while the agent keeps running writes its subagents as interrupted, and their
/// later end only updates their status.
#[test]
fn subagents_of_a_kept_running_turn_end_quietly() {
    let flavor = crate::agents::grok::Grok::default();
    let mut tracker = tracker();
    let mut projector = projector();
    let mut out = Vec::new();
    let child = "11111111-2222-3333-4444-555555555555";
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        let spawn = json!({"sessionUpdate": "tool_call", "toolCallId": "spawn-1", "title": "Task",
            "status": "completed", "rawInput": {"prompt": "Count the files", "description": "File counter"},
            "rawOutput": {"text": format!("Subagent started in background.\nsubagent_id: {child}")}});
        assert_eq!(
            tracker.root_tool(&flavor, false, &spawn, &mut turn, &mut out),
            ToolRoute::Handled
        );
    }
    assert!(tracker.blocks_turn("turn-1"));
    out.clear();
    tracker.turn_settled(&flavor, "turn-1", false, true, &mut out);
    let written = subagent_items(&out);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].1.status, TurnItemStatus::Interrupted);
    out.clear();
    tracker.injected_user_text(
        &flavor,
        &format!("Background subagent {child} (File counter) completed successfully"),
        &mut None,
        &mut out,
    );
    assert!(matches!(
        &out[..],
        [EngineEvent::SubagentUpdate {
            turn_id: None,
            status: TurnItemStatus::Completed,
            ..
        }]
    ));
    out.clear();
    tracker.exited(&mut out);
    assert!(out.is_empty(), "an ended subagent is not interrupted again");
}

fn devin_tool(id: &str, key: &str, agent: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": id, "status": "completed",
        "_meta": {key: {"agentId": agent, "task": "look", "title": "Look", "summary": "done"}}})
}

/// Start a Devin subagent `a1` on tool `start-1` in turn-1 and settle the turn.
fn devin_turn_one(
    tracker: &mut SubagentTracker,
    flavor: &RegistryAgentFlavor,
    completed: bool,
    out: &mut Vec<EngineEvent>,
) {
    let mut projector = projector();
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        let start = devin_tool("start-1", "cognition.ai/subagent_started", "a1");
        tracker.root_tool(flavor, false, &start, &mut turn, out);
    }
    tracker.release_held_tools(&mut projector);
    tracker.turn_settled(flavor, "turn-1", completed, false, out);
}

/// P3-R running tool rows: a held provisional tool (v1 adapter.ts:2519-2526 projects nothing
/// for it) never shows as running; released when its turn ends, it is written with the
/// turn's status under its tool id only.
#[test]
fn a_held_tool_never_starts_and_closes_with_its_turn() {
    let flavor = flavor("claude-acp");
    let mut tracker = tracker();
    let mut projector = projector();
    let mut out = Vec::new();
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        let pending = json!({"sessionUpdate": "tool_call", "toolCallId": "toolu_9", "name": "Agent", "status": "pending"});
        assert_eq!(
            tracker.root_tool(&flavor, true, &pending, &mut turn, &mut out),
            ToolRoute::Handled
        );
    }
    tracker.release_held_tools(&mut projector);
    projector.finish(TurnItemStatus::Interrupted, &mut out);
    assert!(
        !out.iter()
            .any(|e| matches!(e, EngineEvent::ItemStarted { .. })),
        "{out:?}"
    );
    let closed: Vec<_> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some((item.id.as_str(), &item.status)),
            _ => None,
        })
        .collect();
    assert_eq!(
        closed,
        vec![("turn-1:tool:toolu_9", &TurnItemStatus::Interrupted)]
    );
}

/// v1 adapter.ts:3741-3775 only updates a carried-over subagent's status after the turn; the
/// report's tool never reaches a later turn (round 7 part 3.1).
#[test]
fn a_report_between_turns_is_not_a_tool_of_the_next_turn() {
    let flavor = flavor("devin");
    let mut tracker = tracker();
    let mut out = Vec::new();
    devin_turn_one(&mut tracker, &flavor, true, &mut out);
    for (tool, agent) in [("done-1", "a1"), ("done-2", "ghost")] {
        let done = devin_tool(tool, "cognition.ai/subagent_completed", agent);
        assert_eq!(
            tracker.root_tool(&flavor, false, &done, &mut None, &mut out),
            ToolRoute::Handled
        );
    }
    let mut next = TurnProjector::new(
        ThreadId::new("thread-1"),
        "acpRegistry",
        "root",
        "turn-2",
        3,
    );
    tracker.release_held_tools(&mut next);
    assert!(next.tool("done-1").is_none(), "turn-2 got tool done-1");
    assert!(next.tool("done-2").is_none(), "turn-2 got tool done-2");
}

/// v1 updateCarryoverSubagentStatus (adapter.ts:4664-4666) refuses a change once the status
/// is no longer running or pending: a late completion does not rewrite an interrupted
/// subagent (round 7 part 3.2).
#[test]
fn a_late_report_does_not_rewrite_an_interrupted_subagent() {
    let flavor = flavor("devin");
    let mut tracker = tracker();
    let mut out = Vec::new();
    devin_turn_one(&mut tracker, &flavor, false, &mut out);
    let written = subagent_items(&out);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].1.status, TurnItemStatus::Interrupted);
    out.clear();
    let done = devin_tool("done-1", "cognition.ai/subagent_completed", "a1");
    tracker.root_tool(&flavor, false, &done, &mut None, &mut out);
    assert!(
        subagent_items(&out).is_empty(),
        "a late completion rewrote the interrupted subagent: {out:?}"
    );
}

/// Ended and written subagents and the turn's launch ids are forgotten once their turn has
/// settled; a carried-over subagent stays until it ends (round 7 part 3.5).
#[test]
fn ended_subagents_are_forgotten_after_their_turn() {
    let flavor = flavor("devin");
    let mut tracker = tracker();
    let mut out = Vec::new();
    devin_turn_one(&mut tracker, &flavor, true, &mut out);
    assert_eq!(
        tracker.subagents.len(),
        1,
        "the running subagent carries over"
    );
    assert!(tracker.launch_tools.is_empty());
    let done = devin_tool("done-1", "cognition.ai/subagent_completed", "a1");
    tracker.root_tool(&flavor, false, &done, &mut None, &mut out);
    assert_eq!(subagent_items(&out).len(), 1);
    assert!(tracker.subagents.is_empty());
    assert!(tracker.held_tools.is_empty());
}

/// v1 adapter.ts:1816-1822: hydration without a known launch does not create a subagent.
#[test]
fn hydration_only_reports_are_ignored() {
    let flavor = flavor("devin");
    let mut tracker = tracker();
    let mut projector = projector();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    let completed = json!({"sessionUpdate": "tool_call", "toolCallId": "x", "status": "completed",
        "_meta": {"cognition.ai/subagent_completed": {"agentId": "ghost", "summary": "?"}}});
    assert_eq!(
        tracker.root_tool(&flavor, false, &completed, &mut turn, &mut out),
        ToolRoute::Handled
    );
    assert!(out.is_empty());
}

/// Final review finding 8 (v1 adapter.ts:2298-2333): a carried-over subagent's reply that
/// arrives after its turn completed is kept, so its later end carries the reply.
#[test]
fn carryover_child_reply_after_the_turn_is_kept() {
    let flavor = flavor("claude-acp");
    let mut tracker = tracker();
    let mut projector = projector();
    let mut out = Vec::new();
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        let launch = json!({"sessionUpdate": "tool_call", "toolCallId": "toolu_1", "name": "Agent", "status": "in_progress", "rawInput": {"prompt": "find bugs", "description": "Bug hunt"}});
        tracker.root_tool(&flavor, true, &launch, &mut turn, &mut out);
        let delegation = json!({"sessionId": "child-s", "update": {"sessionUpdate": "session_message", "messageId": "toolu_1", "senderSessionId": "root", "content": [{"type": "text", "text": "find bugs"}]}});
        let event = flavor.extract_subagent_session_event(&delegation).unwrap();
        tracker.session_event(&flavor, event, &mut turn, &mut out);
    }
    tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
    out.clear();
    let reply = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "found 2 bugs"}});
    tracker.child_update(&flavor, true, "child-s", &reply, &mut None, &mut out);
    let idle = json!({"sessionId": "root", "update": {"sessionUpdate": "subagent_update", "sessionId": "child-s", "state": {"state": "idle", "stopReason": "end_turn"}}});
    let event = flavor.extract_subagent_session_event(&idle).unwrap();
    tracker.session_event(&flavor, event, &mut None, &mut out);
    let written = subagent_items(&out);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].0, "turn-1");
    assert_eq!(written[0].1.status, TurnItemStatus::Completed);
    assert_eq!(result_of(&written[0].1).as_deref(), Some("found 2 bugs"));
}
