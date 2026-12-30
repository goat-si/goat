use serde_json::json;

use super::Agent;

const GROK_TASK: &str = "11111111-2222-3333-4444-555555555555";

/// A Grok subagent spawn that returns at once (v1 `isXAiAsyncSpawnAck`).
fn grok_spawn(agent: &Agent, session: &str) {
    agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "spawn-1", "title": "Task", "status": "pending",
        "rawInput": {"prompt": "Count the files", "description": "File counter"}}));
    agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "spawn-1", "status": "completed",
        "rawOutput": {"text": format!("Subagent started in background.\nsubagent_id: {GROK_TASK}")}}));
}

/// A background shell command (`BackgroundTaskStarted`, task `call-1-0`).
fn grok_background_command(agent: &Agent, session: &str) {
    agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "bg-1", "title": "Terminal", "kind": "execute",
        "status": "pending", "rawInput": {"command": "npm run build"}}));
    agent.update(
        session,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "bg-1", "status": "completed",
        "rawOutput": {"type": "BackgroundTaskStarted", "task_id": "call-1-0"}}),
    );
}

fn grok_task_completed(agent: &Agent, session: &str, task_id: &str, output: &str) {
    agent.notify(
        "x.ai/task_completed",
        json!({"sessionId": session, "update": {"sessionUpdate": "task_completed",
        "task_snapshot": {"task_id": task_id, "output": output, "exit_code": 0, "kind": "bash"}}}),
    );
}

fn grok_prompt_complete(agent: &Agent, session: &str, prompt_id: Option<&str>) {
    agent.notify(
        "_x.ai/session/prompt_complete",
        json!({"sessionId": session, "promptId": prompt_id, "stopReason": "end_turn"}),
    );
}

/// `GOAT_ACP_GROK_SCENARIO` (GOAT 2).
pub(crate) fn grok_scenario(agent: &Agent, session: &str, prompt_id: Option<&str>, scenario: &str) {
    match scenario {
        "subagent-hydrate" => {
            grok_spawn(agent, session);
            agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "poll-1",
                "title": "get_command_or_subagent_output", "status": "completed", "rawInput": {"task_ids": [GROK_TASK]},
                "rawOutput": {"Result": {"task_id": GROK_TASK, "status": "completed", "output": "42 files"}}}));
            agent.text_chunk(session, "counted");
            grok_prompt_complete(agent, session, prompt_id);
        }
        "subagent-finished" => {
            grok_spawn(agent, session);
            agent.text_chunk(session, "spawned");
            grok_prompt_complete(agent, session, prompt_id);
            agent.text_chunk(session, "after answer");
            agent.notify("_x.ai/session_notification", json!({"sessionId": session, "update": {
                "sessionUpdate": "subagent_finished", "child_session_id": GROK_TASK, "status": "completed", "output": "done counting"}}));
        }
        "subagent-notice" => {
            grok_spawn(agent, session);
            agent.user_chunk(
                session,
                &format!("Background subagent {GROK_TASK} (File counter) completed successfully"),
            );
            grok_prompt_complete(agent, session, prompt_id);
        }
        "background" => {
            grok_background_command(agent, session);
            agent.text_chunk(session, "build started");
            grok_prompt_complete(agent, session, prompt_id);
            agent.text_chunk(session, "after answer");
            grok_task_completed(agent, session, "call-1-0", "build ok");
        }
        "wake" => {
            grok_background_command(agent, session);
            grok_prompt_complete(agent, session, prompt_id);
            grok_task_completed(agent, session, "call-1-0", "build ok");
            agent.notify("session/update", json!({"sessionId": session, "_meta": {"promptId": "task-completed-call-1-0"},
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "wake report"}}}));
        }
        "monitor" | "monitor-persistent" => {
            let persistent = scenario == "monitor-persistent";
            agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "monitor-1", "title": "Tool", "status": "completed",
                "rawInput": {"variant": "Monitor", "description": "watch build", "persistent": persistent},
                "rawOutput": {"text": format!("Monitor started (task {GROK_TASK})")}}));
            agent.user_chunk(
                session,
                &format!("<monitor-event task_id=\"{GROK_TASK}\">build ok</monitor-event>"),
            );
            grok_prompt_complete(agent, session, prompt_id);
            agent.text_chunk(session, "after answer");
            if !persistent {
                grok_task_completed(agent, session, GROK_TASK, "monitor done");
            }
        }
        "hold" => {
            grok_background_command(agent, session);
            grok_prompt_complete(agent, session, prompt_id);
            agent.text_chunk(session, "waiting");
        }
        "plan-file" => {
            agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "write-plan", "title": "Write plan.md",
                "kind": "edit", "status": "completed",
                "rawInput": {"file_path": "/tmp/mock-home/.grok/sessions/s1/plan.md", "content": "# File plan\n\n- step one\n"}}));
            let reply = agent.request(
                "_x.ai/exit_plan_mode",
                json!({"sessionId": session, "toolCallId": "plan-2", "planContent": null}),
            );
            agent.text_chunk(session, &format!("xai plan: {reply}\n"));
            grok_prompt_complete(agent, session, prompt_id);
        }
        "tools" => {
            let command = format!("echo {}", "a".repeat(100));
            agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "long-1", "title": "Terminal", "kind": "execute",
                "status": "completed", "rawInput": {"command": command}, "rawOutput": {"exitCode": 0, "stdout": "a"}}));
            agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "mcp-1", "title": "use_tool", "status": "pending",
                "_meta": {"x.ai/tool": {"name": "use_tool"}}}));
            agent.update(
                session,
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "mcp-1",
                "rawInput": {"tool_name": "goat__thread_read", "tool_input": {"id": "t1"}}}),
            );
            agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "mcp-1", "status": "completed",
                "rawOutput": {"type": "MCP", "output": {"OkayOutput": "read ok"}}}));
            grok_prompt_complete(agent, session, prompt_id);
        }
        other => agent.text_chunk(session, &format!("unknown grok scenario {other}")),
    }
}

