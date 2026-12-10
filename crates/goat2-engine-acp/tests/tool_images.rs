//! Tool rows show the images an ACP agent's tool result carries or names (lane ENG-MEDIA): an ACP
//! image content block, an MCP image in `rawOutput`, and the workspace image a finished read row
//! names (Copilot answers a read of an image with text only). Run against the fake agent
//! (`src/bin/acp_mock_agent.rs`); no real agent, no login, no network.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
    TurnItemBody,
};
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, AcpTimeouts, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, McpEndpoint, SessionSpec,
    TurnOutcome, TurnSettings,
};
use serde_json::{Value, json};

struct Flavor {
    script: String,
}

impl AcpFlavor for Flavor {
    fn driver(&self) -> &str {
        "acpRegistry"
    }
    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::AcpRegistry {
            agent_id: "mock".into(),
        }
    }
    fn launch(&self, _spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let mut command = LaunchCommand::new(
            env!("CARGO_BIN_EXE_goat2-acp-mock-agent"),
            Vec::<String>::new(),
        );
        command.env = vec![("GOAT_ACP_SCRIPT".into(), self.script.clone())];
        Ok(command)
    }
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("mock"),
        model: "mock-default".into(),
        options: None,
    }
}

const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE,
    0x42, 0x60, 0x82,
];

fn b64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// One tool call named `title` that finishes with `done` (the completing update's fields).
fn tool(id: &str, kind: &str, raw_input: Value, done: Value) -> [Value; 2] {
    let mut update = json!({"sessionUpdate": "tool_call_update", "toolCallId": id});
    for (key, value) in done.as_object().unwrap() {
        update[key] = value.clone();
    }
    [
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": id, "title": id,
            "kind": kind, "status": "in_progress", "rawInput": raw_input}}),
        json!({"update": update}),
    ]
}

/// The finished tool rows of one turn of the fake agent playing `steps` in `cwd`, by title.
async fn tool_rows(
    dir: &std::path::Path,
    cwd: &std::path::Path,
    steps: &[Value],
) -> Vec<(String, Value)> {
    tool_rows_after(dir, cwd, steps, || {}).await
}

/// [tool_rows] with `before_turn` run once the session has started, before the turn.
async fn tool_rows_after(
    dir: &std::path::Path,
    cwd: &std::path::Path,
    steps: &[Value],
    before_turn: impl FnOnce(),
) -> Vec<(String, Value)> {
    let script = dir.join("steps.jsonl");
    let lines: Vec<String> = steps.iter().map(Value::to_string).collect();
    std::fs::write(&script, lines.join("\n")).unwrap();
    let spec = SessionSpec::new(
        ThreadId::new("thread-1"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("mock"),
            model_selection: selection(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "test-token".into(),
        },
    );
    let mut handle: EngineHandle = AcpEngineFactory::new(Arc::new(Flavor {
        script: script.to_string_lossy().into_owned(),
    }))
    .with_mcp_bridge(McpBridgeCommand::new(
        "/goat2-test/bin/goat2-acp-mcp-bridge",
        Vec::<String>::new(),
    ))
    .with_timeouts(AcpTimeouts {
        request: Duration::from_secs(10),
        session_load: Duration::from_secs(10),
        cancel: Duration::from_secs(2),
    })
    .start(spec)
    .await
    .expect("start");
    before_turn();
    handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: goat2_contracts::InputId::new("in-1"),
                text: "go".into(),
                attachments: vec![],
            }],
            &TurnSettings::new(selection(), RuntimeMode::FullAccess),
        )
        .await;
    let mut rows = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event in time")
            .expect("event");
        match event {
            EngineEvent::ItemCompleted { item, .. } => {
                if let TurnItemBody::DynamicTool {
                    tool_name, output, ..
                } = item.body
                {
                    rows.push((tool_name.unwrap_or_default(), output.unwrap_or(Value::Null)));
                }
            }
            EngineEvent::TurnFinished { outcome, .. } => {
                assert_eq!(outcome, TurnOutcome::Done);
                break;
            }
            _ => {}
        }
    }
    handle.session.shutdown().await;
    rows
}

