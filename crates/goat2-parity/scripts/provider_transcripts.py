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
        "restarts_after_interrupt": True,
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
        "restarts_after_interrupt": True,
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
}


def acp_turns(script, s, restarts_after_interrupt):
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
                *([{"type": "process_may_stop", "reason": "the driver restarts the agent right after session/cancel (restart_after_interrupt), so the cancel may not be read before the process stops"}] if restarts_after_interrupt else []),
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
            "model": MODEL,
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


for scenario, script in SCRIPTS.items():
    for provider, spec in ACP.items():
        s = spec["session"]
        write(
            scenario, provider, "acp", spec["version"], {"acp": {"flavor": provider}}, spec["follows"],
            f"{scenario} over the {provider} ACP driver: the provider's session setup, then the scenario's turns.",
            spec["setup"](s) + acp_turns(script, s, spec["restarts_after_interrupt"]),
        )
