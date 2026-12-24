//! Deterministic inputs: contract fixtures scaled to realistic sizes, and turns as agents write them.

use goat2_contracts::{LogEvent, ThreadCreated};
use serde_json::{Value, json};

macro_rules! fixture {
    ($path:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!(
            "../../../goat2-contracts/tests/fixtures/",
            $path
        )))
        .expect($path)
    };
}

/// A thread as the store creates it, with `title` and an optional parent.
pub fn created(title: &str, parent: Option<&str>) -> ThreadCreated {
    let mut value = fixture!("log_line/thread_created.json");
    value["title"] = json!(title);
    if let Some(parent) = parent {
        value["parent"] = json!({"threadId": parent, "byItemId": "item_spawn_agents"});
    }
    let line: goat2_contracts::LogLine = serde_json::from_value(value).expect("thread.created");
    match line.event {
        LogEvent::ThreadCreated(created) => *created,
        _ => unreachable!(),
    }
}

/// One completed item of `run` in thread `thread`.
pub fn item(thread: &str, run: &str, id: &str, body: Value) -> LogEvent {
    let mut value = json!({
        "id": id, "threadId": thread, "runId": run, "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 0,
        "status": "completed", "title": null, "startedAt": "2026-12-11T10:00:01Z",
        "completedAt": "2026-12-11T10:00:02Z", "updatedAt": "2026-12-11T10:00:02Z",
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
        run_id: run.into(),
        item: serde_json::from_value(value).expect("turn item"),
        engine_locator: None,
        blob: None,
        full_item: None,
    }))
}

/// The same item while it runs (`item_started`; never written to the log).
pub fn running_item(thread: &str, run: &str, id: &str, body: Value) -> goat2_contracts::TurnItem {
    let mut value = json!({
        "id": id, "threadId": thread, "runId": run, "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 0,
        "status": "running", "title": null, "startedAt": "2026-12-11T10:00:01Z",
        "completedAt": null, "updatedAt": "2026-12-11T10:00:01Z",
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    serde_json::from_value(value).expect("running turn item")
}

pub fn input(n: usize, text: &str) -> LogEvent {
    serde_json::from_value(json!({
        "type": "input.accepted", "inputId": format!("in_{n:04}"), "from": {"kind": "user"},
        "mode": "followup", "text": text, "clientRequestId": format!("c_{n}"),
    }))
    .expect("input.accepted")
}

pub fn run_started(run: &str, input_id: &str) -> LogEvent {
    LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: run.into(),
        input_ids: vec![input_id.into()],
        generation: 1,
        engine_ref: None,
    })
}

pub fn run_finished(run: &str) -> LogEvent {
    LogEvent::RunFinished(goat2_contracts::RunFinished {
        stopped_by: None,
        run_id: run.into(),
        outcome: goat2_contracts::RunOutcome::Completed,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    })
}

pub fn archived() -> LogEvent {
    serde_json::from_value(
        json!({"type": "thread.changed", "archivedAt": "2026-12-01T09:00:00.000Z"}),
    )
    .expect("thread.changed archivedAt")
}

