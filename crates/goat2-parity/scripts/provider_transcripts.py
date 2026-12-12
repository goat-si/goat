#!/usr/bin/env python3
"""Write the provider matrix recordings (scenarios/<scenario>/transcripts/<provider>.ndjson).

Usage: python3 crates/goat2-parity/scripts/provider_transcripts.py
Then:  python3 crates/goat2-parity/scripts/providers_json.py

No recorded session of these providers exists for the canonical scenarios (recording needs a
person with each signed-in CLI), so each session is written from what GOAT 2's driver sends and
what the provider answers; transcript_start.metadata.authored cites the driver code it follows.
The frames before the first prompt are the provider's session setup; every turn then follows the
scenario's own script (SCRIPTS).
"""
import json, pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent / "scenarios"
DATE = "2026-12-12"
MODEL = "parity-replay"
# Pi lists models as <provider>/<id> (goat2-engine-sdk pi/probe.rs parse_models).
PI_MODEL = "parity/replay"

# Per scenario: the turns GOAT runs, in order: ("turn", text, reply), ("interrupt", text) (GOAT
# stops the turn), or ("crash", text) (the host stops while the turn runs; nothing follows).
SCRIPTS = {
    "simple_turn": [("turn", "Respond with the following text: fixture simple ok", "fixture simple ok")],
    "followup_queued_in_order": [
        ("turn", "Respond with exactly: first fixture turn complete", "first fixture turn complete"),
        ("turn", "Respond with exactly: second fixture turn complete", "second fixture turn complete"),
    ],
    "interrupt_ack_then_terminal": [
        ("interrupt", "Do not answer immediately. First run the local shell command `sleep 30`, then respond with exactly: interrupt fixture should not finish naturally."),
    ],
    "restart_active_run_settles": [
        ("crash", "Respond with the following text: fixture simple ok"),
    ],
    "queue_cancel_while_active": [
        ("turn", "Respond with exactly: first fixture turn complete", "first fixture turn complete"),
    ],
    "queue_edit_then_start": [
        ("turn", "Respond with exactly: first fixture turn complete", "first fixture turn complete"),
        ("turn", "Respond with exactly: second fixture turn complete", "second fixture turn complete"),
    ],
}


def expect(label, frame, **extra):
    return {"type": "expect_outbound", "label": label, "frame": frame, **extra}


def emit(label, frame):
    return {"type": "emit_inbound", "label": label, "frame": frame}


def req(method, params="<any>"):
    return {"kind": "request", "method": method, "params": params}


def resp(method, result):
    return {"kind": "response", "method": method, "result": result}


def update(session, kind, text):
    return {
        "kind": "notification",
        "method": "session/update",
        "params": {"sessionId": session, "update": {"sessionUpdate": kind, "content": {"type": "text", "text": text}}},
    }


