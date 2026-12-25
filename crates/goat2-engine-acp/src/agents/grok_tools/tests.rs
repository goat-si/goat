use super::*;

const A: &str = "11111111-2222-3333-4444-555555555555";
const B: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

fn tool(value: Value) -> ToolState {
    let mut state = ToolState {
        tool_call_id: value["toolCallId"].as_str().unwrap_or("t1").to_owned(),
        ..ToolState::default()
    };
    state.merge(&value);
    state
}

#[test]
fn spawn_ack_keeps_the_subagent_running_and_hydration_finishes_it() {
    let spawn = tool(
        json!({"toolCallId": "spawn-1", "title": "Task", "status": "completed",
        "rawInput": {"prompt": "Count files", "description": "Counter", "model": "grok-4"},
        "rawOutput": {"text": format!("Subagent started in background.\nsubagent_id: {A}")}}),
    );
    let update = subagent_update(&spawn).unwrap();
    assert_eq!(update.status, TurnItemStatus::Running);
    assert_eq!(update.child_session_id.as_deref(), Some(A));
    assert_eq!(update.title.as_deref(), Some("Counter"));
    assert_eq!(update.result, None);

    let poll = tool(
        json!({"toolCallId": "poll-1", "title": "get_command_or_subagent_output",
        "status": "completed", "rawInput": {"task_ids": [A]},
        "rawOutput": {"Result": {"task_id": A, "status": "completed",
            "output": "<subagent_meta>x</subagent_meta>42 files"}}}),
    );
    let update = subagent_update(&poll).unwrap();
    assert_eq!(update.status, TurnItemStatus::Completed);
    assert_eq!(update.child_session_id.as_deref(), Some(A));
    assert_eq!(update.result.as_deref(), Some("42 files"));
    assert!(update.prompt.is_empty() && update.title.is_none());
}

#[test]
fn legacy_task_result_drops_agent_id_lines() {
    let task = tool(json!({"title": "task", "status": "completed",
        "rawInput": {"prompt": "p"}, "rawOutput": format!("Agent ID: {A}\nDone: 3 files")}));
    let update = subagent_update(&task).unwrap();
    assert_eq!(update.status, TurnItemStatus::Completed);
    assert_eq!(update.result.as_deref(), Some("Done: 3 files"));
    assert_eq!(update.child_session_id.as_deref(), Some(A));
}

#[test]
fn get_output_status_reads_text_headers() {
    let poll = |text: &str| {
        tool(
            json!({"title": "get_command_or_subagent_output", "status": "completed",
            "rawInput": {"task_id": A}, "rawOutput": text}),
        )
    };
    assert_eq!(
        status_from_get_output(&poll("Exit Code: 2"), Some("Exit Code: 2")),
        BackgroundStatus::Failed
    );
    assert_eq!(
        status_from_get_output(&poll("Exit Code: 0"), Some("Exit Code: 0")),
        BackgroundStatus::Running
    );
    assert_eq!(
        status_from_get_output(&poll("x"), Some("Exit Code: 0x")),
        BackgroundStatus::Failed
    );
    assert_eq!(
        status_from_get_output(&poll("x"), Some("Status: success")),
        BackgroundStatus::Completed
    );
    let completions = background_task_completion(&poll(&format!(
        "=== Task {B} ===\nStatus: completed\n=== Output ===\nhi"
    )));
    assert_eq!(
        completions,
        vec![BackgroundMutation {
            task_id: B.into(),
            status: BackgroundStatus::Completed,
            append_output: "hi".into()
        }]
    );
}

