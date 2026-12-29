use super::*;
use serde_json::json;

#[cfg(unix)]
const CHILD: &str = "1bd56ad6-8454-440f-8cd8-e7a90e0bc654";

fn lines(steps: &[Value]) -> Vec<u8> {
    steps
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        .into_bytes()
}

/// The step shapes agy 1.5.20 writes (contents replaced).
fn run() -> Vec<Value> {
    vec![
        json!({"step_index":0, "source":"SYSTEM", "type":"SYSTEM_MESSAGE", "status":"DONE", "created_at":"2026-12-01T03:00:00Z", "content":"SYSTEM_CANARY instructions"}),
        json!({"step_index":1, "source":"USER_EXPLICIT", "type":"USER_INPUT", "status":"DONE", "created_at":"2026-12-01T03:00:01Z", "content":"Find the failing test"}),
        json!({"step_index":2, "source":"MODEL", "type":"PLANNER_RESPONSE", "status":"DONE", "created_at":"2026-12-01T03:00:05Z",
                   "model":"gemini-4-neon-high", "input_tokens":100, "cache_read_tokens":0, "output_tokens":20, "thinking":"THINKING_CANARY",
                   "content":"Running the tests.", "tool_calls":[{"name":"run_command", "args":{"CommandLine":"ARGS_CANARY cargo test"}}]}),
        json!({"step_index":3, "source":"MODEL", "type":"GENERIC", "status":"DONE", "created_at":"2026-12-01T03:01:05Z", "content":"test a ... FAILED with token sk-ant-api03-SECRETSECRETSECRETSECRETSECRETSECRET"}),
        json!({"step_index":4, "source":"MODEL", "type":"PLANNER_RESPONSE", "status":"DONE", "created_at":"2026-12-01T03:02:00Z",
                   "model":"gemini-4-neon-high", "content":"The failing test is a.", "tool_calls":[]}),
    ]
}

#[test]
fn a_run_yields_steps_model_duration_and_final_answer() {
    let transcript = parse_transcript(&lines(&run()));
    assert_eq!(transcript.model.as_deref(), Some("gemini-4-neon-high"));
    // First to last step, the instructions' step included.
    assert_eq!(transcript.duration_ms, Some(120_000));
    assert_eq!(
        transcript.final_response.as_deref(),
        Some("The failing test is a.")
    );
    let kinds: Vec<_> = transcript.steps.iter().map(|s| s.kind).collect();
    assert_eq!(
        kinds,
        [
            StepKind::Input,
            StepKind::Model,
            StepKind::ToolOutput,
            StepKind::Model
        ]
    );
    assert_eq!(transcript.steps[1].tools, ["run_command"]);
    let activity = transcript.activity();
    assert!(!activity.truncated);
    let wire = serde_json::to_value(&activity).unwrap();
    assert_eq!(wire["steps"][1]["kind"], "model");
    assert_eq!(wire["steps"][1]["tools"], json!(["run_command"]));
    assert_eq!(wire["steps"][1]["model"], "gemini-4-neon-high");
    assert_eq!(wire["steps"][2]["kind"], "tool_output");
    assert!(wire["steps"][0].get("error").is_none());
    assert!(!transcript.truncated);
    let shown = format!("{transcript:?}");
    for hidden in [
        "SYSTEM_CANARY",
        "THINKING_CANARY",
        "ARGS_CANARY",
        "SECRETSECRET",
    ] {
        assert!(
            !shown.contains(hidden),
            "{hidden} reached the reader's output"
        );
    }
}

#[test]
fn bounds_hold_for_long_texts_many_steps_and_bad_lines() {
    let mut steps = vec![
        json!("not an object"),
        json!({"type":"GENERIC", "content":"x".repeat(10_000)}),
    ];
    for n in 0..(MAX_STEPS + 5) {
        steps.push(json!({"type":"PLANNER_RESPONSE", "content":format!("step {n}"), "tool_calls":(0..40).map(|i| json!({"name":format!("tool{i}")})).collect::<Vec<_>>()}));
    }
    let mut bytes = lines(&steps);
    bytes.extend_from_slice(b"\n{broken");
    let transcript = parse_transcript(&bytes);
    assert_eq!(transcript.steps.len(), MAX_STEPS);
    assert!(transcript.truncated);
    assert_eq!(
        transcript.steps.last().unwrap().text.as_deref(),
        Some(&*format!("step {}", MAX_STEPS + 4))
    );
    assert!(transcript.steps.iter().all(|s| s.tools.len() <= MAX_TOOLS));
    let long = parse_transcript(&lines(&[
        json!({"type":"GENERIC", "content":"x".repeat(10_000)}),
    ]));
    let text = long.steps[0].text.as_deref().unwrap();
    assert_eq!(text.encode_utf16().count(), MAX_TEXT_CHARS);
    assert!(text.ends_with(CUT_MARKER));
    // Astral characters count two UTF-16 units each.
    let wide = parse_transcript(&lines(&[
        json!({"type":"GENERIC", "content":"😀".repeat(5000)}),
    ]));
    assert!(
        wide.steps[0]
            .text
            .as_deref()
            .unwrap()
            .encode_utf16()
            .count()
            <= MAX_TEXT_CHARS
    );
    // Long texts in every step: the newest steps that fit in the total are kept.
    let heavy: Vec<Value> = (0..MAX_STEPS)
        .map(|n| json!({"type":"GENERIC", "content":format!("{n} {}", "z".repeat(8000))}))
        .collect();
    let heavy = parse_transcript(&lines(&heavy)).activity();
    assert!(heavy.truncated);
    assert!(heavy.steps.len() < MAX_STEPS && !heavy.steps.is_empty());
    assert!(
        heavy
            .steps
            .last()
            .and_then(|s| s.text.as_deref())
            .unwrap()
            .starts_with(&format!("{} ", MAX_STEPS - 1))
    );
    // The contract's own serializer accepts it (it refuses anything over the bound).
    let bytes = serde_json::to_vec(&heavy).expect("within the contract bound");
    assert!(bytes.len() <= MAX_ACTIVITY_BYTES);
    let round: goat2_contracts::SubagentActivity = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(round, heavy);
    // A model that only called tools: its last text is the answer.
    let only_tools = parse_transcript(&lines(&[
        json!({"type":"PLANNER_RESPONSE", "content":"working", "tool_calls":[{"name":"x"}]}),
    ]));
    assert_eq!(only_tools.final_response.as_deref(), Some("working"));
    assert_eq!(parse_transcript(b""), SubagentTranscript::default());
}