# ACP flavors: the setup GOAT's driver runs before the first prompt, and what the driver code is.
ACP = {
    "antigravity": {
        "version": "agy (written for GOAT 2)",
        "session": "agy-parity-1",
        "follows": [
            "crates/goat2-engine-acp/src/agents/antigravity.rs:416",
            "crates/goat2-engine-acp/src/agents/antigravity_auth.rs:987",
            "crates/goat2-engine-acp/src/agents/antigravity.rs:886",
            "crates/goat2-engine-acp/src/engine/factory_handshake.rs:1",
        ],
        "setup": lambda s: [
            expect("initialize", req("initialize")),
            emit("initialize", resp("initialize", {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": False, "promptCapabilities": {}, "mcpCapabilities": {"http": True, "sse": False}},
                "authMethods": [{"id": "oauth-personal", "name": "Google sign-in"}],
            })),
            expect("authenticate", req("authenticate", {"methodId": "oauth-personal"})),
            emit("authenticate", resp("authenticate", {})),
            expect("session/new", req("session/new")),
            emit("session/new", resp("session/new", {"sessionId": s})),
            expect("mode", req("session/set_config_option", {"sessionId": s, "configId": "mode", "value": "yolo"})),
            emit("mode", resp("session/set_config_option", {"configOptions": []})),
        ],
    },
    "grok": {
        "version": "grok (written for GOAT 2)",
        "session": "grok-parity-1",
        "follows": [
            "crates/goat2-engine-acp/src/agents/grok.rs:88",
            "crates/goat2-engine-acp/src/agents/grok.rs:471",
        ],
        "setup": lambda s: [
            expect("initialize", req("initialize")),
            emit("initialize", resp("initialize", {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": False, "promptCapabilities": {}, "mcpCapabilities": {"http": True, "sse": False}},
                "authMethods": [],
            })),
            expect("session/new", req("session/new")),
            emit("session/new", resp("session/new", {"sessionId": s})),
            expect("model", req("session/set_model", {"sessionId": s, "modelId": MODEL})),
            emit("model", resp("session/set_model", {})),
        ],
    },
    "cursor": {
        "version": "cursor-agent (written for GOAT 2)",
        "session": "cursor-parity-1",
        "follows": [
            "crates/goat2-engine-cursor/src/flavor.rs:53",
            "crates/goat2-engine-cursor/src/probe.rs:256",
        ],
        "setup": lambda s: [
            expect("initialize", req("initialize")),
            emit("initialize", resp("initialize", {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": True, "promptCapabilities": {}, "mcpCapabilities": {"http": True, "sse": False}},
                "authMethods": [],
            })),
            expect("session/new", req("session/new")),
            emit("session/new", resp("session/new", {"sessionId": s})),
        ],
    },
}


def acp_turns(script, s):
    out = []
    for step in script:
        if step[0] == "turn":
            _, text, reply = step
            out += [
                expect("session/prompt", req("session/prompt"), textContains=[text]),
                emit("agent_message_chunk", update(s, "agent_message_chunk", reply)),
                emit("session/prompt", resp("session/prompt", {"stopReason": "end_turn"})),
            ]
        elif step[0] == "crash":
            out.append(expect("session/prompt", req("session/prompt"), textContains=[step[1]]))
        else:
            _, text = step
            out += [
                expect("session/prompt", req("session/prompt"), textContains=[text]),
                expect("session/cancel", {"kind": "notification", "method": "session/cancel", "params": {"sessionId": s}}),
                emit("session/prompt", resp("session/prompt", {"stopReason": "cancelled"})),
            ]
    return out


def write(scenario, provider, protocol, version, engine, follows, description, records):
    start = {
        "type": "transcript_start",
        "provider": provider,
        "protocol": protocol,
        "version": version,
        "scenario": scenario,
        "metadata": {
            "model": PI_MODEL if provider == "pi" else MODEL,
            "description": description,
            "engine": engine,
            "authored": {
                "date": DATE,
                "follows": follows,
                "reason": f"No recorded {provider} session of this scenario exists (recording needs a person with the signed-in CLI). The frames follow what GOAT 2's {provider} driver sends and what the provider answers; a recorded session replaces this file.",
            },
        },
    }
    path = ROOT / scenario / "transcripts" / f"{provider}.ndjson"
    path.write_text("".join(json.dumps(r, separators=(",", ":")) + "\n" for r in [start, *records]))


# Known gaps the matrix leaves uncovered (tests/provider_matrix.rs NOT_COVERED).
NOT_COVERED = {("interrupt_ack_then_terminal", "antigravity"), ("interrupt_ack_then_terminal", "grok")}

for scenario, script in SCRIPTS.items():
    for provider, spec in ACP.items():
        if (scenario, provider) in NOT_COVERED:
            path = ROOT / scenario / "transcripts" / f"{provider}.ndjson"
            if path.exists():
                path.unlink()
            continue
        s = spec["session"]
        write(
            scenario, provider, "acp", spec["version"], {"acp": {"flavor": provider}}, spec["follows"],
            f"{scenario} over the {provider} ACP driver: the provider's session setup, then the scenario's turns.",
            spec["setup"](s) + acp_turns(script, s),
        )