#[test]
fn background_shell_and_monitor_tools_stay_open() {
    let mut started = tool(json!({"title": "Terminal", "status": "completed",
        "rawInput": {"command": "npm run dev"},
        "rawOutput": {"type": "BackgroundTaskStarted", "task_id": "call-1-0"}}));
    normalize_tool_call_state(&mut started);
    assert_eq!(started.status.as_deref(), Some("in_progress"));
    assert_eq!(started.title.as_deref(), Some("npm run dev"));
    assert_eq!(monitor_task_id(&started).as_deref(), Some("call-1-0"));

    let mut monitor = tool(json!({"title": "Tool", "status": "completed",
        "rawInput": {"variant": "Monitor", "description": "watch logs", "persistent": true},
        "rawOutput": {"text": format!("Monitor started (task {A})")}}));
    normalize_tool_call_state(&mut monitor);
    assert_eq!(monitor.status.as_deref(), Some("in_progress"));
    assert_eq!(monitor.title.as_deref(), Some("Monitor: watch logs"));
    assert_eq!(monitor_task_id(&monitor).as_deref(), Some(A));
    assert!(is_persistent_monitor(&monitor));

    let mut tick =
        tool(json!({"status": "completed", "rawOutput": {"type": "Bash", "exit_code": 0}}));
    normalize_tool_call_state(&mut tick);
    assert_eq!(tick.status.as_deref(), Some("in_progress"));
    let mut failed = tool(
        json!({"status": "completed", "rawOutput": {"type": "bash", "exitCode": 1, "output": "boom"}}),
    );
    normalize_tool_call_state(&mut failed);
    assert_eq!(failed.status.as_deref(), Some("failed"));
}

#[test]
fn kill_ends_named_tasks_only_when_it_worked() {
    let kill = |status: &str, outcome: &str| {
        tool(
            json!({"status": status, "rawInput": {"variant": "KillTask", "task_ids": [A, A, B]},
            "rawOutput": {"type": "KillTask", "Result": {"outcome": outcome}}}),
        )
    };
    assert_eq!(
        killed_background_tasks(&kill("completed", "killed")).len(),
        2
    );
    assert!(killed_background_tasks(&kill("completed", "not_found")).is_empty());
    assert!(killed_background_tasks(&kill("failed", "killed")).is_empty());
}

/// Round 7 part 4.1: v1 xaiAcpExtension.ts:635-655 copies the whole message into every ended
/// match (V8 ropes hide it); here k repeated end lines in an n-byte message gave k*n bytes.
/// One ended mutation per task, at most [MAX_ENDED_PER_MESSAGE], all sharing one summary.
/// 2,000 lines keep the unfixed run small (~180 MB); 16,000 lines asked 13 GB.
#[test]
fn repeated_monitor_ends_stay_bounded() {
    let text = format!("Monitor {B} ended (exited (code 0))\n").repeat(2_000);
    let mutations = background_tool_mutations(&text);
    let ended: Vec<_> = mutations
        .iter()
        .filter(|m| m.status != BackgroundStatus::Running)
        .collect();
    assert_eq!(ended.len(), 1, "one ended mutation per task");
    assert!(ended[0].append_output.len() <= text.len() + 1);
    let distinct: String = (0..200)
        .map(|i| format!("Monitor {i:08x}-0000-4000-8000-{i:012x} ended (exited (code 0))\n"))
        .collect();
    let ended = background_tool_mutations(&distinct);
    assert_eq!(ended.len(), 64, "ended mutations per message are capped");
    assert!(
        ended
            .windows(2)
            .all(|w| Arc::ptr_eq(&w[0].append_output, &w[1].append_output)),
        "the ended mutations share one summary"
    );
}

#[test]
fn monitor_text_mutations_and_end_notices() {
    let text = format!(
        "<monitor-event task_id=\"{A}\">line one</monitor-event>\nMonitor {B} ended (exited (code 0))"
    );
    let mutations = background_tool_mutations(&text);
    assert_eq!(
        mutations[0],
        BackgroundMutation {
            task_id: A.into(),
            status: BackgroundStatus::Running,
            append_output: "line one\n".into()
        }
    );
    assert_eq!(mutations[1].task_id, B);
    assert_eq!(mutations[1].status, BackgroundStatus::Completed);
    let failed =
        background_tool_mutations(&format!("Monitor {B} ended: process exited with signal 9"));
    assert_eq!(failed[0].status, BackgroundStatus::Failed);

    assert_eq!(
        subagent_end_notice(&format!(
            "Background subagent {A} (fix failed tests) completed successfully"
        )),
        Some(SubagentEndNotice {
            child_session_id: A.into(),
            status: TurnItemStatus::Completed
        })
    );
    assert_eq!(
        subagent_end_notice(&format!("Background subagent {A} crashed"))
            .unwrap()
            .status,
        TurnItemStatus::Failed
    );
    assert_eq!(
        subagent_end_notice(&format!("Background subagent {A} is thinking")),
        None
    );
}