#[cfg(unix)]
#[test]
fn only_a_uuid_inside_the_profile_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let logs = profile.join(format!(
        "antigravity-acp/brain/{CHILD}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("transcript.jsonl"), lines(&run())).unwrap();
    let path = transcript_path(&profile, &CHILD.to_ascii_uppercase()).expect("found");
    assert_eq!(read_transcript(&path).unwrap().steps.len(), 4);
    for bad in ["../x", "not-a-uuid", "", &format!("{CHILD}/../{CHILD}")] {
        assert_eq!(transcript_path(&profile, bad), None, "{bad}");
    }
    assert_eq!(transcript_path(Path::new(""), CHILD), None);
    // A transcript linked from outside the profile is not read.
    let other = "2bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let outside = dir.path().join("outside.jsonl");
    std::fs::write(&outside, lines(&run())).unwrap();
    let link_dir = profile.join(format!(
        "antigravity-acp/brain/{other}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&link_dir).unwrap();
    std::os::unix::fs::symlink(&outside, link_dir.join("transcript.jsonl")).unwrap();
    assert_eq!(transcript_path(&profile, other), None);
}

#[test]
fn a_large_file_keeps_its_newest_part() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let filler = json!({"type":"GENERIC", "content":"y".repeat(1024)}).to_string();
    let mut body = String::new();
    while (body.len() as u64) < MAX_READ_BYTES + 4096 {
        body.push_str(&filler);
        body.push('\n');
    }
    body.push_str(&json!({"type":"PLANNER_RESPONSE", "content":"last answer"}).to_string());
    std::fs::write(&path, body).unwrap();
    let transcript = read_transcript(&path).unwrap();
    assert!(transcript.truncated);
    assert_eq!(transcript.final_response.as_deref(), Some("last answer"));
    assert!(transcript.steps.len() <= MAX_STEPS);
}

#[test]
fn the_sessions_own_token_and_home_never_reach_the_activity() {
    // Review P1 (cc-03): GOAT's MCP token is 64 bare hex characters, which the shared ruleset
    // does not catch; the session's own redaction must, before any text is cut.
    let token = "a1".repeat(32);
    let home = "/Users/someone/.goat2-dev/providers/antigravity/abc";
    let redaction = crate::tool_redaction::ToolRedaction::new(&token, Some(Path::new(home)));
    let scrub = |text: &str| redaction.replace_all(text);
    // A token that straddles the 4096-unit cut, starting 20 units before it.
    let straddle = format!(
        "{}{token}",
        "x".repeat(MAX_TEXT_CHARS - 20 - CUT_MARKER.encode_utf16().count())
    );
    let steps = lines(&[
        json!({"type":"GENERIC", "content":token.clone()}),
        json!({"type":"GENERIC", "content":format!("x-goat-token: {token}")}),
        json!({"type":"GENERIC", "content":format!("config at {home}/antigravity-acp/mcp.json")}),
        json!({"type":"GENERIC", "content":straddle}),
        json!({"type":"PLANNER_RESPONSE", "model":format!("m-{token}"), "content":format!("{}{token}", "y".repeat(MAX_TEXT_CHARS - 30)),
                   "tool_calls":[{"name":format!("t{token}")}, {"name":"run_command"}]}),
    ]);
    // Fail-before: the shared ruleset alone leaves the token in.
    let plain = serde_json::to_string(&parse_transcript(&steps).activity()).unwrap();
    assert!(plain.contains(&token));
    assert!(plain.contains(&token[..20]));
    let transcript = parse_transcript_with(&steps, &scrub);
    let activity = serde_json::to_string(&transcript.activity()).unwrap();
    let answer = transcript.final_response.clone().unwrap();
    // No piece of the token survives, not even the prefix a cut would leave.
    for leaked in [&token[..12], home] {
        assert!(!activity.contains(leaked), "{activity}");
        assert!(!answer.contains(leaked), "{answer}");
    }
    assert_eq!(transcript.model, None);
    assert_eq!(transcript.steps[4].tools, ["run_command"]);
    assert!(activity.contains(crate::tool_redaction::REDACTED_CREDENTIAL));
    assert!(transcript.steps.iter().all(|s| {
        s.text
            .as_deref()
            .is_none_or(|t| t.encode_utf16().count() <= MAX_TEXT_CHARS)
    }));
}

#[test]
fn default_settlement_policy_matches_spec_durations() {
    let policy = default_settlement_policy();
    assert_eq!(policy.settle_delay, Duration::from_secs(3));
    assert_eq!(policy.poll_interval, Duration::from_secs(10));
    assert_eq!(policy.ceiling, Duration::from_secs(30));
}

#[test]
fn session_turn_done_requires_new_terminal_planner_response_without_tool_calls() {
    // Turn 1 completes cleanly with terminal PLANNER_RESPONSE (status: DONE, tool_calls: []).
    let turn1 = run();
    let state1 = parse_session_turn(&lines(&turn1), TranscriptBaseline::default());
    assert!(state1.turn_done);
    assert!(state1.has_turn_usage);
    assert_eq!(state1.latest_baseline.step_count, 5);
    assert_eq!(state1.latest_baseline.last_step_index, Some(4));

    // Turn 2 starts from Turn 1's baseline: prior DONE must NEVER falsely settle Turn 2.
    let before_turn2 = parse_session_turn(&lines(&turn1), state1.latest_baseline);
    assert!(!before_turn2.turn_done);
    assert!(!before_turn2.has_turn_usage);

    // Turn 2 appends USER_INPUT + PLANNER_RESPONSE with non-empty tool_calls: NOT done.
    let mut turn2 = turn1.clone();
    turn2
        .push(json!({"step_index":5, "type":"USER_INPUT", "status":"DONE", "content":"Run tests"}));
    turn2.push(
        json!({"step_index":6, "type":"PLANNER_RESPONSE", "status":"DONE",
            "input_tokens":200, "cache_read_tokens":80, "output_tokens":40,
            "content":"Running tests.", "tool_calls":[{"name":"run_command"}]}),
    );
    let in_flight_tool = parse_session_turn(&lines(&turn2), state1.latest_baseline);
    assert!(
        !in_flight_tool.turn_done,
        "non-empty tool_calls must never settle early"
    );
    assert!(in_flight_tool.has_turn_usage);

    // Tool output arrives (GENERIC): still NOT done.
    turn2.push(json!({"step_index":7, "type":"GENERIC", "status":"DONE", "content":"ok"}));
    assert!(!parse_session_turn(&lines(&turn2), state1.latest_baseline).turn_done);

    // Planner still streaming (status != DONE): still NOT done.
    let mut streaming = turn2.clone();
    streaming.push(
        json!({"step_index":8, "type":"PLANNER_RESPONSE", "status":"RUNNING",
            "content":"Almost done", "tool_calls":[]}),
    );
    assert!(!parse_session_turn(&lines(&streaming), state1.latest_baseline).turn_done);

    // Planner status ERROR: NOT done.
    let mut errored = turn2.clone();
    errored.push(
        json!({"step_index":8, "type":"PLANNER_RESPONSE", "status":"ERROR",
            "content":"Failed", "tool_calls":[]}),
    );
    assert!(!parse_session_turn(&lines(&errored), state1.latest_baseline).turn_done);

    // Malformed non-array tool_calls fails closed: NOT done.
    let mut malformed_tools = turn2.clone();
    malformed_tools.push(
        json!({"step_index":8, "type":"PLANNER_RESPONSE", "status":"DONE",
            "content":"Weird", "tool_calls":"run_command"}),
    );
    assert!(!parse_session_turn(&lines(&malformed_tools), state1.latest_baseline).turn_done);

    // Terminal PLANNER_RESPONSE with status: DONE and tool_calls: [] -> settled!
    turn2.push(
        json!({"step_index":8, "type":"PLANNER_RESPONSE", "status":"DONE",
            "input_tokens":300, "cache_read_tokens":150, "output_tokens":50,
            "reasoning_output_tokens":20, "content":"All tests pass.", "tool_calls":[]}),
    );
    let settled = parse_session_turn(&lines(&turn2), state1.latest_baseline);
    assert!(settled.turn_done);
    assert!(settled.has_turn_usage);

    // A subsequent SYSTEM_MESSAGE or USER_INPUT invalidates DONE until a new planner turn finishes.
    let mut with_followup = turn2.clone();
    with_followup.push(json!({"step_index":9, "type":"SYSTEM_MESSAGE", "status":"DONE", "content":"subagent done"}));
    assert!(!parse_session_turn(&lines(&with_followup), state1.latest_baseline).turn_done);

    // Step-count baseline also works when steps omit `step_index`.
    let no_index = vec![
        json!({"type":"USER_INPUT", "status":"DONE", "content":"hi"}),
        json!({"type":"PLANNER_RESPONSE", "status":"DONE", "content":"done", "tool_calls":[]}),
    ];
    let base = parse_session_turn(&lines(&no_index), TranscriptBaseline::default());
    assert!(base.turn_done);
    assert!(!parse_session_turn(&lines(&no_index), base.latest_baseline).turn_done);
}

#[test]
fn session_turn_aggregates_cumulative_and_last_step_token_usage() {
    let steps = vec![
        json!({"step_index":0, "type":"USER_INPUT", "status":"DONE", "content":"go"}),
        json!({"step_index":1, "type":"PLANNER_RESPONSE", "status":"DONE",
                "input_tokens":100, "cache_read_tokens":20, "output_tokens":30,
                "reasoning_output_tokens":10, "tool_calls":[{"name":"read_file"}]}),
        json!({"step_index":2, "type":"GENERIC", "status":"DONE", "content":"file contents"}),
        json!({"step_index":3, "type":"PLANNER_RESPONSE", "status":"DONE",
                "input_tokens":250, "cache_read_tokens":120, "output_tokens":50,
                "reasoning_output_tokens":15, "content":"Summary.", "tool_calls":[]}),
    ];
    let state = parse_session_turn(&lines(&steps), TranscriptBaseline::default());
    assert!(state.turn_done);
    assert!(state.has_turn_usage);
    let usage = state.usage.expect("usage snapshot");
    assert_eq!(usage.used_tokens, 300);
    assert_eq!(usage.total_processed_tokens, Some(430));
    assert_eq!(usage.input_tokens, Some(350));
    assert_eq!(usage.cached_input_tokens, Some(140));
    assert_eq!(usage.output_tokens, Some(80));
    assert_eq!(usage.reasoning_output_tokens, Some(25));
    assert_eq!(usage.last_used_tokens, Some(300));
    assert_eq!(usage.last_input_tokens, Some(250));
    assert_eq!(usage.last_cached_input_tokens, Some(120));
    assert_eq!(usage.last_output_tokens, Some(50));
    assert_eq!(usage.last_reasoning_output_tokens, Some(15));
    // Valid wire serialization under contract safe_u64 limits.
    let encoded = serde_json::to_value(&usage).expect("serializes cleanly");
    let decoded: goat2_contracts::ThreadTokenUsageSnapshot =
        serde_json::from_value(encoded).expect("round-trips cleanly");
    assert_eq!(decoded, usage);

    // Zero-token transcript yields no usage snapshot.
    let zero = parse_session_turn(
        &lines(&[
            json!({"type":"PLANNER_RESPONSE", "status":"DONE", "content":"ok", "tool_calls":[]}),
        ]),
        TranscriptBaseline::default(),
    );
    assert!(zero.turn_done);
    assert!(!zero.has_turn_usage);
    assert_eq!(zero.usage, None);
}

/// Live bot audit 2026-12-07: an Antigravity bot at 192,757 tokens reported no context
/// window, so neither the fast tier's 60% guard nor the bot's context budget could see it.
#[test]
fn session_turn_usage_carries_the_models_context_window() {
    let step = |model: &str| {
        vec![
            json!({"step_index":0, "type":"USER_INPUT", "status":"DONE", "content":"go"}),
            json!({"step_index":1, "type":"PLANNER_RESPONSE", "status":"DONE", "model": model,
                    "input_tokens":192_000, "cache_read_tokens":0, "output_tokens":757,
                    "content":"ok", "tool_calls":[]}),
        ]
    };
    for (model, max, compact) in [
        ("gemini-4-hydrogen", Some(1_048_576), None),
        ("gemini-4-neon-high", Some(1_048_576), None),
        ("gemini-4-carbon-high", Some(1_048_576), None),
        ("gemini-helium-xhigh", Some(1_048_576), None),
        ("gemini-pro-orchestrator-neon", Some(1_048_576), None),
        ("claude-opus-5-5", Some(1_000_000), Some(256_000)),
        ("claude-sonnet-5-5", Some(1_000_000), Some(256_000)),
        ("some-future-model", None, None),
    ] {
        let state = parse_session_turn(&lines(&step(model)), TranscriptBaseline::default());
        let usage = state.usage.expect("usage snapshot");
        assert_eq!(usage.used_tokens, 192_757, "{model}");
        assert_eq!(usage.max_tokens, max, "{model}");
        assert_eq!(usage.auto_compact_threshold, compact, "{model}");
        // agy compacts every model on its own; only the point is unknown for some.
        assert_eq!(usage.compacts_automatically, Some(true), "{model}");
    }
}

#[cfg(unix)]
#[test]
fn inspect_session_turn_refuses_symlink_escape_and_non_uuid() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let logs = profile.join(format!(
        "antigravity-acp/brain/{CHILD}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("transcript.jsonl"), lines(&run())).unwrap();

    let ok = inspect_session_turn(&profile, CHILD, TranscriptBaseline::default())
        .expect("valid uuid inside profile");
    assert!(ok.turn_done);
    assert!(ok.usage.is_some());

    for bad in [
        "../escape",
        "not-a-uuid",
        "",
        &format!("{CHILD}/../{CHILD}"),
    ] {
        assert_eq!(
            inspect_session_turn(&profile, bad, TranscriptBaseline::default()),
            None,
            "{bad}"
        );
    }
    assert_eq!(
        inspect_session_turn(Path::new(""), CHILD, TranscriptBaseline::default()),
        None
    );

    let escaped = "3bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let outside = dir.path().join("outside.jsonl");
    std::fs::write(&outside, lines(&run())).unwrap();
    let link_dir = profile.join(format!(
        "antigravity-acp/brain/{escaped}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&link_dir).unwrap();
    std::os::unix::fs::symlink(&outside, link_dir.join("transcript.jsonl")).unwrap();
    assert_eq!(
        inspect_session_turn(&profile, escaped, TranscriptBaseline::default()),
        None
    );
}

#[test]
fn strips_antigravity_timestamp_header_from_tool_outputs() {
    let transcript = parse_transcript(&lines(&[json!({
        "step_index": 2,
        "type": "GENERIC",
        "status": "DONE",
        "created_at": "2026-12-09T11:48:36Z",
        "content": "Created At: 2026-12-09T20:48:36+09:00\nCompleted At: 2026-12-09T20:48:38+09:00\nShowing lines 1-63 of 63\n1: # Title"
    })]));
    assert_eq!(
        transcript.steps[0].text.as_deref(),
        Some("Showing lines 1-63 of 63\n1: # Title")
    );
}

#[cfg(unix)]
#[test]
fn find_child_session_by_role_prefers_alive_and_newest_and_blocks_escapes() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let parent = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let older_done = "11111111-2222-3333-4444-555555555555";
    let alive_child = "22222222-3333-4444-5555-666666666666";
    let subagents_dir = profile.join(format!(
        "antigravity-acp/brain/{parent}/.system_generated/subagents"
    ));
    std::fs::create_dir_all(&subagents_dir).unwrap();
    std::fs::write(
        subagents_dir.join(format!("{older_done}.json")),
        json!({
            "conversationId": older_done,
            "subagentDescriptor": {"typeName": "research", "role": "A-Gate Plan Auditor"},
            "state": "SUBAGENT_STATE_COMPLETED",
            "spawnStepIndex": 150
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        subagents_dir.join(format!("{alive_child}.json")),
        json!({
            "conversationId": alive_child,
            "subagentDescriptor": {"typeName": "research", "role": "A-Gate Plan Auditor"},
            "state": "SUBAGENT_STATE_ALIVE",
            "spawnStepIndex": 110
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        find_child_session_by_role(&profile, parent, "A-Gate Plan Auditor").as_deref(),
        Some(alive_child)
    );
    assert_eq!(
        find_child_session_by_role(&profile, "../bad", "A-Gate Plan Auditor"),
        None
    );
    // Symlinked descriptor outside profile is ignored.
    let outside = dir.path().join("escape.json");
    std::fs::write(
        &outside,
        json!({
            "conversationId": "99999999-2222-3333-4444-555555555555",
            "subagentDescriptor": {"role": "Other"},
            "state": "SUBAGENT_STATE_ALIVE",
            "spawnStepIndex": 999
        })
        .to_string(),
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside, subagents_dir.join("escape.json")).unwrap();
    assert_eq!(find_child_session_by_role(&profile, parent, "Other"), None);
}
#[test]
fn a_child_is_idle_only_when_its_last_complete_step_is_a_done_answer_without_tools() {
    let scrub = |text: &str| text.replace("tok-secret", "[token]");
    let lines = |steps: &[Value]| {
        steps
            .iter()
            .map(|s| format!("{s}\n"))
            .collect::<String>()
            .into_bytes()
    };
    let input =
        json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "audit"});
    let answer = json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Report sent (tok-secret).", "tool_calls": []});
    let calling = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Reading.", "tool_calls": [{"name": "view_file"}]});
    let output = json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "file"});
    let idle = parse_child_idle(
        &lines(&[
            input.clone(),
            calling.clone(),
            output.clone(),
            answer.clone(),
        ]),
        100,
        &scrub,
    )
    .expect("idle");
    // The answer's line starts after the three lines before it, counted from the tail's start.
    let before = lines(&[input.clone(), calling.clone(), output.clone()]).len() as u64;
    assert_eq!(idle.step_offset, 100 + before);
    assert_eq!(
        idle.final_response.as_deref(),
        Some("Report sent ([token]).")
    );
    // tool_calls absent counts as none.
    let mut bare = answer.clone();
    bare.as_object_mut().unwrap().remove("tool_calls");
    assert!(parse_child_idle(&lines(&[bare]), 0, &scrub).is_some());
    // Still working: a response that calls tools, a tool's output, a response still streaming.
    assert_eq!(
        parse_child_idle(&lines(&[input.clone(), calling]), 0, &scrub),
        None
    );
    assert_eq!(
        parse_child_idle(&lines(&[input.clone(), output]), 0, &scrub),
        None
    );
    let mut running = answer.clone();
    running["status"] = json!("RUNNING");
    assert_eq!(parse_child_idle(&lines(&[running]), 0, &scrub), None);
    // A last line still being written is not read as the previous one.
    let mut partial = lines(&[input.clone(), answer.clone()]);
    partial.extend_from_slice(br#"{"step_index": 4, "type": "USER_IN"#);
    assert_eq!(parse_child_idle(&partial, 0, &scrub), None);
    // A tail that is one line which began before it cannot be trusted.
    assert_eq!(
        parse_child_idle(&lines(std::slice::from_ref(&answer)), 1, &scrub),
        None
    );
    assert!(parse_child_idle(&lines(&[input, answer]), 1, &scrub).is_some());
    assert_eq!(parse_child_idle(b"", 0, &scrub), None);
}

#[cfg(unix)]
#[test]
fn child_idle_reads_only_a_uuid_transcript_inside_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let logs = profile.join(format!(
        "antigravity-acp/brain/{CHILD}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&logs).unwrap();
    let done =
        json!({"type": "PLANNER_RESPONSE", "status": "DONE", "content": "done", "tool_calls": []});
    std::fs::write(logs.join("transcript.jsonl"), format!("{done}\n")).unwrap();
    let keep = |text: &str| text.to_owned();
    assert!(child_idle(&profile, CHILD, &keep).is_some());
    assert!(child_idle(&profile, &CHILD.to_ascii_uppercase(), &keep).is_some());
    assert_eq!(child_idle(&profile, "../escape", &keep), None);
    // The record's length for a wake floor: its size, 0 before the child wrote one, None when
    // it cannot be told.
    let len = std::fs::metadata(logs.join("transcript.jsonl"))
        .unwrap()
        .len();
    assert_eq!(child_record_len(&profile, CHILD), Some(len));
    assert_eq!(
        child_record_len(&profile, "1bd56ad6-8454-440f-8cd8-000000000000"),
        Some(0)
    );
    assert_eq!(child_record_len(&profile, "../escape"), None);
    assert_eq!(child_record_len(Path::new(""), CHILD), None);
    assert_eq!(
        child_idle(&profile, "1bd56ad6-8454-440f-8cd8-000000000000", &keep),
        None
    );
}

/// A step's empty `error` value is a step without an error, and a line the reader catches
/// mid-write is skipped: neither makes a step show as failed.
#[test]
fn empty_error_values_and_cut_off_lines_never_mark_a_step_failed() {
    let mut bytes = Vec::new();
    for error in [
        json!(""),
        json!({}),
        json!([]),
        json!(0),
        json!(false),
        json!(null),
    ] {
        let step = json!({"type": "GENERIC", "status": "DONE", "content": "ok", "error": error});
        bytes.extend_from_slice(format!("{step}\n").as_bytes());
    }
    for step in [
        json!({"type": "GENERIC", "status": "DONE", "content": "boom", "error": "exit status 1"}),
        json!({"type": "GENERIC", "status": "DONE", "content": "boom", "error": {"code": 2}}),
        json!({"type": "GENERIC", "status": "ERROR", "content": "failed"}),
    ] {
        bytes.extend_from_slice(format!("{step}\n").as_bytes());
    }
    bytes.extend_from_slice(br#"{"type": "GENERIC", "status": "ERR"#);
    let errors: Vec<bool> = parse_transcript(&bytes)
        .steps
        .iter()
        .map(|step| step.error)
        .collect();
    assert_eq!(
        errors,
        [false, false, false, false, false, false, true, true, true]
    );
}

/// agy marks a child its parent stopped in the parent's record of it; only a whole record of
/// this child inside the profile that says `SUBAGENT_STATE_KILLED` counts.
#[cfg(unix)]
#[test]
fn a_child_is_killed_only_when_its_whole_record_says_so() {
    const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let records = profile.join(format!(
        "antigravity-acp/brain/{PARENT}/.system_generated/subagents"
    ));
    std::fs::create_dir_all(&records).unwrap();
    let record = records.join(format!("{CHILD}.json"));
    let write = |value: &str| std::fs::write(&record, value).unwrap();
    assert!(!child_killed(&profile, PARENT, CHILD), "no record yet");
    write(&json!({"conversationId": CHILD, "state": "SUBAGENT_STATE_ALIVE"}).to_string());
    assert!(!child_killed(&profile, PARENT, CHILD));
    let killed = json!({"conversationId": CHILD, "state": "SUBAGENT_STATE_KILLED"}).to_string();
    write(&killed[..killed.len() - 3]);
    assert!(
        !child_killed(&profile, PARENT, CHILD),
        "a record caught mid-write proves nothing"
    );
    write(&killed);
    assert!(child_killed(&profile, PARENT, CHILD));
    assert!(child_killed(
        &profile,
        &PARENT.to_ascii_uppercase(),
        &CHILD.to_ascii_uppercase()
    ));
    write(
            &json!({"conversationId": "1bd56ad6-8454-440f-8cd8-000000000000", "state": "SUBAGENT_STATE_KILLED"})
                .to_string(),
        );
    assert!(
        !child_killed(&profile, PARENT, CHILD),
        "a record of another conversation"
    );
    write(&json!({"state": "SUBAGENT_STATE_KILLED"}).to_string());
    assert!(child_killed(&profile, PARENT, CHILD));
    assert!(!child_killed(&profile, "../escape", CHILD));
    assert!(!child_killed(Path::new(""), PARENT, CHILD));
    std::fs::remove_file(&record).unwrap();
    let outside = dir.path().join("outside.json");
    std::fs::write(&outside, &killed).unwrap();
    std::os::unix::fs::symlink(&outside, &record).unwrap();
    assert!(
        !child_killed(&profile, PARENT, CHILD),
        "a record linked out of the profile is not read"
    );
    // Not even a link to a whole killed record inside the profile: the record is opened
    // without following a link at its name.
    std::fs::remove_file(&record).unwrap();
    let inside = records.join("elsewhere.json");
    std::fs::write(&inside, &killed).unwrap();
    std::os::unix::fs::symlink(&inside, &record).unwrap();
    assert!(
        !child_killed(&profile, PARENT, CHILD),
        "a record that is a link is not read"
    );
    // A folder in place of the record is not one.
    std::fs::remove_file(&record).unwrap();
    std::fs::create_dir(&record).unwrap();
    assert!(!child_killed(&profile, PARENT, CHILD));
}

/// A FIFO in place of the record never blocks the reading thread (it would wait for a writer
/// before the regular-file check ran): it is refused at once.
#[cfg(unix)]
#[test]
fn a_fifo_in_place_of_a_childs_record_never_blocks_the_reader() {
    use std::os::unix::fs::OpenOptionsExt;
    const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let records = profile.join(format!(
        "antigravity-acp/brain/{PARENT}/.system_generated/subagents"
    ));
    std::fs::create_dir_all(&records).unwrap();
    let record = records.join(format!("{CHILD}.json"));
    let made = std::process::Command::new("mkfifo")
        .arg(&record)
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    let (answer_tx, answer_rx) = std::sync::mpsc::channel();
    let reader_profile = profile.clone();
    let reader = std::thread::spawn(move || {
        let _ = answer_tx.send(child_killed(&reader_profile, PARENT, CHILD));
    });
    let answer = answer_rx.recv_timeout(Duration::from_secs(5));
    if answer.is_ok() {
        reader.join().unwrap();
    } else {
        // Let a blocked reader's open return (a writer opened the FIFO) so its thread ends.
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&record);
    }
    assert_eq!(answer, Ok(false), "a FIFO record blocked the reader");
}

#[test]
fn child_idle_waits_for_open_background_task_and_completes_after_task_or_report() {
    const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    const PEER: &str = "99999999-8454-440f-8cd8-e7a90e0bc654";
    let keep = |text: &str| text.to_owned();
    let waiting = lines(&[
        json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "Run tests"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "run_command", "args": {}}]}),
        json!({"step_index": 2, "type": "GENERIC", "status": "RUNNING", "content": "Created At: 2026-12-15T06:00:00Z\nTool is running as a background task with task id: c1/task-7\nTask Description: cargo test"}),
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Waiting for cargo test to finish.", "tool_calls": []}),
    ]);
    assert_eq!(
        parse_child_idle_for_parent(&waiting, 0, PARENT, &keep),
        None,
        "a child waiting on its own background task must stay running"
    );

    // P1-3: a peer send_message, a failed caller send_message, or a failed manage_task kill MUST
    // NOT clear open background tasks.
    let peer_msg_while_waiting = lines(&[
        json!({"step_index": 0, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-7"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "send_message", "args": {"Recipient": format!("\"{PEER}\"")}}]}),
        json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "Message sent to peer"}),
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Waiting for task-7.", "tool_calls": []}),
    ]);
    assert_eq!(
        parse_child_idle_for_parent(&peer_msg_while_waiting, 0, PARENT, &keep),
        None,
        "peer send_message must not clear open background task"
    );
    let failed_report_while_waiting = lines(&[
        json!({"step_index": 0, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-7"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "send_message", "args": {"Recipient": format!("\"{PARENT}\"")}}]}),
        json!({"step_index": 2, "type": "GENERIC", "status": "ERROR", "content": "delivery failed"}),
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Retrying soon.", "tool_calls": []}),
    ]);
    assert_eq!(
        parse_child_idle_for_parent(&failed_report_while_waiting, 0, PARENT, &keep),
        None,
        "failed send_message must not clear open background task"
    );
    let failed_kill_while_waiting = lines(&[
        json!({"step_index": 0, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-7"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "manage_task", "args": {"Action": "\"kill\"", "TaskId": "\"c1/task-7\""}}]}),
        json!({"step_index": 2, "type": "GENERIC", "status": "ERROR", "content": "permission denied"}),
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Still waiting.", "tool_calls": []}),
    ]);
    assert_eq!(
        parse_child_idle_for_parent(&failed_kill_while_waiting, 0, PARENT, &keep),
        None,
        "failed manage_task kill must not clear open background task"
    );

    let finished_after_task = lines(&[
        json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "Run tests"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "run_command", "args": {}}]}),
        json!({"step_index": 2, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-7"}),
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Waiting for cargo test to finish.", "tool_calls": []}),
        json!({"step_index": 4, "type": "SYSTEM_MESSAGE", "status": "DONE", "content": "Task id \"c1/task-7\" finished with result:\nCommand exited with code 0."}),
        json!({"step_index": 5, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high", "content": "All tests passed.", "tool_calls": []}),
    ]);
    let idle = parse_child_idle_for_parent(&finished_after_task, 0, PARENT, &keep)
        .expect("idle after task end");
    assert_eq!(idle.final_response.as_deref(), Some("All tests passed."));
    assert_eq!(idle.model.as_deref(), Some("gemini-4-neon-high"));
    assert!(!idle.stopped);
    assert!(!idle.permanent_stop);

    // Confirmed `manage_task` `kill` (`GENERIC` `DONE`) unblocks idle detection.
    let killed_task = lines(&[
        json!({"step_index": 0, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-8"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "manage_task", "args": {"Action": "\"kill\"", "TaskId": "\"c1/task-8\""}}]}),
        json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "Task killed."}),
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Stopped the stuck task.", "tool_calls": []}),
    ]);
    let after_kill = parse_child_idle_for_parent(&killed_task, 0, PARENT, &keep)
        .expect("idle after confirmed manage_task kill");
    assert_eq!(
        after_kill.final_response.as_deref(),
        Some("Stopped the stuck task.")
    );

    // A confirmed `send_message` to `PARENT` clears an earlier abandoned background task.
    let finished_after_report = lines(&[
        json!({"step_index": 0, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-9"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "send_message", "args": {"Recipient": format!("\"{PARENT}\"")}}]}),
        json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "Message sent"}),
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Completed and sent report.", "tool_calls": []}),
    ]);
    let reported = parse_child_idle_for_parent(&finished_after_report, 0, PARENT, &keep)
        .expect("idle after confirmed report to parent");
    assert_eq!(
        reported.final_response.as_deref(),
        Some("Completed and sent report.")
    );

    // P2-1: parallel multi-tool batch where an unrelated tool finishes DONE before a failed
    // `send_message` must NOT clear the open background task (no positional FIFO misattribution).
    let parallel_failed_report = lines(&[
        json!({"step_index": 0, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-10"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [
            {"name": "send_message", "args": {"Recipient": format!("\"{PARENT}\"")}},
            {"name": "read_file", "args": {"Path": "a.rs"}}
        ]}),
        json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "file contents"}),
        json!({"step_index": 3, "type": "GENERIC", "status": "ERROR", "content": "delivery failed"}),
        json!({"step_index": 4, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Retrying.", "tool_calls": []}),
    ]);
    assert_eq!(
        parse_child_idle_for_parent(&parallel_failed_report, 0, PARENT, &keep),
        None,
        "unrelated DONE before failed send_message must not clear open background task"
    );

    // P2-1: identity-correlated GENERIC results confirm only the matching tool call id.
    let id_correlated_report = lines(&[
        json!({"step_index": 0, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-11"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [
            {"id": "tc_read", "name": "read_file", "args": {"Path": "a.rs"}},
            {"id": "tc_send", "name": "send_message", "args": {"Recipient": format!("\"{PARENT}\"")}}
        ]}),
        json!({"step_index": 2, "type": "GENERIC", "tool_call_id": "tc_read", "status": "ERROR", "content": "read failed"}),
        json!({"step_index": 3, "type": "GENERIC", "tool_call_id": "tc_send", "status": "DONE", "content": "sent"}),
        json!({"step_index": 4, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Reported despite read error.", "tool_calls": []}),
    ]);
    let id_reported = parse_child_idle_for_parent(&id_correlated_report, 0, PARENT, &keep)
        .expect("id-correlated DONE on send_message clears open task");
    assert_eq!(
        id_reported.final_response.as_deref(),
        Some("Reported despite read error.")
    );

    // Round 2 P1-1: an unrelated explicit tool_call_id on GENERIC/DONE must NEVER fall through
    // to anonymous batch confirmation and clear open tasks when `tc_send` has not succeeded.
    let mismatched_id_generic = lines(&[
        json!({"step_index": 0, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-12"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [
            {"id": "tc_send", "name": "send_message", "args": {"Recipient": format!("\"{PARENT}\"")}}
        ]}),
        json!({"step_index": 2, "type": "GENERIC", "tool_call_id": "tc_other", "status": "DONE", "content": "unrelated done"}),
        json!({"step_index": 3, "type": "GENERIC", "tool_call_id": "tc_send", "status": "ERROR", "content": "send failed"}),
        json!({"step_index": 4, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Retrying.", "tool_calls": []}),
    ]);
    assert_eq!(
        parse_child_idle_for_parent(&mismatched_id_generic, 0, PARENT, &keep),
        None,
        "unrelated explicit tool_call_id must not satisfy anonymous batch confirmation"
    );

    // P1-4: transcripts exceeding 1 MiB re-parse the full file so open tasks earlier than 1 MiB
    // are caught; transcripts exceeding MAX_READ_BYTES fail closed (`None`).
    let dir = tempfile::tempdir().unwrap();
    let child_big = "11111111-8454-440f-8cd8-e7a90e0bc654";
    let logs = dir.path().join(format!(
        "antigravity-acp/brain/{child_big}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&logs).unwrap();
    let rec = logs.join("transcript.jsonl");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&rec).unwrap();
        writeln!(
            f,
            "{}",
            json!({"step_index": 0, "type": "GENERIC", "status": "RUNNING", "content": "Tool is running as a background task with task id: c1/task-old"})
        )
        .unwrap();
        let pad = json!({"step_index": 1, "type": "GENERIC", "status": "DONE", "content": "x".repeat(4096)}).to_string();
        for _ in 0..320 {
            writeln!(f, "{pad}").unwrap();
        }
        writeln!(
            f,
            "{}",
            json!({"step_index": 999, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Still waiting.", "tool_calls": []})
        )
        .unwrap();
    }
    assert!(
        std::fs::metadata(&rec).unwrap().len() > CHILD_IDLE_TAIL_BYTES,
        "fixture must exceed 1 MiB tail"
    );
    assert_eq!(
        child_idle_for_parent(dir.path(), PARENT, child_big, &keep),
        None,
        "open background task earlier than 1 MiB tail must block idle completion"
    );

    // Now grow past MAX_READ_BYTES (8 MiB) with NO open task in the last 1 MiB: must fail closed.
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&rec).unwrap();
        let pad = json!({"step_index": 0, "type": "GENERIC", "status": "DONE", "content": "y".repeat(65536)}).to_string();
        let count = (MAX_READ_BYTES / pad.len() as u64) + 2;
        for _ in 0..count {
            writeln!(f, "{pad}").unwrap();
        }
        writeln!(
            f,
            "{}",
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Done after 8 MiB.", "tool_calls": []})
        )
        .unwrap();
    }
    assert!(std::fs::metadata(&rec).unwrap().len() > MAX_READ_BYTES);
    assert_eq!(
        child_idle_for_parent(dir.path(), PARENT, child_big, &keep),
        None,
        "transcripts exceeding MAX_READ_BYTES must fail closed rather than risking missed open tasks"
    );

    // A terminal CANCELED planner response marks stopped=true, permanent_stop=false, and detail
    // parsing never promotes canceled text into final_response.
    let canceled = lines(&[
        json!({"step_index": 0, "type": "PLANNER_RESPONSE", "status": "CANCELED", "model": "gemini-4-neon-high", "content": "aborted text", "tool_calls": []}),
    ]);
    let stopped = parse_child_idle_for_parent(&canceled, 0, PARENT, &keep).expect("canceled child");
    assert!(stopped.stopped);
    assert!(!stopped.permanent_stop);
    assert_eq!(stopped.final_response, None);
    assert_eq!(stopped.model.as_deref(), Some("gemini-4-neon-high"));
    assert_eq!(parse_transcript(&canceled).final_response, None);

    // P1-4: BOTH session-exact scrub AND shared secret-pattern redaction drop credential-shaped models.
    let session_secret_model = lines(&[
        json!({"step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "session-secret", "content": "Done.", "tool_calls": []}),
    ]);
    let scrubbed = parse_child_idle_for_parent(&session_secret_model, 0, PARENT, &|t| {
        t.replace("session-secret", "[REDACTED]")
    })
    .expect("idle with session-scrubbed model");
    assert_eq!(scrubbed.model, None);

    let shared_secret_model = lines(&[
        json!({"step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE", "model": format!("github_pat_{}", "A".repeat(30)), "content": "Done.", "tool_calls": []}),
    ]);
    let shared_scrubbed = parse_child_idle_for_parent(&shared_secret_model, 0, PARENT, &keep)
        .expect("idle with shared-redacted model");
    assert_eq!(shared_scrubbed.model, None);
    assert_eq!(parse_transcript(&shared_secret_model).model, None);
}

#[test]
fn resolve_subagent_children_uses_exact_inbox_launch_id_and_rejects_ambiguity_and_mismatches() {
    use std::collections::HashSet;
    const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    const STALE_PARTIAL: &str = "00000001-8454-440f-8cd8-e7a90e0bc654";
    const CHILD_A: &str = "00000002-8454-440f-8cd8-e7a90e0bc654";
    const CHILD_B: &str = "00000003-8454-440f-8cd8-e7a90e0bc654";
    const MISMATCH: &str = "00000005-8454-440f-8cd8-e7a90e0bc654";
    const OTHER_ID: &str = "00000006-8454-440f-8cd8-e7a90e0bc654";
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let subagents_dir = profile.join(format!(
        "antigravity-acp/brain/{PARENT}/.system_generated/subagents"
    ));
    std::fs::create_dir_all(&subagents_dir).unwrap();
    let write_desc = |cid: &str, body_cid: &str, role: &str, step: u64| {
        std::fs::write(
            subagents_dir.join(format!("{cid}.json")),
            serde_json::to_string(&json!({
                "conversationId": body_cid,
                "subagentDescriptor": {"typeName": "self", "role": role},
                "state": "SUBAGENT_STATE_ALIVE",
                "spawnStepIndex": step
            }))
            .unwrap(),
        )
        .unwrap();
    };
    let write_inbox_launch = |cid: &str, tool_call_id: &str| {
        let msgs = profile.join(format!(
            "antigravity-acp/brain/{cid}/.system_generated/messages"
        ));
        std::fs::create_dir_all(&msgs).unwrap();
        std::fs::write(
            msgs.join("launch.json"),
            serde_json::to_string(&json!({
                "id": "msg-1",
                "sender": PARENT,
                "recipient": cid,
                "content": "task",
                "sourceMetadata": {
                    "tool": {
                        "conversationId": PARENT,
                        "toolCall": {
                            "id": tool_call_id,
                            "name": "invoke_subagent"
                        }
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
    };
    let write_prompt = |cid: &str, prompt: &str| {
        let logs = profile.join(format!(
            "antigravity-acp/brain/{cid}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("transcript.jsonl"),
            lines(&[json!({
                "step_index": 0,
                "type": "SYSTEM_MESSAGE",
                "status": "DONE",
                "content": format!("<SYSTEM_MESSAGE>\n[Message] sender={PARENT} content={prompt}\n</SYSTEM_MESSAGE>")
            })]),
        )
        .unwrap();
    };

    // 1. Pre-turn partial/incomplete descriptor file is STILL captured by list_subagent_sessions
    //    so when it later finishes flushing it cannot reappear as a "new" child.
    std::fs::write(
        subagents_dir.join(format!("{STALE_PARTIAL}.json")),
        "{partial",
    )
    .unwrap();
    let pre_turn = list_subagent_sessions(&profile, PARENT);
    assert!(pre_turn.contains(STALE_PARTIAL));
    write_desc(STALE_PARTIAL, STALE_PARTIAL, "Auditor", 5);

    // 2. Filename-to-conversationId mismatch, missing conversationId, and unreadable sibling
    //    descriptors are rejected fail-closed.
    write_desc(MISMATCH, OTHER_ID, "MismatchRole", 10);
    let mismatch_req = vec![crate::flavor::UnboundSubagent {
        batch: None,
        native_task_id: "call_mismatch".into(),
        role: "MismatchRole".into(),
        prompt: "p".into(),
        seen_activity: 0,
        quiet_ready: true,
    }];
    assert!(
        resolve_subagent_children(&profile, PARENT, &mismatch_req, &pre_turn).is_empty(),
        "descriptor whose conversationId disagrees with filename must be rejected"
    );
    std::fs::write(
        subagents_dir.join(format!("{MISMATCH}.json")),
        serde_json::to_string(&json!({
            "subagentDescriptor": {"typeName": "self", "role": "MismatchRole"},
            "state": "SUBAGENT_STATE_ALIVE"
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(
        resolve_subagent_children(&profile, PARENT, &mismatch_req, &pre_turn).is_empty(),
        "descriptor with missing conversationId must be rejected"
    );
    std::fs::remove_file(subagents_dir.join(format!("{MISMATCH}.json"))).unwrap();

    // 3. Staggered same-role launches WITHOUT inbox files: B flushes before A, and prompts are
    //    prefix-overlapping ("Audit" vs "Audit module B"). Must NOT falsely bind B to A!
    write_desc(CHILD_B, CHILD_B, "Auditor", 20);
    write_prompt(CHILD_B, "Audit module B");
    // P1-1: even a lone same-role request must reject a candidate whose prompt contradicts it.
    let contradicting_single = vec![crate::flavor::UnboundSubagent {
        batch: None,
        native_task_id: "call_a".into(),
        role: "Auditor".into(),
        prompt: "Audit module A".into(),
        seen_activity: 0,
        quiet_ready: true,
    }];
    assert!(
        resolve_subagent_children(&profile, PARENT, &contradicting_single, &pre_turn).is_empty(),
        "lone same-role candidate with contradicting transcript prompt must be rejected"
    );
    // P1-1: two identical same-role + same-prompt requests with only ONE descriptor flushed must
    // bind NEITHER (bidirectional uniqueness, never order-dependent).
    let duplicate_identical = vec![
        crate::flavor::UnboundSubagent {
            batch: None,
            native_task_id: "call_dup_1".into(),
            role: "Auditor".into(),
            prompt: "Audit module B".into(),
            seen_activity: 0,
            quiet_ready: true,
        },
        crate::flavor::UnboundSubagent {
            batch: None,
            native_task_id: "call_dup_2".into(),
            role: "Auditor".into(),
            prompt: "Audit module B".into(),
            seen_activity: 0,
            quiet_ready: true,
        },
    ];
    assert!(
        resolve_subagent_children(&profile, PARENT, &duplicate_identical, &pre_turn).is_empty(),
        "two identical requests with one flushed descriptor must fail closed"
    );
    let staggered = vec![
        crate::flavor::UnboundSubagent {
            batch: None,
            native_task_id: "call_a".into(),
            role: "Auditor".into(),
            prompt: "Audit".into(),
            seen_activity: 0,
            quiet_ready: true,
        },
        crate::flavor::UnboundSubagent {
            batch: None,
            native_task_id: "call_b".into(),
            role: "Auditor".into(),
            prompt: "Audit module B".into(),
            seen_activity: 0,
            quiet_ready: true,
        },
    ];
    let staggered_resolved = resolve_subagent_children(&profile, PARENT, &staggered, &pre_turn);
    assert_eq!(
        staggered_resolved,
        vec![("call_b".to_owned(), CHILD_B.to_owned())],
        "prefix prompt 'Audit' must NOT bind CHILD_B ('Audit module B'); only exact match binds"
    );

    // 4. Two same-role launches with IDENTICAL prompts are disambiguated 100% by child inbox
    //    `sourceMetadata.tool.toolCall.id` even when CHILD_B flushes first!
    write_desc(CHILD_A, CHILD_A, "Auditor", 20);
    write_prompt(CHILD_A, "Identical prompt");
    write_prompt(CHILD_B, "Identical prompt");
    write_inbox_launch(CHILD_A, "call_a");
    write_inbox_launch(CHILD_B, "call_b");
    let identical = vec![
        crate::flavor::UnboundSubagent {
            batch: None,
            native_task_id: "call_a".into(),
            role: "Auditor".into(),
            prompt: "Identical prompt".into(),
            seen_activity: 0,
            quiet_ready: true,
        },
        crate::flavor::UnboundSubagent {
            batch: None,
            native_task_id: "call_b".into(),
            role: "Auditor".into(),
            prompt: "Identical prompt".into(),
            seen_activity: 0,
            quiet_ready: true,
        },
    ];
    // P2-2: an unreadable sibling descriptor blocks even exact inbox resolution until it finishes.
    let partial_sib = subagents_dir.join(format!("{OTHER_ID}.json"));
    std::fs::write(&partial_sib, "{half-written").unwrap();
    assert!(
        resolve_subagent_children(&profile, PARENT, &identical, &pre_turn).is_empty(),
        "unreadable sibling descriptor must block resolution fail-closed"
    );
    std::fs::remove_file(&partial_sib).unwrap();

    assert_eq!(
        resolve_subagent_children(&profile, PARENT, &identical, &pre_turn),
        vec![
            ("call_a".to_owned(), CHILD_A.to_owned()),
            ("call_b".to_owned(), CHILD_B.to_owned()),
        ]
    );

    // Round 2 P2-1: a request whose native_task_id matches TWO children's inboxes (conflicting
    // exact evidence) must NOT fall through to Pass 2 role matching against a third descriptor.
    const CHILD_CONFLICT: &str = "00000007-8454-440f-8cd8-e7a90e0bc654";
    const CHILD_FALLBACK: &str = "00000008-8454-440f-8cd8-e7a90e0bc654";
    write_desc(CHILD_CONFLICT, CHILD_CONFLICT, "ConflictRole", 25);
    write_desc(CHILD_FALLBACK, CHILD_FALLBACK, "ConflictRole", 26);
    write_inbox_launch(CHILD_A, "call_conflict");
    write_inbox_launch(CHILD_CONFLICT, "call_conflict");
    let conflict_req = vec![crate::flavor::UnboundSubagent {
        batch: None,
        native_task_id: "call_conflict".into(),
        role: "ConflictRole".into(),
        prompt: "p".into(),
        seen_activity: 0,
        quiet_ready: true,
    }];
    assert!(
        resolve_subagent_children(&profile, PARENT, &conflict_req, &pre_turn).is_empty(),
        "conflicting inbox matches must not fall through to a third same-role descriptor"
    );
    std::fs::remove_file(subagents_dir.join(format!("{CHILD_CONFLICT}.json"))).unwrap();
    std::fs::remove_file(subagents_dir.join(format!("{CHILD_FALLBACK}.json"))).unwrap();

    // P2-2: oversized descriptor directory (> MAX_SUBAGENT_DESCRIPTORS) refuses resolution.
    let dir_big = tempfile::tempdir().unwrap();
    let big_sub = dir_big.path().join(format!(
        "antigravity-acp/brain/{PARENT}/.system_generated/subagents"
    ));
    std::fs::create_dir_all(&big_sub).unwrap();
    for i in 0..=MAX_SUBAGENT_DESCRIPTORS {
        let cid = format!("{i:08x}-8454-440f-8cd8-e7a90e0bc654");
        std::fs::write(
            big_sub.join(format!("{cid}.json")),
            serde_json::to_string(&json!({
                "conversationId": cid,
                "subagentDescriptor": {"typeName": "self", "role": "BigRole"},
                "state": "SUBAGENT_STATE_ALIVE"
            }))
            .unwrap(),
        )
        .unwrap();
    }
    assert!(
        resolve_subagent_children(
            dir_big.path(),
            PARENT,
            &[crate::flavor::UnboundSubagent {
                batch: None,
                native_task_id: "call_big".into(),
                role: "BigRole".into(),
                prompt: "p".into(),
                seen_activity: 0,
                quiet_ready: true,
            }],
            &HashSet::new()
        )
        .is_empty(),
        "oversized subagents directory must fail closed"
    );

    #[cfg(unix)]
    {
        const LINKED: &str = "00000004-8454-440f-8cd8-e7a90e0bc654";
        let target = dir.path().join("outside.json");
        std::fs::write(
            &target,
            serde_json::to_string(&json!({
                "conversationId": LINKED,
                "subagentDescriptor": {"typeName": "self", "role": "SymlinkRole"},
                "state": "SUBAGENT_STATE_ALIVE",
                "spawnStepIndex": 30
            }))
            .unwrap(),
        )
        .unwrap();
        std::os::unix::fs::symlink(&target, subagents_dir.join(format!("{LINKED}.json"))).unwrap();
        let sym_req = vec![crate::flavor::UnboundSubagent {
            batch: None,
            native_task_id: "call_sym".into(),
            role: "SymlinkRole".into(),
            prompt: "test".into(),
            seen_activity: 0,
            quiet_ready: true,
        }];
        assert!(
            resolve_subagent_children(&profile, PARENT, &sym_req, &HashSet::new()).is_empty(),
            "symlinked descriptor must be refused"
        );
    }
}

#[test]
fn swarm_inboxes_reject_foreign_ambiguous_and_mixed_launches() {
    use crate::flavor::{SubagentBatch, UnboundSubagent};
    const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    const A: &str = "00000002-8454-440f-8cd8-e7a90e0bc654";
    const B: &str = "00000003-8454-440f-8cd8-e7a90e0bc654";
    let profile = tempfile::tempdir().unwrap();
    let brain = profile.path().join("antigravity-acp/brain");
    let descriptors = brain.join(PARENT).join(".system_generated/subagents");
    std::fs::create_dir_all(&descriptors).unwrap();
    let add = |child: &str, role: &str, sender: &str, call: &str, name: &str| {
        std::fs::write(
            descriptors.join(format!("{child}.json")),
            json!({"conversationId":child,"subagentDescriptor":{"role":role}}).to_string(),
        )
        .unwrap();
        let inbox = brain.join(child).join(".system_generated/messages");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::write(
            inbox.join("launch.json"),
            json!({
                "sender":sender, "sourceMetadata":{"tool":{
                    "conversationId":PARENT, "toolCall":{"id":call,"name":name}
                }}
            })
            .to_string(),
        )
        .unwrap();
    };
    let request = UnboundSubagent {
        batch: Some(SubagentBatch {
            tool_call_id: "launch".into(),
            swarm: true,
        }),
        native_task_id: "launch".into(),
        role: "@audit-1 (tester)".into(),
        prompt: "first".into(),
        seen_activity: 0,
        quiet_ready: true,
    };
    let resolve = |req: &UnboundSubagent| {
        resolve_subagent_children(
            profile.path(),
            PARENT,
            std::slice::from_ref(req),
            &Default::default(),
        )
    };
    add(A, "Swarm Worker (audit-10)", PARENT, "launch", "swarm");
    assert!(
        resolve(&request).is_empty(),
        "worker names cannot match prefixes"
    );
    add(A, &request.role, B, "launch", "swarm");
    assert!(resolve(&request).is_empty(), "foreign sender");
    let single = UnboundSubagent {
        batch: None,
        ..request.clone()
    };
    assert!(
        resolve(&single).is_empty(),
        "foreign launches cannot fall back to role"
    );
    add(A, &request.role, PARENT, "other", "swarm");
    assert!(resolve(&request).is_empty(), "different launch");
    add(A, &request.role, PARENT, "launch", "invoke_subagent");
    assert!(resolve(&request).is_empty(), "different tool");
    add(A, "Swarm Worker (audit-1)", PARENT, "launch", "swarm");
    assert_eq!(resolve(&request), [("launch".into(), A.into())]);
    add(B, "Swarm Worker (audit-1)", PARENT, "launch", "swarm");
    assert!(resolve(&request).is_empty(), "duplicate worker");
    assert!(
        resolve(&single).is_empty(),
        "single launch still requires a unique child"
    );
    let unnamed = UnboundSubagent {
        role: "Swarm worker 1".into(),
        ..request.clone()
    };
    assert!(
        resolve(&unnamed).is_empty(),
        "unnamed workers need evidence"
    );
    let logs = brain.join(A).join(".system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(
        logs.join("transcript.jsonl"),
        lines(&[json!({"type":"USER_INPUT", "content":"first"})]),
    )
    .unwrap();
    assert_eq!(resolve(&unnamed), [("launch".into(), A.into())]);

    let sibling = UnboundSubagent {
        native_task_id: "launch:worker:2".into(),
        role: "Swarm worker 2".into(),
        ..unnamed.clone()
    };
    let pair = |other: &UnboundSubagent| {
        resolve_subagent_children(
            profile.path(),
            PARENT,
            &[other.clone(), unnamed.clone()],
            &Default::default(),
        )
    };
    assert!(pair(&sibling).is_empty(), "only one prompt has flushed");
    let logs = brain.join(B).join(".system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(
        logs.join("transcript.jsonl"),
        lines(&[json!({"type":"USER_INPUT", "content":"first"})]),
    )
    .unwrap();
    add(B, "Swarm Worker (blue)", A, "launch", "swarm");
    assert!(pair(&sibling).is_empty(), "foreign sibling");
    add(B, "Swarm Worker (blue)", PARENT, "launch", "swarm");
    assert!(resolve(&unnamed).is_empty(), "extra matching child");
    let different = UnboundSubagent {
        role: "Swarm worker 2 (reviewer)".into(),
        ..sibling.clone()
    };
    assert!(pair(&different).is_empty(), "different worker roles");
    assert_eq!(
        pair(&sibling),
        [
            ("launch".into(), A.into()),
            ("launch:worker:2".into(), B.into())
        ],
        "worker order is independent of request order"
    );
    add(B, "Swarm Worker (audit-1)", PARENT, "launch", "swarm");
    std::fs::write(
        brain
            .join(A)
            .join(".system_generated/messages/conflict.json"),
        json!({"sender":PARENT, "sourceMetadata":{"tool":{
            "conversationId":PARENT, "toolCall":{"id":"another","name":"swarm"}
        }}})
        .to_string(),
    )
    .unwrap();
    assert!(resolve(&unnamed).is_empty(), "conflicting launch ids");
    assert!(pair(&sibling).is_empty(), "conflicting sibling launch ids");
    assert!(
        resolve(&request).is_empty(),
        "conflict cannot make B unique"
    );
}

#[test]
fn swarm_inbox_reports_and_kills_apply_only_to_the_matching_conversation() {
    const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    const WORKER: &str = "00000002-8454-440f-8cd8-e7a90e0bc654";
    const SIBLING: &str = "00000003-8454-440f-8cd8-e7a90e0bc654";
    let profile = tempfile::tempdir().unwrap();
    let root = profile
        .path()
        .join(format!("antigravity-acp/brain/{PARENT}/.system_generated"));
    let inbox = root.join("messages");
    let roster = root.join("swarm/members.json");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(roster.parent().unwrap()).unwrap();
    let state = |id| swarm_state(profile.path(), PARENT, id);
    std::fs::write(&roster, "{").unwrap();
    assert!(matches!(state(WORKER), Some(SwarmState::Working)));
    std::fs::write(
        &roster,
        json!({"members":{
            "red":{"conversation_id":WORKER,"wake_mode":"working"},
            "blue":{"conversation_id":SIBLING,"phase":"KILLED","wake_mode":"working"}
        }})
        .to_string(),
    )
    .unwrap();
    assert!(matches!(state(SIBLING), Some(SwarmState::Killed)));
    let report = |msg: Value| std::fs::write(inbox.join("notice.json"), msg.to_string()).unwrap();
    report(json!({"sender": SIBLING}));
    assert!(matches!(state(WORKER), Some(SwarmState::Working)));
    report(json!({"sender": WORKER,"recipient":SIBLING}));
    assert!(matches!(state(WORKER), Some(SwarmState::Working)));
    report(json!({"sender":"system","sourceMetadata":{"conversationId":WORKER}}));
    assert!(matches!(state(WORKER), Some(SwarmState::Parked)));
    report(json!({"sender":WORKER,"recipient":PARENT}));
    assert!(matches!(state(WORKER), Some(SwarmState::Parked)));
}
