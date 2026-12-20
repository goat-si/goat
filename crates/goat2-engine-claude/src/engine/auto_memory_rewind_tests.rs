//! P15-3: Claude's auto-memory writes are undone with the turn by `rewind_files`, end to end through
//! a live session on a scripted Claude CLI (init names the memory folder; root and subagent
//! Write/Edit results trace the writes; the rewind restores, deletes, or with `dry_run` only counts).

use super::*;

const ROLE_A: &str = "---\nname: user role\ntype: user\nmodified: 2026-12-01T09:00:00Z\n---\nThe user is a data scientist.\n";
const ROLE_B: &str = "---\nname: user role\ntype: user\nmodified: 2026-12-02T09:00:00Z\n---\nThe user is a Rust engineer.\n";
const INDEX_BEFORE: &str = "# Memory\n";
const INDEX_AFTER: &str = "# Memory\n- [Project X](project_x.md)\n";

async fn run_turn(
    session: &ClaudeSession,
    events: &mut mpsc::UnboundedReceiver<EngineEvent>,
    text: &str,
) {
    let settings = TurnSettings::new(
        goat2_contracts::ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
            model: "claude-sonnet-4-5".into(),
            options: None,
        },
        goat2_contracts::RuntimeMode::FullAccess,
    );
    let started = session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::from(text),
                text: text.into(),
                attachments: Vec::new(),
            }],
            &settings,
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, events.recv()).await {
            Ok(Some(EngineEvent::TurnFinished { outcome, .. })) => {
                assert!(matches!(outcome, TurnOutcome::Done), "{outcome:?}");
                return;
            }
            Ok(Some(_)) => {}
            other => panic!("turn did not finish: {other:?}"),
        }
    }
}

#[tokio::test]
async fn rewind_files_undoes_the_rewound_turns_auto_memory_writes() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-automem-{}", util::uuid()));
    let memory = dir.join("home/.claude/projects/-work-repo/memory");
    std::fs::create_dir_all(&memory).unwrap();
    std::fs::create_dir_all(dir.join("repo")).unwrap();
    std::fs::write(memory.join("MEMORY.md"), INDEX_BEFORE).unwrap();
    let captured = dir.join("captured.jsonl");
    let fake_cli = dir.join("fake-claude");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys
MEM = {memory:?}
ROLE_A = {role_a:?}
ROLE_B = {role_b:?}
INDEX_BEFORE = {index_before:?}
INDEX_AFTER = {index_after:?}
captured = open({captured:?}, "a", encoding="utf-8")
def out(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()
def p(name):
    return os.path.join(MEM, name)
# (tool, input, tool_use_result, file name, text on disk, parent tool use id)
TURNS = {{
    1: [("Write", {{"file_path": p("user_role.md"), "content": ROLE_A}},
         {{"type": "create", "filePath": p("user_role.md"), "content": ROLE_A, "structuredPatch": [], "originalFile": None}},
         "user_role.md", ROLE_A, None)],
    2: [("Write", {{"file_path": p("user_role.md"), "content": ROLE_B}},
         {{"type": "update", "filePath": p("user_role.md"), "content": ROLE_B, "structuredPatch": [], "originalFile": ROLE_A}},
         "user_role.md", ROLE_B.replace("2026-12-02T09:00:00Z", "2026-12-02T09:00:07Z"), None),
        ("Write", {{"file_path": p("project_x.md"), "content": "Project X ships Friday.\n"}},
         {{"type": "create", "filePath": p("project_x.md"), "content": "Project X ships Friday.\n", "structuredPatch": [], "originalFile": None}},
         "project_x.md", "Project X ships Friday.\n", None),
        ("Edit", {{"file_path": p("MEMORY.md"), "old_string": INDEX_BEFORE, "new_string": INDEX_AFTER}},
         {{"filePath": p("MEMORY.md"), "oldString": INDEX_BEFORE, "newString": INDEX_AFTER, "originalFile": INDEX_BEFORE, "structuredPatch": [], "userModified": False, "replaceAll": False}},
         "MEMORY.md", INDEX_AFTER, None),
        ("Write", {{"file_path": p("feedback_style.md"), "content": "Answer briefly.\n"}},
         {{"type": "create", "filePath": p("feedback_style.md"), "content": "Answer briefly.\n", "structuredPatch": [], "originalFile": None}},
         "feedback_style.md", "Answer briefly.\n", "toolu_task"),
        # A subagent frame without tool_use_result (as in GOAT 1's captures): untraceable, kept.
        ("Write", {{"file_path": p("reference_links.md"), "content": "See the wiki.\n"}},
         None, "reference_links.md", "See the wiki.\n", "toolu_task")],
}}
turn = 0
rewinds = 0
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    captured.write(line + "\n")
    captured.flush()
    frame = json.loads(line)
    kind = frame.get("type")
    if kind == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        resp = {{}}
        if sub == "rewind_files":
            rewinds += 1
            # The first real rewind answers without canRewind: nothing may change.
            first_real = rewinds == 2
            resp = {{}} if first_real else {{"canRewind": True, "filesChanged": []}}
        out({{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": resp}}}})
    elif kind == "user":
        turn += 1
        out({{"type": "system", "subtype": "init", "session_id": "sess-mem", "memory_paths": {{"auto": MEM + "/"}}}})
        for i, (name, tool_input, result, file_name, disk, parent) in enumerate(TURNS.get(turn, [])):
            tid = "toolu_%d_%d" % (turn, i)
            out({{"type": "assistant", "parent_tool_use_id": parent, "session_id": "sess-mem", "message": {{"id": "msg_%d_%d" % (turn, i), "role": "assistant", "model": "claude-sonnet-4-5", "content": [{{"type": "tool_use", "id": tid, "name": name, "input": tool_input}}]}}}})
            with open(p(file_name), "w", encoding="utf-8") as f:
                f.write(disk)
            answer = {{"type": "user", "parent_tool_use_id": parent, "session_id": "sess-mem", "message": {{"role": "user", "content": [{{"type": "tool_result", "tool_use_id": tid, "content": "ok"}}]}}}}
            if result is not None:
                answer["tool_use_result"] = result
            out(answer)
        out({{"type": "result", "subtype": "success", "is_error": False, "result": "noted", "session_id": "sess-mem", "user_message_uuids": [frame.get("uuid")]}})
"#,
        memory = memory.to_string_lossy(),
        role_a = ROLE_A,
        role_b = ROLE_B,
        index_before = INDEX_BEFORE,
        index_after = INDEX_AFTER,
        captured = captured.to_string_lossy()
    );
    crate::test_script::write_script(&fake_cli, &script);

    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = fake_cli;
    let factory = ClaudeEngineFactory::new(options);
    let spec = SessionSpec::new(
        ThreadId::from("thr-claude-automem"),
        goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
                model: "claude-sonnet-4-5".into(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            cwd: dir.join("repo").to_string_lossy().into_owned(),
        },
        goat2_engine_api::McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "goat-automem-tok-1234".into(),
        },
    );
    let (session, mut events, _ref) = factory.start_claude_session(spec).await.expect("start");

    run_turn(&session, &mut events, "I am a data scientist").await;
    run_turn(
        &session,
        &mut events,
        "Actually I write Rust; note project X",
    )
    .await;
    let read = |name: &str| std::fs::read_to_string(memory.join(name)).ok();
    assert_eq!(read("MEMORY.md").as_deref(), Some(INDEX_AFTER));
    assert!(read("feedback_style.md").is_some());

    let prompts: Vec<String> = std::fs::read_to_string(&captured)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|f| f["type"] == "user")
        .map(|f| f["uuid"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(prompts.len(), 2);

    // A dry run counts what the rewind of turn 2 would undo and changes nothing.
    let dry = session
        .rewind_files(&prompts[1], Some(true))
        .await
        .expect("dry run");
    assert_eq!(
        dry["goatAutoMemory"],
        json!({"dryRun": true, "restored": 2, "deleted": 2, "kept": 1, "unchanged": 0})
    );
    assert_eq!(read("MEMORY.md").as_deref(), Some(INDEX_AFTER));
    // Claude's answer does not say it rewound: memory only counts.
    let unsure = session
        .rewind_files(&prompts[1], None)
        .await
        .expect("no canRewind");
    assert_eq!(unsure["goatAutoMemory"]["dryRun"], json!(true));
    assert_eq!(read("MEMORY.md").as_deref(), Some(INDEX_AFTER));

    // Rewinding turn 2 puts turn 1's memory back (Claude's later `modified:` stamp ignored),
    // restores the index, and deletes the files turn 2 (and its subagent) created; the subagent
    // write Claude reported no structured result for is kept and counted.
    let rewound = session
        .rewind_files(&prompts[1], None)
        .await
        .expect("rewind 2");
    assert_eq!(rewound["canRewind"], json!(true));
    assert_eq!(
        rewound["goatAutoMemory"],
        json!({"dryRun": false, "restored": 2, "deleted": 2, "kept": 1, "unchanged": 0})
    );
    assert_eq!(read("user_role.md").as_deref(), Some(ROLE_A));
    assert_eq!(read("MEMORY.md").as_deref(), Some(INDEX_BEFORE));
    assert_eq!(read("project_x.md"), None);
    assert_eq!(read("feedback_style.md"), None);
    assert_eq!(
        read("reference_links.md").as_deref(),
        Some("See the wiki.\n")
    );
    // The settled files are forgotten; the kept one is tried again.
    let again = session
        .rewind_files(&prompts[1], None)
        .await
        .expect("rewind 2 again");
    assert_eq!(
        again["goatAutoMemory"],
        json!({"dryRun": false, "restored": 0, "deleted": 0, "kept": 1, "unchanged": 0})
    );

    // Rewinding turn 1 too deletes the memory it created (turn 2's undone image no longer stands
    // for that file).
    let first = session
        .rewind_files(&prompts[0], None)
        .await
        .expect("rewind 1");
    assert_eq!(
        first["goatAutoMemory"],
        json!({"dryRun": false, "restored": 0, "deleted": 1, "kept": 1, "unchanged": 0})
    );
    assert_eq!(read("user_role.md"), None);
    assert_eq!(read("MEMORY.md").as_deref(), Some(INDEX_BEFORE));

    session.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