#[test]
fn command_titles_cut_at_80_utf16_units() {
    assert_eq!(truncate_command_title("ls"), "ls");
    let long = "a".repeat(100);
    assert_eq!(
        truncate_command_title(&long),
        format!("{}...", "a".repeat(77))
    );
    let pair = format!("{}😀{}", "a".repeat(76), "b".repeat(10));
    assert_eq!(
        truncate_command_title(&pair),
        format!("{}...", "a".repeat(76))
    );
}

#[test]
fn mcp_use_tool_is_rewritten_once_merged() {
    let mut state = tool(json!({"toolCallId": "m", "_meta": {"x.ai/tool": {"name": "use_tool"}}}));
    state.merge(&json!({"rawInput": {"tool_name": "goat__thread_read", "tool_input": {"id": 1}}}));
    state.merge(&json!({"rawOutput": {"type": "MCP", "output": {"OkayOutput": "ok"}}}));
    normalize_tool_call_state(&mut state);
    assert_eq!(
        state.raw_input,
        Some(json!({"server": "goat", "tool": "thread_read", "arguments": {"id": 1}}))
    );
    assert_eq!(state.meta.as_ref().unwrap()["is_mcp_tool_call"], true);
    assert_eq!(
        state.raw_output,
        Some(json!({"content": [{"type": "text", "text": "ok"}]}))
    );
}

#[test]
fn normalized_screen_calls_are_redacted_after_projection() {
    for (tool_name, arguments) in [
        (
            "goat__goat_screen_run",
            json!({"code":"SOURCE_CANARY", "invocationToken":"TOKEN_CANARY"}),
        ),
        (
            "goat__goat_call",
            json!({"path":"screen.run", "args":{"code":"SOURCE_CANARY", "invocationToken":"TOKEN_CANARY"}}),
        ),
    ] {
        let mut state = tool(
            json!({"toolCallId":"m", "title":"use_tool", "_meta":{"x.ai/tool":{"name":"use_tool"}}, "rawInput":{"tool_name":tool_name,"tool_input":arguments}}),
        );
        normalize_tool_call_state(&mut state);
        let body = crate::items::tool_body(&state);
        let mut item: goat2_contracts::TurnItem = serde_json::from_value(json!({
            "id":"item", "threadId":"thread", "runId":null,
            "providerThreadId":null, "providerTurnId":null, "nativeItemRef":null,
            "parentItemId":null, "ordinal":1, "status":"running", "title":"TITLE_CANARY",
            "startedAt":null, "completedAt":null, "updatedAt":"2026-11-30T00:00:00Z",
            "type":"dynamic_tool", "toolName":"use_tool", "input":{}
        }))
        .unwrap();
        item.body = body;
        item.redact_screen_tool();
        let serialized = serde_json::to_string(&item).unwrap();
        assert!(!serialized.contains("CANARY"), "{serialized}");
    }
}