/// One tool-heavy turn as an agent writes it: the prompt, then six rounds of reasoning, three shell
/// commands (their output goes to blobs, as the store seals it), a tool call and a progress note,
/// then a file change and a Markdown answer.
pub fn tool_heavy_turn(thread: &str, n: usize) -> Vec<LogEvent> {
    let run = format!("run_{n:02}");
    let mut events = vec![
        input(
            n,
            &format!(
                "Turn {n}: find why the replay sends every tool line and make it cheaper for phones."
            ),
        ),
        run_started(&run, &format!("in_{n:04}")),
    ];
    for round in 0..6 {
        events.push(item(thread, &run, &format!("{run}_r{round}"), json!({"type": "reasoning", "streaming": false,
            "text": "**Tracing the replay path**\n\nThe fresh tail scan reads backwards page by page and keeps whole turns; the cost is in item lines, not in checkpoints. ".repeat(2)})));
        for cmd in 0..3 {
            events.push(item(thread, &run, &format!("{run}_c{round}_{cmd}"), json!({"type": "command_execution",
                "input": format!("rg -n 'fn (do_replay|scan_fresh_tail|replay_once)' crates/goat2-host-ws/src/ws --context {cmd}"),
                "commandActions": [{"type": "search", "command": "rg", "query": "fn do_replay", "path": "crates/goat2-host-ws/src/ws"}],
                "output": format!("crates/goat2-host-ws/src/ws/replay.rs:{}:pub(super) async fn do_replay(\n", 600 + cmd).repeat(40),
                "exitCode": 0})));
        }
        events.push(item(thread, &run, &format!("{run}_t{round}"), json!({"type": "dynamic_tool", "toolName": "goat_call",
            "input": {"path": "thread.read", "args": {"threadId": format!("thr_{round}"), "limit": 50, "before": 1200 + round}}})));
        events.push(item(thread, &run, &format!("{run}_n{round}"), json!({"type": "assistant_message", "messageId": format!("{run}_n{round}"), "streaming": false,
            "text": "The scan keeps whole turns; next I check how many of these lines a phone needs."})));
    }
    events.push(item(thread, &run, &format!("{run}_f"), json!({"type": "file_change", "fileName": "crates/goat2-host-ws/src/ws/replay.rs",
        "additions": 12, "deletions": 2, "diffStr": "@@ -540,6 +540,12 @@\n+    let (lines, folded) = if budget.fold_settled {\n+        fold_settled_turns(lines)\n+    } else {\n+        (lines, Vec::new())\n+    };\n"})));
    events.push(item(thread, &run, &format!("{run}_a"), json!({"type": "assistant_message", "messageId": format!("{run}_a"), "streaming": false, "phase": "final_answer",
        "text": format!("## Turn {n}\n\nFresh replays now fold settled turns when the client asks.\n\n- The latest turn is always whole.\n- Each folded turn has a digest with its seq range.\n- `read_page` expands a digest.\n\nTests: `cargo test -p goat2-host-ws` passed.")})));
    events.push(run_finished(&run));
    events
}

/// A short turn: prompt, one reasoning step, one command, the answer.
pub fn short_turn(thread: &str, n: usize) -> Vec<LogEvent> {
    let run = format!("run_{n:04}");
    vec![
        input(
            n,
            &format!("Step {n}: check the next file and tell me what changed."),
        ),
        run_started(&run, &format!("in_{n:04}")),
        item(
            thread,
            &run,
            &format!("{run}_r"),
            json!({"type": "reasoning", "streaming": false, "text": "Reading the file that changed in the last commit."}),
        ),
        item(
            thread,
            &run,
            &format!("{run}_c"),
            json!({"type": "command_execution", "input": format!("git show --stat HEAD~{}", n % 50), "exitCode": 0, "output": " 2 files changed, 14 insertions(+), 3 deletions(-)\n"}),
        ),
        item(
            thread,
            &run,
            &format!("{run}_a"),
            json!({"type": "assistant_message", "messageId": format!("{run}_a"), "streaming": false, "phase": "final_answer",
            "text": format!("Step {n}: two files changed; the parser now keeps whole turns and the test covers the cut.")}),
        ),
        run_finished(&run),
    ]
}