/// v1 `emitGrokKillTaskScenario` (acpMockGrokScenarios.ts:6-69).
pub(crate) fn grok_kill_task_scenario(
    agent: &Agent,
    session: &str,
    prompt_id: Option<&str>,
    shape: &str,
) {
    let task_id = "call-fb9d0000-0000-0000-0000-000000000026-29";
    let outcome = if shape == "already_exited" || shape == "known_failure" {
        "already_exited"
    } else {
        "killed"
    };
    agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "kill-target-command",
        "title": "run_terminal_command", "kind": "execute", "status": "in_progress", "rawInput": {"command": "sleep 40"}}));
    agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "kill-target-command", "status": "completed",
        "rawOutput": {"type": "BackgroundTaskStarted", "task_id": task_id, "task_type": "bash", "command": "sleep 40"}}));
    if shape == "known_failure" {
        agent.notify("_x.ai/task_completed", json!({"sessionId": session, "update": {"sessionUpdate": "task_completed",
            "task_snapshot": {"task_id": task_id, "kind": "bash", "exit_code": 7, "output": "known failure\n"}}}));
    }
    let mut raw_input = json!({"task_id": task_id});
    if shape != "output_only" {
        raw_input["variant"] = json!("KillTask");
    }
    let mut update = json!({"sessionUpdate": "tool_call_update", "toolCallId": "kill-command",
        "title": format!("kill {task_id} ({outcome})"), "kind": "other", "status": "completed", "rawInput": raw_input});
    if shape != "variant_only" {
        update["rawOutput"] = json!({"type": "KillTask", "outcome": outcome});
    }
    agent.update(session, update);
    agent.notify(
        "_x.ai/session/prompt_complete",
        json!({"sessionId": session, "promptId": prompt_id,
        "stopReason": "end_turn", "agentResult": null}),
    );
}

/// v1 `emitGrokMonitorPostTurnPoll` (acp-mock-agent.ts:1836-1898).
pub(crate) fn grok_monitor_post_turn_poll(agent: &Agent, session: &str, prompt_id: Option<&str>) {
    let task_id = "01a05f41-5107-7550-821e-79e8d1cd7687";
    let description = "Watch count-sheet Typst unit until done";
    agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "call-monitor-1", "title": "monitor",
        "kind": "other", "status": "pending", "rawInput": {"description": description},
        "_meta": {"x.ai/tool": {"version": 1, "name": "monitor", "kind": "task", "namespace": "grok_build"}}}));
    agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "call-monitor-1", "status": "completed",
        "rawInput": {"description": description}, "rawOutput": {"type": "Monitor", "taskId": task_id, "timeoutMs": 36_000_000}}));
    agent.notify("_x.ai/session/prompt_complete", json!({"sessionId": session,
        "promptId": prompt_id.unwrap_or("mock-xai-prompt-1"), "stopReason": "end_turn", "agentResult": null}));
    agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "call-monitor-poll-1",
        "title": "get_command_or_subagent_output", "kind": "other", "status": "completed",
        "rawInput": {"variant": "TaskOutput", "task_ids": [task_id], "timeout_ms": 0},
        "rawOutput": {"type": "TaskOutput", "Result": {"task_id": task_id, "command": format!("[monitor] {description}"),
            "status": "completed", "exit_code": 0, "output": "Monitor finished."}}}));
}

/// v1 `emitGrokBackgroundTaskStarted` / `emitGrokBackgroundTaskPoll` (acp-mock-agent.ts:1900-1980).
pub(crate) fn grok_background_task_started(
    agent: &Agent,
    session: &str,
    prompt_id: Option<&str>,
    poll: bool,
) {
    let tool_call_id = if poll {
        "call-fb9d0000-0000-0000-0000-000000000026-29"
    } else {
        "call-fb9d0000-0000-0000-0000-000000000026"
    };
    let command = "sleep 40; echo done-a";
    agent.update(session, json!({"sessionUpdate": if poll { "tool_call_update" } else { "tool_call" },
        "toolCallId": tool_call_id, "title": "run_terminal_command", "kind": "execute", "status": "in_progress",
        "rawInput": {"command": command}}));
    agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": tool_call_id, "status": "completed",
        "rawOutput": {"type": "BackgroundTaskStarted", "task_id": tool_call_id, "task_type": "bash", "status": "running", "command": command}}));
    if poll {
        agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "call-background-poll",
            "title": "get_command_or_subagent_output", "kind": "other", "status": "completed",
            "rawOutput": {"type": "TaskOutput", "Result": {"task_id": tool_call_id, "command": command,
                "status": "completed", "exit_code": 0, "output": "done-a"}}}));
        agent.text_chunk(session, "The background command finished.");
        // Neither the prompt RPC nor the process ends, matching the Grok incident.
        agent.notify(
            "_x.ai/session/update",
            json!({"sessionId": session, "update": {"sessionUpdate": "turn_completed",
            "prompt_id": prompt_id, "stop_reason": "end_turn"}}),
        );
        return;
    }
    agent.notify("_x.ai/session/prompt_complete", json!({"sessionId": session,
        "promptId": prompt_id.unwrap_or("mock-xai-prompt-1"), "stopReason": "end_turn", "agentResult": null}));
}
