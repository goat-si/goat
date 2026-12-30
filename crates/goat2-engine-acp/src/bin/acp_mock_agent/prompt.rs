use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Agent, antigravity_fx, env, flag, grok, script, stdio_goat_tools};

pub(crate) fn prompt(agent: Arc<Agent>, id: Value, params: Value) {
    let session = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let prompt_id = params
        .get("_meta")
        .and_then(|m| m.get("promptId"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    if flag("GOAT_ACP_STEERS_WITH_PROMPT") {
        if let Some(read) = env("GOAT_ACP_HOLD_STEERS")
            && agent.running.lock().unwrap().contains_key(&session)
        {
            while !std::path::Path::new(&read).exists() {
                if agent.withdrawn.lock().unwrap().contains(&id) {
                    agent.write(json!({"jsonrpc": "2.0", "id": id,
                        "error": {"code": -32800, "message": "Request cancelled"}}));
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let previous = agent
            .running
            .lock()
            .unwrap()
            .insert(session.clone(), id.clone());
        if let Some(previous) = previous {
            // The steer ends the running prompt; the turn carries on under this one.
            if let Some(tx) = agent.cancelled.lock().unwrap().remove(&session) {
                drop(tx);
            }
            agent.respond(&previous, json!({"stopReason": "end_turn"}));
            if let Some(path) = env("GOAT_ACP_STEER_SCRIPT") {
                let (_cancel_tx, cancel_rx) = channel::<()>();
                let open = script::play_script(&agent, &id, &session, &path, &cancel_rx);
                if let Ok(mut running) = agent.running.lock() {
                    running.remove(&session);
                }
                if open {
                    agent.respond(&id, json!({"stopReason": "end_turn"}));
                }
                return;
            }
            let text = params["prompt"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            agent.text_chunk(&session, &format!("steered: {text}"));
            agent.running.lock().unwrap().remove(&session);
            agent.respond(&id, json!({"stopReason": "end_turn"}));
            return;
        }
    }
    let (cancel_tx, cancel_rx) = channel::<()>();
    agent
        .cancelled
        .lock()
        .unwrap()
        .insert(session.clone(), cancel_tx);
    let was_cancelled = |rx: &std::sync::mpsc::Receiver<()>| rx.try_recv().is_ok();

    if flag("GOAT_ACP_EMIT_MCP_STDIO") {
        agent.text_chunk(
            &session,
            &format!("stdio mcp tools: {}\n", stdio_goat_tools()),
        );
    }
    if antigravity_fx::prompt(&agent, &session) {
        // Left open on purpose (a wedged harness); cancel still answers it.
        if cancel_rx.recv().is_ok() {
            agent.respond(&id, json!({"stopReason": "cancelled"}));
        }
        return;
    }
    if flag("GOAT_ACP_CRASH_PROMPT") {
        if let Some(text) = env("GOAT_ACP_CRASH_STDERR") {
            if flag("GOAT_ACP_CRASH_STDERR_PARTIAL") {
                eprint!("{text}");
                let _ = std::io::stderr().flush();
            } else {
                eprintln!("{text}");
            }
        }
        agent.text_chunk(&session, "about to crash");
        std::thread::sleep(Duration::from_millis(50));
        std::process::exit(3);
    }
    if flag("GOAT_ACP_FAIL_PROMPT") {
        agent.error(&id, -32603, "Mock prompt failure");
        return;
    }
    if let Some(text) = env("GOAT_ACP_PROMPT_ERROR") {
        static ANSWERED: AtomicU64 = AtomicU64::new(0);
        let limit = env("GOAT_ACP_PROMPT_ERROR_COUNT").and_then(|n| n.parse().ok());
        if ANSWERED.fetch_add(1, Ordering::SeqCst) < limit.unwrap_or(u64::MAX) {
            if let Some(update) = env("GOAT_ACP_PROMPT_ERROR_AFTER") {
                agent.update(&session, serde_json::from_str(&update).expect("an update"));
            }
            if flag("GOAT_ACP_PROMPT_ERROR_AFTER_REQUEST") {
                let path = json!({"sessionId": session, "path": "/goat2-test/none"});
                agent.request("fs/read_text_file", path);
            }
            match env("GOAT_ACP_PROMPT_ERROR_DETAILS").as_deref() {
                None | Some("0") => agent.error(&id, -32603, &text),
                Some(wrapper) => {
                    let message = if wrapper == "1" {
                        "Internal error"
                    } else {
                        wrapper
                    };
                    agent.write(json!({"jsonrpc": "2.0", "id": id, "error": {
                        "code": -32603, "message": message, "data": {"details": text}}}));
                }
            }
            return;
        }
    }
    if let Some(path) = env("GOAT_ACP_SCRIPT")
        && !script::play_script(&agent, &id, &session, &path, &cancel_rx)
    {
        return;
    }
    if flag("GOAT_ACP_EMIT_NOTICE") {
        for notice in [
            json!({"sessionUpdate": "notice", "severity": "info", "title": 42}),
            json!({"sessionUpdate": "notice", "severity": "warning", "title": "Optional integration unavailable", "description": "Continuing without the integration."}),
            json!({"sessionUpdate": "notice", "severity": "info", "title": " \n\t "}),
        ] {
            agent.update(&session, notice);
        }
    }
    if let (true, Some(path)) = (
        flag("GOAT_ACP_EMIT_MCP_OVER_ACP"),
        env("GOAT_ACP_MCP_CALL_RESULT_PATH"),
    ) {
        let connected = agent.request("mcp/connect", json!({"serverId": "goat"}));
        let connection = connected["connectionId"].clone();
        let _ = agent.request("mcp/message", json!({"connectionId": connection, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "mock", "version": "0"}}}));
        let called = agent.request("mcp/message", json!({"connectionId": connection, "method": "tools/call", "params": {"name": "goat_call", "arguments": {}}}));
        let _ = std::fs::write(path, called.to_string());
        let _ = cancel_rx.recv();
        agent.running.lock().unwrap().remove(&session);
        agent.respond(&id, json!({"stopReason": "cancelled"}));
        return;
    }
    if flag("GOAT_ACP_EMIT_MCP_OVER_ACP") {
        run_mcp_over_acp(&agent, &session);
    }
    if flag("GOAT_ACP_EMIT_XAI_EXIT_PLAN_MODE") {
        let reply = agent.request("_x.ai/exit_plan_mode", json!({"sessionId": session, "toolCallId": "plan-1", "planContent": "# Plan\n\n1. Do it"}));
        agent.text_chunk(&session, &format!("xai plan: {reply}\n"));
    }
    if flag("GOAT_ACP_EMIT_XAI_ASK_USER_QUESTION") {
        let reply = agent.request("_x.ai/ask_user_question", json!({"sessionId": session, "toolCallId": "ask-1", "questions": [{"question": "Which color?", "options": [{"label": "Red"}, {"label": "Blue"}]}]}));
        agent.text_chunk(&session, &format!("xai question: {reply}\n"));
    }
    if let Some(scenario) = env("GOAT_ACP_GROK_SCENARIO") {
        grok::grok_scenario(&agent, &session, prompt_id.as_deref(), &scenario);
        let _ = cancel_rx.recv();
        return;
    }
    if let Some(shape) = env("GOAT_ACP_GROK_KILL_TASK_SHAPE") {
        grok::grok_kill_task_scenario(&agent, &session, prompt_id.as_deref(), &shape);
        let _ = cancel_rx.recv();
        return;
    }
    if flag("GOAT_ACP_EMIT_GROK_MONITOR_POST_TURN_POLL") {
        grok::grok_monitor_post_turn_poll(&agent, &session, prompt_id.as_deref());
        let _ = cancel_rx.recv();
        return;
    }
    let background_poll =
        env("GOAT_ACP_GROK_BACKGROUND_TASK_COMPLETION").as_deref() == Some("poll");
    if flag("GOAT_ACP_EMIT_GROK_BACKGROUND_TASK_STARTED") || background_poll {
        grok::grok_background_task_started(&agent, &session, prompt_id.as_deref(), background_poll);
        let _ = cancel_rx.recv();
        return;
    }
    if flag("GOAT_ACP_EMIT_XAI_PROMPT_COMPLETE_THEN_HANG") {
        agent.text_chunk(&session, "hello from grok");
        agent.notify("_x.ai/session/prompt_complete", json!({"sessionId": session, "promptId": prompt_id, "stopReason": env("GOAT_ACP_XAI_STOP_REASON").unwrap_or_else(|| "end_turn".into()), "agentResult": env("GOAT_ACP_XAI_AGENT_RESULT")}));
        let _ = cancel_rx.recv();
        return;
    }
    if flag("GOAT_ACP_HANG_PROMPT_FOREVER") {
        agent.text_chunk(&session, "partial before stall");
        agent.update(&session, json!({"sessionUpdate": "tool_call", "toolCallId": "stalled-tool", "title": "sleep 40", "kind": "execute", "status": "in_progress", "rawInput": {"command": "sleep 40"}}));
        if flag("GOAT_ACP_STEERS_WITH_PROMPT") {
            // Wait for the steer (which answers this prompt) or a cancel.
            let _ = cancel_rx.recv();
            if agent.running.lock().unwrap().get(&session) == Some(&id) {
                agent.running.lock().unwrap().remove(&session);
                agent.respond(&id, json!({"stopReason": "cancelled"}));
            }
            return;
        }
        if cancel_rx.recv().is_ok() {
            agent.respond(&id, json!({"stopReason": "cancelled"}));
        }
        return;
    }
    if flag("GOAT_ACP_EMIT_TOOL_CALLS") {
        agent.text_chunk(&session, "before tool");
        agent.update(&session, json!({"sessionUpdate": "tool_call", "toolCallId": "tool-call-1", "title": "Terminal", "kind": "execute", "status": "pending", "rawInput": {"command": ["echo", "hello"]}}));
        agent.update(&session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "tool-call-1", "status": "completed", "rawOutput": {"exitCode": 0, "stdout": "hello", "stderr": ""}}));
        agent.text_chunk(&session, "after tool");
    }
    let mut cancelled = false;
    let count: usize = env("GOAT_ACP_PERMISSION_REQUEST_COUNT")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut options =
        vec![json!({"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"})];
    if flag("GOAT_ACP_DEVIN_PLAN_BYPASS") {
        options.insert(
            0,
            json!({"optionId": "plan_bypass", "name": "Bypass plan", "kind": "allow_once"}),
        );
    }
    if !flag("GOAT_ACP_OMIT_ALLOW_ALWAYS") {
        options.push(
            json!({"optionId": "allow-always", "name": "Allow always", "kind": "allow_always"}),
        );
    }
    options.push(json!({"optionId": "reject-once", "name": "Reject", "kind": "reject_once"}));
    for index in 0..count {
        let command = "cat server/package.json";
        let tool_call_id = if index == 0 {
            "tool-call-1".to_owned()
        } else {
            format!("tool-call-1-{}", index + 1)
        };
        let answer = agent.request("session/request_permission", json!({
            "sessionId": session,
            "toolCall": {
                "toolCallId": tool_call_id, "title": format!("`{command}`"), "kind": "execute", "status": "pending",
                "rawInput": {"variant": "Bash", "command": command, "description": "Read package metadata"},
                "content": [{"type": "content", "content": {"type": "text", "text": format!("Not in allowlist: {command}")}}]
            },
            "options": options
        }));
        let outcome = answer.get("outcome").cloned().unwrap_or(Value::Null);
        agent.text_chunk(&session, &format!("permission: {outcome}\n"));
        if was_cancelled(&cancel_rx)
            || outcome.get("outcome").and_then(Value::as_str) == Some("cancelled")
        {
            cancelled = true;
            break;
        }
        if outcome.get("optionId").and_then(Value::as_str) == Some("reject-once") {
            break;
        }
        agent.update(&session, json!({"sessionUpdate": "tool_call_update", "toolCallId": tool_call_id, "title": "Terminal", "kind": "execute", "status": "completed", "rawOutput": {"exitCode": 0, "stdout": "{ \"name\": \"t3\" }", "stderr": ""}}));
    }
    if flag("GOAT_ACP_EMIT_ELICITATION") && !cancelled {
        let schema: Value = env("GOAT_ACP_ELICITATION_SCHEMA")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({"type": "object", "properties": {"choice": {"type": "string", "title": "Pick", "enum": ["alpha", "beta"]}}, "required": ["choice"]}));
        let answer = agent.request("elicitation/create", json!({"sessionId": session, "mode": "form", "message": "Which one?", "requestedSchema": schema}));
        if let Some(path) = env("GOAT_ACP_ELICITATION_RESPONSE_LOG_PATH") {
            let _ = std::fs::write(path, answer.to_string());
        }
        agent.text_chunk(&session, &format!("elicitation: {answer}\n"));
    }
    if flag("GOAT_ACP_EMIT_URL_ELICITATION") && !cancelled {
        let answer = agent.request("elicitation/create", json!({"sessionId": session, "mode": "url", "elicitationId": "url-1", "message": "Sign in to continue", "url": "https://example.invalid/sign-in"}));
        agent.text_chunk(&session, &format!("url elicitation: {answer}\n"));
    }
    agent.update(&session, json!({"sessionUpdate": "plan", "entries": [{"content": "Answer the user", "priority": "high", "status": "completed"}]}));
    if flag("GOAT_ACP_EMIT_PROMPT_REPLAY_TAG") {
        agent.notify(
            "session/update",
            json!({
                "sessionId": session,
                "_meta": {"isReplay": true},
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "LATE_TAGGED_REPLAY_SHOULD_DROP"}
                }
            }),
        );
    }
    let text = env("GOAT_ACP_PROMPT_RESPONSE_TEXT").unwrap_or_else(|| "hello from mock".into());
    agent.text_chunk(&session, &text);
    agent.cancelled.lock().unwrap().remove(&session);
    let stop = if cancelled {
        "cancelled".to_owned()
    } else {
        env("GOAT_ACP_STOP_REASON").unwrap_or_else(|| "end_turn".into())
    };
    agent.respond(&id, json!({"stopReason": stop}));
}