fn images_of(output: &Value) -> Vec<Value> {
    let blocks = match output {
        Value::Array(blocks) => blocks.clone(),
        Value::Object(map) => map
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    blocks
        .into_iter()
        .filter(|b| b["type"] == "image")
        .collect()
}

fn text_of(output: &Value) -> String {
    match output {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// An ACP image content block and an MCP image in `rawOutput` join the row beside its text (GOAT 1
/// showed `[ACP image (image/png)]`); an unsupported type stays out.
#[tokio::test]
async fn inline_tool_result_images_join_the_row() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let data = b64(PNG);
    let mut steps = Vec::new();
    steps.extend(tool(
        "acp_image",
        "other",
        json!({}),
        json!({"status": "completed", "content": [
            {"type": "content", "content": {"type": "text", "text": "snapshot taken"}},
            {"type": "content", "content": {"type": "image", "mimeType": "image/png", "data": data}},
        ]}),
    ));
    steps.extend(tool(
        "mcp_raw",
        "other",
        json!({}),
        json!({"status": "completed", "rawOutput": {"content": [
            {"type": "text", "text": "shot saved"},
            {"type": "image", "mimeType": "image/png", "data": data},
        ]}}),
    ));
    steps.extend(tool(
        "svg",
        "other",
        json!({}),
        json!({"status": "completed", "content": [
            {"type": "content", "content": {"type": "text", "text": "vector"}},
            {"type": "content", "content": {"type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zz4="}},
        ]}),
    ));
    let rows = tool_rows(dir.path(), &cwd, &steps).await;
    let row = |id: &str| {
        rows.iter()
            .find(|(name, _)| name == id)
            .map(|(_, output)| output.clone())
            .unwrap_or_else(|| panic!("{id} in {rows:#?}"))
    };
    for (id, text) in [("acp_image", "snapshot taken"), ("mcp_raw", "shot saved")] {
        let output = row(id);
        let images = images_of(&output);
        assert_eq!(images.len(), 1, "{id}: {output:#}");
        assert_eq!(images[0]["mimeType"], "image/png", "{id}");
        assert_eq!(images[0]["data"], data.as_str(), "{id}");
        assert!(
            text_of(&output).contains(text),
            "{id} keeps its text: {output:#}"
        );
    }
    let svg = row("svg");
    assert!(images_of(&svg).is_empty(), "{svg:#}");
    assert_eq!(svg, json!("vector"));
}

/// A finished read row naming an image in the thread's workspace shows it (Copilot's read of an
/// image returns only `Viewed image file successfully.`); a path outside the workspace, a link, a hard
/// link, a `..` escape, a non-image under an image name, a failed read and a non-read row stay text.
#[cfg(unix)]
#[tokio::test]
async fn read_rows_show_the_workspace_image_they_name() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(cwd.join("shots")).unwrap();
    std::fs::write(cwd.join("shots/blue.png"), PNG).unwrap();
    let outside = dir.path().join("outside.png");
    std::fs::write(&outside, PNG).unwrap();
    std::os::unix::fs::symlink(&outside, cwd.join("link.png")).unwrap();
    std::fs::hard_link(&outside, cwd.join("hard.png")).unwrap();
    std::fs::write(cwd.join("fake.png"), b"not an image").unwrap();
    let ws = cwd.to_str().unwrap().to_owned();
    let viewed = json!({"content": "Viewed image file successfully.", "detailedContent": "Viewed image file"});
    let read = |id: &str, path: String| {
        tool(
            id,
            "read",
            json!({"path": path.clone()}),
            json!({"status": "completed", "rawOutput": viewed.clone(), "locations": [{"path": path}]}),
        )
    };
    let mut steps = Vec::new();
    steps.extend(read("absolute", format!("{ws}/shots/blue.png")));
    steps.extend(tool(
        "relative",
        "read",
        json!({"file_path": "shots/blue.png"}),
        json!({"status": "completed", "rawOutput": viewed.clone()}),
    ));
    steps.extend(read("outside", outside.to_str().unwrap().to_owned()));
    steps.extend(read("symlink", format!("{ws}/link.png")));
    steps.extend(read("hardlink", format!("{ws}/hard.png")));
    steps.extend(read("escape", format!("{ws}/shots/../../outside.png")));
    steps.extend(read("fake", format!("{ws}/fake.png")));
    steps.extend(tool(
        "failed",
        "read",
        json!({"path": format!("{ws}/shots/blue.png")}),
        json!({"status": "failed", "rawOutput": "denied"}),
    ));
    steps.extend(tool(
        "not_read",
        "other",
        json!({"path": format!("{ws}/shots/blue.png")}),
        json!({"status": "completed", "rawOutput": "done"}),
    ));
    let rows = tool_rows(dir.path(), &cwd, &steps).await;
    let row = |id: &str| {
        rows.iter()
            .find(|(name, _)| name == id)
            .map(|(_, output)| output.clone())
            .unwrap_or_else(|| panic!("{id} in {rows:#?}"))
    };
    for id in ["absolute", "relative"] {
        let output = row(id);
        let images = images_of(&output);
        assert_eq!(images.len(), 1, "{id}: {output:#}");
        assert_eq!(images[0]["data"], b64(PNG).as_str(), "{id}");
        assert!(
            text_of(&output).contains("Viewed image file successfully."),
            "{id} keeps its text: {output:#}"
        );
    }
    for id in [
        "outside", "symlink", "hardlink", "escape", "fake", "failed", "not_read",
    ] {
        let output = row(id);
        assert!(images_of(&output).is_empty(), "{id}: {output:#}");
        assert!(
            output.is_string(),
            "{id} keeps its text as it was: {output:#}"
        );
    }
}

/// Screen rows never keep their output (the screen privacy rule): an image in a screen cell's
/// result is not attached either (review R1).
#[tokio::test]
async fn screen_rows_keep_no_image() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let data = b64(PNG);
    let steps = [
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "screen", "name": "goat_screen_run",
            "title": "screen", "kind": "other", "status": "in_progress", "rawInput": {"code": "return 1"}}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "screen", "status": "completed",
            "rawOutput": {"content": [{"type": "text", "text": "shot"}, {"type": "image", "mimeType": "image/png", "data": data}]},
            "content": [{"type": "content", "content": {"type": "image", "mimeType": "image/png", "data": data}}]}}),
    ];
    let rows = tool_rows(dir.path(), &cwd, &steps).await;
    let (_, output) = rows
        .iter()
        .find(|(name, _)| name == "goat_screen_run")
        .unwrap_or_else(|| panic!("screen row in {rows:#?}"));
    assert_eq!(output, &Value::Null, "{output:#}");
}

