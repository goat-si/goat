use super::*;
use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode};
use goat2_engine_api::{EngineInput, EngineInputKind, McpEndpoint};

const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, sys
if "--version" in sys.argv:
    print("2.1.348 (Claude Code)")
    sys.exit()
plan = os.environ["FAKE_PLAN"].split(",")
seen = []
def out(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()
def step_stream(uuid, part, stop):
    idx = len(seen)
    out({"type": "stream_event", "event": {"type": "message_start", "message": {"id": "msg_%d" % idx}}})
    out({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": part}}})
    if stop:
        out({"type": "stream_event", "event": {"type": "message_delta", "delta": {"stop_reason": stop}}})
    out({"type": "assistant", "message": {"id": "msg_%d" % idx, "model": "claude-opus-5-6", "content": [{"type": "text", "text": part}], "stop_reason": stop}})
for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("type") == "control_request":
        out({"type": "control_response", "response": {"subtype": "success", "request_id": msg["request_id"], "response": {}}})
        continue
    if msg.get("type") != "user":
        continue
    uuid = msg["uuid"]
    seen.append(uuid)
    with open(os.environ["FAKE_LOG"], "a", encoding="utf-8") as log:
        log.write(json.dumps(msg["message"]["content"]) + "\n")
    step = plan[len(seen) - 1] if len(seen) <= len(plan) else "final"
    if step == "exit-before-start":
        sys.exit(0)
    out({"type": "command_lifecycle", "command_uuid": uuid, "state": "queued"})
    out({"type": "command_lifecycle", "command_uuid": uuid, "state": "started"})
    if step == "headers":
        val = os.environ.get("ANTHROPIC_CUSTOM_HEADERS", "") or "NONE"
        step_stream(uuid, val, "end_turn")
        out({"type": "result", "subtype": "success", "is_error": False, "result": val, "stop_reason": "end_turn", "user_message_uuids": [uuid]})
    elif step in ("pause", "max_tokens"):
        stop = "pause_turn" if step == "pause" else "max_tokens"
        part = "%s%d-" % (step[0], len(seen))
        step_stream(uuid, part, stop)
        out({"type": "result", "subtype": "success", "is_error": False, "result": part, "stop_reason": stop, "user_message_uuids": [uuid]})
    elif step == "timeout":
        part = "t%d-" % len(seen)
        step_stream(uuid, part, None)
        out({"type": "result", "subtype": "error_during_execution", "is_error": True, "terminal_reason": "server_timeout", "api_error_status": 504, "errors": ["server_timeout"], "user_message_uuids": [uuid]})
    elif step == "delta-timeout":
        idx = len(seen)
        part = "dt%d-" % idx
        out({"type": "stream_event", "event": {"type": "message_start", "message": {"id": "msg_%d" % idx}}})
        out({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": part}}})
        out({"type": "result", "subtype": "error_during_execution", "is_error": True, "terminal_reason": "server_timeout", "api_error_status": 504, "errors": ["server_timeout"], "user_message_uuids": [uuid]})
    elif step == "pause-server-tool":
        idx = len(seen)
        out({"type": "assistant", "message": {"id": "msg_%d" % idx, "model": "claude-opus-5-6", "content": [{"type": "server_tool_use", "id": "srv_1", "name": "web_search", "input": {"query": "goat"}}], "stop_reason": "pause_turn"}})
        out({"type": "result", "subtype": "success", "is_error": False, "stop_reason": "pause_turn", "user_message_uuids": [uuid]})
    elif step == "finish-server-tool":
        idx = len(seen)
        out({"type": "assistant", "message": {"id": "msg_%d" % idx, "model": "claude-opus-5-6", "content": [{"type": "web_search_tool_result", "tool_use_id": "srv_1", "content": {"ok": True}}, {"type": "text", "text": "found"}], "stop_reason": "end_turn"}})
        out({"type": "result", "subtype": "success", "is_error": False, "result": "found", "stop_reason": "end_turn", "user_message_uuids": [uuid]})
    elif step == "delta-abort":
        idx = len(seen)
        out({"type": "stream_event", "event": {"type": "message_start", "message": {"id": "msg_%d" % idx}}})
        out({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "partial answer"}}})
        out({"type": "result", "subtype": "success", "is_error": False, "terminal_reason": "aborted_streaming", "user_message_uuids": [uuid]})
    elif step == "exit-before-start":
        sys.exit(0)
    else:
        part = "end%d" % len(seen)
        step_stream(uuid, part, "end_turn")
        out({"type": "result", "subtype": "success", "is_error": False, "result": part, "stop_reason": "end_turn", "user_message_uuids": [uuid]})
"#;

struct PlanResult {
    outcome: TurnOutcome,
    texts: Vec<String>,
    phases: Vec<Option<AssistantMessagePhase>>,
    delta_ids: BTreeSet<String>,
    notices: Vec<String>,
    ordinals: Vec<(&'static str, u32)>,
    prompts: usize,
}

async fn run_plan(plan: &str, enabled: bool, extra_env: &[(&str, &str)]) -> PlanResult {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("prompts.jsonl");
    let mut options = ClaudeEngineOptions {
        same_turn_resumption: enabled,
        ..Default::default()
    };
    options.launch.binary = dir.path().join("fake-claude");
    crate::test_script::write_script(&options.launch.binary, FAKE);
    for (k, v) in [
        ("CLAUDE_CONFIG_DIR", dir.path().display().to_string()),
        ("FAKE_PLAN", plan.to_owned()),
        ("FAKE_LOG", log.display().to_string()),
    ] {
        options.launch.env.push((k.to_owned(), v));
    }
    for (k, v) in extra_env {
        options.launch.env.push(((*k).to_owned(), (*v).to_owned()));
    }
    let selection = ModelSelection {
        instance_id: ProviderInstanceId::from("claude"),
        model: "claude-opus-5-6".into(),
        options: None,
    };
    let spec = SessionSpec::new(
        ThreadId::from(format!("thr-resume-{}", util::uuid())),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("claude"),
            model_selection: selection.clone(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: dir.path().display().to_string(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "goat-session-token-0123456789".into(),
        },
    );
    let (session, mut events, _) = ClaudeEngineFactory::new(options)
        .start_claude_session(spec)
        .await
        .unwrap();
    let input = vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: InputId::from(util::uuid()),
        text: "go".into(),
        attachments: Vec::new(),
    }];
    let settings = TurnSettings::new(selection, RuntimeMode::FullAccess);
    assert!(matches!(
        session.start_turn(input, &settings).await,
        TurnStartResult::Accepted { .. }
    ));
    let (mut texts, mut phases, mut delta_ids, mut notices, mut ordinals) = (
        Vec::new(),
        Vec::new(),
        BTreeSet::new(),
        Vec::new(),
        Vec::new(),
    );
    let outcome = loop {
        let ev = tokio::time::timeout(Duration::from_secs(15), events.recv())
            .await
            .expect("turn finishes")
            .expect("event");
        match ev {
            EngineEvent::TextDelta { item_id, .. } => {
                delta_ids.insert(item_id.to_string());
            }
            EngineEvent::ItemCompleted { item, .. } => match item.body {
                TurnItemBody::AssistantMessage { text, phase, .. } => {
                    texts.push(text);
                    phases.push(phase);
                    ordinals.push(("msg", item.ordinal));
                }
                TurnItemBody::SystemNotice { message, .. } => {
                    notices.push(message);
                    ordinals.push(("notice", item.ordinal));
                }
                _ => {}
            },
            EngineEvent::TurnFinished { outcome, .. } => break outcome,
            _ => {}
        }
    };
    session.shutdown().await;
    let prompts = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .count();
    PlanResult {
        outcome,
        texts,
        phases,
        delta_ids,
        notices,
        ordinals,
        prompts,
    }
}

#[test]
fn resumption_beta_header_merges_without_clobbering_or_duplicating() {
    assert_eq!(
        merge_resumption_beta_headers(None),
        format!("anthropic-beta: {RESUMPTION_BETA}")
    );
    let merged = merge_resumption_beta_headers(Some(
        "X-Custom: 1\nAnthropic-Beta: a-1, b-2\nanthropic-beta: b-2, c-3",
    ));
    assert_eq!(
        merged,
        format!("X-Custom: 1\nanthropic-beta: a-1,b-2,c-3,{RESUMPTION_BETA}")
    );
    assert_eq!(merge_resumption_beta_headers(Some(&merged)), merged);
}

#[tokio::test]
async fn opt_in_gate_controls_beta_header_and_pause_turn_continuation() {
    let off_headers = run_plan("headers", false, &[]).await;
    assert_eq!(off_headers.texts, ["NONE"]);
    let off = run_plan("pause,final", false, &[]).await;
    assert_eq!(
        (off.outcome, off.texts, off.prompts),
        (TurnOutcome::Done, vec!["p1-".into()], 1)
    );
    // With resumption off, a delta-only interrupted/aborted turn emits NO completed assistant item
    // so the host keeps the unfinished stream as Interrupted and preserves `last_answer`.
    let aborted = run_plan("delta-abort", false, &[]).await;
    assert_eq!(aborted.outcome, TurnOutcome::Interrupted);
    assert!(
        aborted.texts.is_empty(),
        "delta-only aborted turn must not emit a completed assistant item: {:?}",
        aborted.texts
    );
    assert_eq!(aborted.delta_ids.len(), 1);
    let on = run_plan(
        "headers",
        true,
        &[(
            "ANTHROPIC_CUSTOM_HEADERS",
            "X-Trace: 1\nanthropic-beta: base-1",
        )],
    )
    .await;
    assert_eq!(
        on.texts,
        [format!(
            "X-Trace: 1\nanthropic-beta: base-1,{RESUMPTION_BETA}"
        )]
    );
}

#[tokio::test]
async fn pause_turn_max_tokens_timeout_stitch_and_cap_at_three_continuations() {
    // Delta-only timeouts (first & middle segments, zero assistant snapshot) + max_tokens stitch cleanly.
    let res = run_plan("delta-timeout,max_tokens,delta-timeout,final", true, &[]).await;
    assert_eq!(res.outcome, TurnOutcome::Done);
    assert_eq!(res.texts, ["dt1-m2-dt3-end4"]);
    assert_eq!(
        res.delta_ids.len(),
        1,
        "deltas stitched into one item: {:?}",
        res.delta_ids
    );
    assert!(res.notices.is_empty());
    assert_eq!(res.prompts, 4);

    // pause_turn with open server_tool_use continues and completes the server tool cleanly.
    let srv = run_plan("pause-server-tool,finish-server-tool", true, &[]).await;
    assert_eq!(
        (srv.outcome, srv.texts, srv.prompts),
        (TurnOutcome::Done, vec!["found".into()], 2)
    );

    // EOF before continuation starts settles as FinalAnswer (not Commentary).
    let eof = run_plan("pause,exit-before-start", true, &[]).await;
    assert_eq!(eof.outcome, TurnOutcome::Done);
    assert_eq!(eof.texts, ["p1-"]);
    assert_eq!(eof.phases, [Some(AssistantMessagePhase::FinalAnswer)]);

    // 4 consecutive pause_turn stops hit cap 3, with the warning notice ordered AFTER the answer.
    let capped = run_plan("pause,pause,pause,pause,final", true, &[]).await;
    assert_eq!(capped.outcome, TurnOutcome::Done);
    assert_eq!(capped.texts, ["p1-p2-p3-p4-"]);
    assert_eq!(capped.notices.len(), 1);
    assert_eq!(capped.prompts, MAX_SAME_TURN_CONTINUATIONS + 1);
    assert_eq!(capped.ordinals.first().map(|(k, _)| *k), Some("msg"));
    assert_eq!(capped.ordinals.last().map(|(k, _)| *k), Some("notice"));
}