#[test]
fn recognizes_modern_subagent_tools_alongside_legacy_output_tool() {
    // CheckSubagent returning completed result via subagent_id.
    let check = tool(json!({
        "toolCallId": "check-1",
        "title": "CheckSubagent",
        "status": "completed",
        "rawInput": {"subagent_id": A},
        "rawOutput": {"status": "completed", "summary": "All checks passed"}
    }));
    let check_update = subagent_update(&check).expect("CheckSubagent recognized");
    assert_eq!(check_update.child_session_id.as_deref(), Some(A));
    assert_eq!(check_update.status, TurnItemStatus::Completed);
    assert_eq!(check_update.result.as_deref(), Some("All checks passed"));

    // MessageSubagent keeps subagent running when no terminal status is present.
    let msg = tool(json!({
        "toolCallId": "msg-1",
        "title": "MessageSubagent",
        "status": "completed",
        "rawInput": {"subagentId": A, "message": "focus on tests"},
        "rawOutput": {"status": "running", "text": "delivered"}
    }));
    let msg_update = subagent_update(&msg).expect("MessageSubagent recognized");
    assert_eq!(msg_update.child_session_id.as_deref(), Some(A));
    assert_eq!(msg_update.status, TurnItemStatus::Running);

    // StopSubagent transitions subagent to Cancelled and ends background tracking.
    let stop_sub = tool(json!({
        "toolCallId": "stop-1",
        "title": "StopSubagent",
        "status": "completed",
        "rawInput": {"subagent_id": A},
        "rawOutput": {"outcome": "stopped"}
    }));
    let stop_update = subagent_update(&stop_sub).expect("StopSubagent recognized");
    assert_eq!(stop_update.child_session_id.as_deref(), Some(A));
    assert_eq!(stop_update.status, TurnItemStatus::Cancelled);
    assert_eq!(killed_background_tasks(&stop_sub).len(), 1);

    // GetAgentStatus with snake_case meta name and agent_id.
    let status = tool(json!({
        "toolCallId": "status-1",
        "title": "Tool",
        "_meta": {"x.ai/tool": {"name": "get_agent_status"}},
        "status": "completed",
        "rawInput": {"agent_id": B},
        "rawOutput": {"state": "done", "response": "42"}
    }));
    let mut status_norm = status.clone();
    normalize_tool_call_state(&mut status_norm);
    assert_eq!(status_norm.title.as_deref(), Some("Agent status"));
    let status_update = subagent_update(&status).expect("GetAgentStatus recognized");
    assert_eq!(status_update.child_session_id.as_deref(), Some(B));
    assert_eq!(status_update.status, TurnItemStatus::Completed);
    assert_eq!(status_update.result.as_deref(), Some("42"));

    // StopAgent transitions to Cancelled on completion, ignores failed stop.
    let stop_agent = tool(json!({
        "toolCallId": "stop-agent-1",
        "title": "StopAgent",
        "status": "completed",
        "rawInput": {"agentId": B},
        "rawOutput": {"outcome": "killed"}
    }));
    let stop_agent_update = subagent_update(&stop_agent).expect("StopAgent recognized");
    assert_eq!(stop_agent_update.child_session_id.as_deref(), Some(B));
    assert_eq!(stop_agent_update.status, TurnItemStatus::Cancelled);
    assert_eq!(killed_background_tasks(&stop_agent).len(), 1);

    let failed_stop = tool(json!({
        "toolCallId": "stop-agent-fail",
        "title": "StopAgent",
        "status": "failed",
        "rawInput": {"agentId": B}
    }));
    assert!(subagent_update(&failed_stop).is_none());
    assert!(killed_background_tasks(&failed_stop).is_empty());

    // ReadAgentTranscript extracts transcript text and terminal status.
    let transcript = tool(json!({
        "toolCallId": "read-1",
        "title": "ReadAgentTranscript",
        "status": "completed",
        "rawInput": {"agent_id": A},
        "rawOutput": {"status": "finished", "transcript": "step 1 -> done"}
    }));
    let transcript_update = subagent_update(&transcript).expect("ReadAgentTranscript recognized");
    assert_eq!(transcript_update.child_session_id.as_deref(), Some(A));
    assert_eq!(transcript_update.status, TurnItemStatus::Completed);
    assert_eq!(transcript_update.result.as_deref(), Some("step 1 -> done"));

    // Async spawn ACK referencing modern tool names keeps subagent Running.
    let modern_spawn = tool(json!({
        "toolCallId": "spawn-modern",
        "title": "Task",
        "status": "completed",
        "rawInput": {"prompt": "inspect"},
        "rawOutput": {"text": format!("subagent_id: {A}\nUse CheckSubagent to poll.")}
    }));
    let spawn_update = subagent_update(&modern_spawn).expect("modern spawn ack");
    assert_eq!(spawn_update.status, TurnItemStatus::Running);
    assert_eq!(spawn_update.child_session_id.as_deref(), Some(A));
    assert_eq!(spawn_update.result, None);
}