/// The host settings of the contract fixture, with `mcp` external MCP servers configured.
pub fn settings(mcp: usize) -> goat2_contracts::HostSettings {
    let mut value = fixture!("host_frame/settings.json")["settings"].clone();
    let (http, stdio) = (
        fixture!("mcp_server_config/http.json"),
        fixture!("mcp_server_config/stdio.json"),
    );
    let names = [
        "linear",
        "github",
        "notion",
        "sentry",
        "figma",
        "slack",
        "postgres",
        "filesystem",
        "playwright",
        "context7",
        "jira",
        "datadog",
    ];
    let mut servers = serde_json::Map::new();
    for n in 0..mcp {
        let mut server = if n % 2 == 0 {
            http.clone()
        } else {
            stdio.clone()
        };
        if let Some(url) = server.get_mut("url") {
            *url = json!(format!(
                "https://mcp.{}.example.com/mcp",
                names[n % names.len()]
            ));
        }
        servers.insert(format!("{}-{n}", names[n % names.len()]), server);
    }
    value["mcpServers"] = Value::Object(servers);
    serde_json::from_value(value).expect("host settings")
}

/// Four provider instances from the contract fixtures.
pub fn providers() -> Vec<goat2_contracts::ServerProviderEntry> {
    [
        ("codex", fixture!("server_provider_entry/codex.json")),
        (
            "codex-work",
            fixture!("server_provider_entry/codex_configured.json"),
        ),
        (
            "codex-team",
            fixture!("server_provider_entry/codex_signing_in.json"),
        ),
        ("codex-usage", fixture!("server_provider_entry/usage.json")),
    ]
    .into_iter()
    .map(|(id, mut entry)| {
        entry["instanceId"] = json!(id);
        serde_json::from_value(entry).expect("provider entry")
    })
    .collect()
}

/// A keybindings file with `n` overrides of the built-in defaults (the file holds only overrides).
pub fn keybindings(n: usize) -> Vec<goat2_contracts::KeybindingEntry> {
    let commands = [
        "palette.open",
        "sidebar.toggle",
        "thread.new",
        "thread.next",
        "thread.previous",
        "composer.focus",
        "terminal.toggle",
        "search.open",
        "settings.open",
        "diff.toggle",
        "bot.open",
        "fleet.open",
    ];
    let file = fixture!("keybindings_file/example.json");
    let template = file["bindings"][0].clone();
    (0..n)
        .map(|i| {
            let mut entry = template.clone();
            entry["command"] = json!(commands[i % commands.len()]);
            entry["key"] = json!(format!("mod+shift+{}", (b'a' + i as u8 % 26) as char));
            serde_json::from_value(entry).expect("keybinding")
        })
        .collect()
}

pub fn projects(n: usize) -> Vec<goat2_contracts::Project> {
    let template = fixture!("project/example.json");
    (0..n)
        .map(|i| {
            let mut p = template.clone();
            p["id"] = json!(format!("prj_{i:02}"));
            p["title"] = json!(format!("project-{i:02}"));
            p["workspaceRoot"] = json!(format!("/Users/me/Developer/project-{i:02}"));
            serde_json::from_value(p).expect("project")
        })
        .collect()
}

pub fn inbox(n: usize) -> Vec<goat2_contracts::decision::DecisionItem> {
    let templates = [
        fixture!("decision_item/open_decision.json"),
        fixture!("decision_item/pending_request.json"),
    ];
    (0..n)
        .map(|i| {
            let mut item = templates[i % 2].clone();
            item["id"] = json!(format!("decision:{i:04}"));
            serde_json::from_value(item).expect("decision item")
        })
        .collect()
}

pub fn fleet(machines: usize) -> goat2_contracts::FleetSnapshot {
    let template = fixture!("fleet_machine/example.json");
    let machines: Vec<Value> = (0..machines)
        .map(|i| {
            let mut m = template.clone();
            m["status"]["machine"] = json!({"nodeId": format!("node-{i:02}-7f3k2q9x1m4v8b6n5c0z"), "name": format!("Machine {i:02}")});
            m["sample"]["cpuPercent"] = json!(5 + i * 7 % 60);
            m["sample"]["admission"]["running"] = json!(i % 4);
            m
        })
        .collect();
    serde_json::from_value(json!({"machines": machines})).expect("fleet snapshot")
}