fn run_mcp_over_acp(agent: &Agent, session: &str) {
    let connected = agent.request("mcp/connect", json!({"serverId": "goat"}));
    let connection = connected["connectionId"].clone();
    let _init = agent.request("mcp/message", json!({"connectionId": connection, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "mock", "version": "0"}}}));
    let listed = agent.request(
        "mcp/message",
        json!({"connectionId": connection, "method": "tools/list"}),
    );
    let names: Vec<String> = listed["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    if flag("GOAT_ACP_MCP_SCREEN_TEST") {
        let result = agent.request("mcp/message", json!({"connectionId": connection, "method": "tools/call", "params": {"name": "goat_call", "arguments": {"path":"screen.run", "args":{"code":"return 1"}}}}));
        let reason = result
            .pointer("/structuredContent/error/reason")
            .and_then(Value::as_str)
            .unwrap_or("missing");
        agent.text_chunk(session, &format!("screen result: {reason}\n"));
    }
    if flag("GOAT_ACP_MCP_DISCONNECT_TWICE") {
        let first = agent.request("mcp/disconnect", json!({"connectionId": connection}));
        let again = agent.request(
            "mcp/message",
            json!({"connectionId": connection, "method": "tools/list"}),
        );
        let second = agent.request("mcp/disconnect", json!({"connectionId": connection}));
        let tools = again["tools"].as_array().map(|t| t.len()).unwrap_or(0);
        agent.text_chunk(
            session,
            &format!("mcp disconnect: {first} | {tools} | {second}\n"),
        );
    } else {
        let _ = agent.request("mcp/disconnect", json!({"connectionId": connection}));
    }
    agent.text_chunk(session, &format!("mcp tools: {}\n", names.join(",")));
}