# Claude Code over stream-json (goat2-engine-claude): the driver initializes the CLI and hands it
# GOAT's MCP server by control requests, then writes each turn as a user line; Claude answers
# system init (first turn), the assistant message and a result line that ends the turn.
CLAUDE_SESSION = "claude-parity-1"
CLAUDE_FOLLOWS = [
    "crates/goat2-engine-claude/src/launch/build.rs:214",
    "crates/goat2-engine-claude/src/engine/inner_process.rs:416",
    "crates/goat2-engine-claude/src/engine/inner_messages.rs:6",
    "crates/goat2-engine-claude/src/engine/results.rs:6",
    "crates/goat2-engine-claude/src/engine/session.rs:426",
]


# GOAT's control requests, each with its own subtype and shape: initialize carries GOAT's
# instructions and asks for next-prompt suggestions (on by default since #5496),
# mcp_set_servers GOAT's MCP server over HTTP with its bearer, interrupt nothing else.
CLAUDE_REQUESTS = {
    "initialize": {"subtype": "initialize", "appendSystemPrompt": "<any>", "promptSuggestions": True},
    "mcp_set_servers": {"subtype": "mcp_set_servers", "servers": {"goat": {
        "type": "http", "url": "http://127.0.0.1:<any>/mcp", "headers": {"Authorization": "Bearer <any>"}, "timeout": "<any>"}}},
    "interrupt": {"subtype": "interrupt"},
}


def claude_request(subtype):
    return expect(subtype, {"type": "control_request", "request_id": "<any>", "request": CLAUDE_REQUESTS[subtype]})


def claude_answer(subtype):
    return emit(subtype, {"type": "control_response", "response": {"subtype": "success", "request_id": f"$request:{subtype}", "response": {}}})


def claude_user(text):
    return expect("user", {"type": "user", "message": {"role": "user", "content": text}, "parent_tool_use_id": None, "uuid": "<any>"})


def claude_assistant(n, text):
    return emit("assistant", {
        "type": "assistant", "session_id": CLAUDE_SESSION, "parent_tool_use_id": None,
        "message": {"id": f"msg-parity-{n}", "type": "message", "role": "assistant", "model": MODEL,
                    "content": [{"type": "text", "text": text}], "stop_reason": "end_turn",
                    "usage": {"input_tokens": 10, "output_tokens": 4}},
    })


def claude_result(text, interrupted=False):
    frame = {"type": "result", "subtype": "success", "is_error": False, "result": text,
             "session_id": CLAUDE_SESSION, "num_turns": 1, "duration_ms": 10,
             "usage": {"input_tokens": 10, "output_tokens": 4}}
    if interrupted:
        frame.update({"subtype": "error_during_execution", "is_error": True, "result": "", "terminal_reason": "aborted_streaming"})
    return emit("result", frame)


def claude_records(script):
    out = [claude_request("initialize"), claude_answer("initialize"),
           claude_request("mcp_set_servers"), claude_answer("mcp_set_servers")]
    for n, step in enumerate(script, 1):
        out.append(claude_user(step[1]))
        if n == 1:
            out.append(emit("init", {"type": "system", "subtype": "init", "session_id": CLAUDE_SESSION, "model": MODEL, "tools": [], "mcp_servers": []}))
        if step[0] == "turn":
            out += [claude_assistant(n, step[2]), claude_result(step[2])]
        elif step[0] == "interrupt":
            out += [
                claude_request("interrupt"),
                {"type": "process_may_stop", "reason": "the driver closes Claude once it answers the interrupt (interruptUnlessClosed), so the turn's result may never be written"},
                claude_answer("interrupt"),
                claude_result("", interrupted=True),
            ]
    return out