/// The workspace is pinned when the session starts: replaced by a link to another folder later
/// (review R1) or by another real folder renamed into its place (review R2), a read row's image
/// is not read from the replacement.
#[cfg(unix)]
#[tokio::test]
async fn a_workspace_replaced_by_a_link_reads_nothing() {
    for link in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("w");
        std::fs::create_dir_all(&cwd).unwrap();
        let victim = dir.path().join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("victim.png"), PNG).unwrap();
        let steps: Vec<Value> = tool(
            "swapped",
            "read",
            json!({"path": "victim.png"}),
            json!({"status": "completed", "rawOutput": "Viewed image file successfully."}),
        )
        .into();
        let moved = dir.path().join("moved");
        let rows = tool_rows_after(dir.path(), &cwd, &steps, || {
            std::fs::rename(&cwd, &moved).unwrap();
            if link {
                std::os::unix::fs::symlink(&victim, &cwd).unwrap();
            } else {
                std::fs::rename(&victim, &cwd).unwrap();
            }
        })
        .await;
        let (_, output) = rows
            .iter()
            .find(|(name, _)| name == "swapped")
            .unwrap_or_else(|| panic!("swapped in {rows:#?}"));
        assert_eq!(
            output,
            &json!("Viewed image file successfully."),
            "replaced by a link: {link}"
        );
    }
}
