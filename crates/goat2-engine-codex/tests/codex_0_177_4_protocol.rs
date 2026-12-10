//! Live-session round-trip tests for Codex `0.177.4` protocol additions:
//! - `turn/start` forwards `clientTurnId` from `TurnSettings.run_id`
//! - `CodexSession::list_thread_metadata` (`thread/metadata/list`) clamps `limit`, scrubs both
//!   session-scoped secrets and shared credentials, maps `-32601` to `EngineError::Unsupported`,
//!   and rejects blank `turn_id` locally without touching the wire.

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

#[cfg(unix)]
#[tokio::test]
async fn codex_0_177_4_client_turn_id_and_thread_metadata_list_session_round_trip() {
    use std::path::PathBuf;

    use goat2_contracts::{
        EngineConfig, EngineDriver, InputId, ModelSelection, ProviderInstanceId, RunId,
        RuntimeMode, ThreadId,
    };
    use goat2_engine_api::{
        EngineError, EngineInput, McpEndpoint, SessionSpec, TurnSettings, TurnStartResult,
    };
    use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
    use serde_json::{Value, json};

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir_path = std::env::temp_dir().join(format!(
        "goat2-codex-0-177-4-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir_path).expect("create temp dir");
    let dir = TempDir(dir_path);
    let captured = dir.0.join("captured.jsonl");
    let fake_codex = dir.0.join("fake-codex");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys
out = open({captured:?}, "a", encoding="utf-8")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    out.write(line + "\n")
    out.flush()
    frame = json.loads(line)
    rid = frame.get("id")
    method = frame.get("method")
    params = frame.get("params") or {{}}
    if rid is None:
        continue
    if method == "initialize":
        resp = {{"id": rid, "result": {{"userAgent": "codex/0.177.4", "platformOs": "linux"}}}}
    elif method == "thread/start":
        resp = {{"id": rid, "result": {{"thread": {{"id": "codex-thr-1", "status": {{"type": "idle"}}}}, "model": "gpt-6.1-terra"}}}}
    elif method == "config/read":
        resp = {{"id": rid, "result": {{"config": {{}}}}}}
    elif method == "account/rateLimits/read":
        resp = {{"id": rid, "result": {{"rateLimits": None}}}}
    elif method == "thread/goal/get":
        resp = {{"id": rid, "error": {{"code": -32601, "message": "Method not found"}}}}
    elif method == "thread/backgroundTerminals/list":
        resp = {{"id": rid, "result": {{"data": []}}}}
    elif method == "turn/start":
        ctid = params.get("clientTurnId")
        resp = {{"id": rid, "result": {{"turn": {{"id": "turn-native-1", "clientTurnId": ctid, "status": "inProgress"}}}}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.write(json.dumps({{"method": "turn/started", "params": {{"threadId": "codex-thr-1", "turn": {{"id": "turn-native-1", "clientTurnId": ctid, "status": "inProgress"}}}}}}) + "\n")
        sys.stdout.write(json.dumps({{"method": "turn/completed", "params": {{"threadId": "codex-thr-1", "turn": {{"id": "turn-native-1", "clientTurnId": ctid, "status": "completed"}}}}}}) + "\n")
        sys.stdout.flush()
        continue
    elif method == "thread/metadata/list":
        if params.get("turnId") == "unsupported-sim":
            resp = {{"id": rid, "error": {{"code": -32601, "message": "Unknown method thread/metadata/list (tok goat-codex-tok-777)"}}}}
        else:
            resp = {{"id": rid, "result": {{
                "data": [{{
                    "turnId": params.get("turnId") or "turn-native-1",
                    "firstSeenOrdinal": 1,
                    "sourceItemId": "item-1",
                    "record": {{
                        "type": "steer",
                        "contentIndex": 0,
                        "input": {{
                            "type": "text",
                            "text": "leak goat-codex-tok-777 and sk-proj-ABCDEFGHIJKLMNOP1234"
                        }}
                    }}
                }}],
                "nextCursor": "cur-next",
                "unavailableTurnIds": []
            }}}}
    else:
        resp = {{"id": rid, "result": {{}}}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#,
        captured = captured.to_string_lossy()
    );
    test_script::write_script(&fake_codex, &script);

    let options = CodexEngineOptions {
        program: PathBuf::from(&fake_codex),
        ..CodexEngineOptions::default()
    };
    let factory = CodexEngineFactory::new(options);

    let spec = SessionSpec::new(
        ThreadId::from("thr-codex-meta"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: dir.0.to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "goat-codex-tok-777".into(),
        },
    );
    let (session, mut events, _engine_ref) = factory
        .start_codex(spec)
        .await
        .expect("start codex session");

    // 1. Blank turn_id rejected locally without touching the wire.
    assert!(matches!(
        session
            .list_thread_metadata(Some("   "), None, Some(10))
            .await,
        Err(EngineError::Unsupported(_))
    ));

    // 2. `list_thread_metadata` round-trips, clamps limit to 128, and redacts BOTH session bearer
    //    token and shared API keys inside returned metadata records.
    let page = session
        .list_thread_metadata(Some("turn-native-1"), Some("cur-0"), Some(500))
        .await
        .expect("list_thread_metadata");
    assert_eq!(page.data.len(), 1);
    assert_eq!(page.next_cursor.as_deref(), Some("cur-next"));
    let text = page.data[0]
        .record
        .pointer("/input/text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        !text.contains("goat-codex-tok-777"),
        "session secret must be redacted: {text}"
    );
    assert!(
        !text.contains("sk-proj-ABCDEFGHIJKLMNOP1234"),
        "shared credential must be redacted: {text}"
    );

    // 3. `-32601` maps to EngineError::Unsupported with diagnostic scrubbing.
    let err = session
        .list_thread_metadata(Some("unsupported-sim"), None, None)
        .await
        .unwrap_err();
    match err {
        EngineError::Unsupported(msg) => {
            assert!(
                !msg.contains("goat-codex-tok-777"),
                "error message must be scrubbed: {msg}"
            );
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }

    // 4. `turn/start` carries `clientTurnId` from `TurnSettings.run_id`.
    let mut settings = TurnSettings::new(
        ModelSelection {
            instance_id: ProviderInstanceId::from("codex"),
            model: "gpt-6.1-terra".into(),
            options: None,
        },
        RuntimeMode::FullAccess,
    );
    settings.run_id = Some(RunId::new("run-client-turn-42"));
    let started = goat2_engine_api::EngineSession::start_turn(
        &session,
        vec![EngineInput {
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            kind: goat2_engine_api::classify_input(&EngineDriver::Codex, "hello", false),
            input_id: InputId::new("in-1"),
            text: "hello".into(),
            attachments: Vec::new(),
        }],
        &settings,
    )
    .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    // Drain until TurnFinished.
    let finished = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while let Some(ev) = events.recv().await {
            if matches!(ev, goat2_engine_api::EngineEvent::TurnFinished { .. }) {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    assert!(finished, "turn should finish cleanly");

    goat2_engine_api::EngineSession::shutdown(&session).await;

    let raw = std::fs::read_to_string(&captured).expect("captured log");
    let frames: Vec<Value> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let meta_req = frames
        .iter()
        .find(|f| f["method"] == "thread/metadata/list" && f["params"]["turnId"] == "turn-native-1")
        .expect("thread/metadata/list frame sent");
    assert_eq!(meta_req["params"]["limit"], json!(128));
    assert_eq!(meta_req["params"]["cursor"], json!("cur-0"));

    let turn_req = frames
        .iter()
        .find(|f| f["method"] == "turn/start")
        .expect("turn/start frame sent");
    assert_eq!(
        turn_req["params"]["clientTurnId"],
        json!("run-client-turn-42")
    );
}