for scenario, script in SCRIPTS.items():
    write(
        scenario, "claude", "claude.stream-json", "2.1.332 (written for GOAT 2)", "claude", CLAUDE_FOLLOWS,
        f"{scenario} over the Claude stream-json driver: initialize, GOAT's MCP server, then the scenario's turns.",
        claude_records(script),
    )


# Pi over --mode rpc JSON lines (goat2-engine-sdk pi): GOAT reads the session state and model
# inventory, then writes each turn as a prompt command; Pi streams the assistant message, ends the
# agent run, and GOAT's extension reports agent_settled. GOAT then checks Pi is idle (get_state)
# and reads the turn's usage (get_session_stats) before it settles the turn.
PI_STATE = {"model": {"provider": "parity", "id": "replay"}, "thinkingLevel": "off", "sessionId": "pi-parity-1",
            "isStreaming": False, "sessionFile": "<workspace>/.pi/pi-parity-1.jsonl"}
PI_MODELS = {"models": [{"provider": "parity", "id": "replay", "name": "Parity replay"}]}
PI_FOLLOWS = [
    "crates/goat2-engine-sdk/src/pi/session/factory.rs:201",
    "crates/goat2-engine-sdk/src/pi/session/factory.rs:293",
    "crates/goat2-engine-sdk/src/pi/session/pump.rs:167",
    "crates/goat2-engine-sdk/src/pi/events/translate.rs:105",
]


def pi_call(command, data=None, **params):
    frame = {"id": "<any>", "type": command, **params}
    answer = {"id": f"$request:{command}", "type": "response", "command": command, "success": True}
    if data is not None:
        answer["data"] = data
    return [expect(command, frame), emit(command, answer)]


def pi_turn_events(reply, stop="stop"):
    return [
        emit("agent_start", {"type": "agent_start"}),
        *([emit("message_update", {"type": "message_update", "message": {"role": "assistant"},
                                   "assistantMessageEvent": {"type": "text_delta", "delta": reply}})] if reply else []),
        emit("message_end", {"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": reply}] if reply else [], "stopReason": stop}}),
        emit("agent_end", {"type": "agent_end", "messages": []}),
    ]


def pi_records(script):
    out = (pi_call("get_state", PI_STATE) + pi_call("get_state", PI_STATE)
           + pi_call("get_available_models", PI_MODELS)
           + pi_call("get_state", PI_STATE))
    for n, step in enumerate(script):
        if n > 0:
            # A later turn on the live session checks its state and model again first.
            out += (pi_call("get_state", PI_STATE) + pi_call("get_available_models", PI_MODELS)
                    + pi_call("get_state", PI_STATE))
        prompt = expect("prompt", {"id": "<any>", "type": "prompt", "message": step[1], "images": [], "streamingBehavior": "<any>"})
        accepted = emit("prompt", {"id": "$request:prompt", "type": "response", "command": "prompt", "success": True})
        if step[0] == "turn":
            out += [prompt, accepted, *pi_turn_events(step[2]), emit("agent_settled", {"type": "agent_settled"})]
            out += pi_call("get_state", PI_STATE) + pi_call("get_session_stats", {})
        elif step[0] == "crash":
            out += [prompt, accepted, emit("agent_start", {"type": "agent_start"})]
        else:
            out += [prompt, accepted, emit("agent_start", {"type": "agent_start"})]
            out += pi_call("abort") + pi_call("clear_queue")
            out += [*pi_turn_events("", stop="aborted")[1:], emit("agent_settled", {"type": "agent_settled"})]
            out += pi_call("get_state", PI_STATE) + pi_call("get_session_stats", {})
    return out


for scenario, script in SCRIPTS.items():
    write(
        scenario, "pi", "pi.rpc", "0.0.0 (written for GOAT 2)", "pi", PI_FOLLOWS,
        f"{scenario} over the Pi RPC driver: session state and models, then the scenario's turns.",
        pi_records(script),
    )
