//! Grok 2.0.25 (npm `@xai-official/grok` 1.0.116): its handshake, sign-in, models and media tools.
//!
//! `fixtures/grok_1_0_116_initialize.json` is the CLI's own `initialize` answer in an empty home on
//! 2026-12-24, without its folder, host name and agent ids. The `session/new` notices, the sign-in
//! refusal and the accepted `xai.api_key` method were observed the same way. The media calls are built
//! from the tool and variant names in the CLI: no signed-in call was recorded.
#![cfg(unix)]

#[path = "support/script.rs"]
mod script;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode, TurnItem, TurnItemBody,
    TurnItemStatus,
};
use goat2_engine_acp::agents::grok_slots::GrokAuthSlot;
use goat2_engine_acp::{AcpEngineFactory, agents::grok::Grok, agents::grok_auth::GrokAuth};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, LaunchSpec, McpEndpoint,
    ProviderTarget, SessionSpec, TurnOutcome, TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};

const INITIALIZE: &str = include_str!("fixtures/grok_1_0_116_initialize.json");

/// The phases 1.0.116 reports, before and after its `session/new` answer.
const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, sys

HERE = os.path.dirname(os.path.abspath(__file__))
signed_in = os.path.exists(os.path.join(HERE, "signed-in"))

def send(frame):
    print(json.dumps({"jsonrpc": "2.0", **frame}), flush=True)

def phase(name):
    send({"method": "_x.ai/session/setup",
          "params": {"method": "session/new", "phase": name, "sessionId": None}})

initialize = json.load(open(os.path.join(HERE, "initialize.json")))
for raw in sys.stdin:
    frame = json.loads(raw)
    with open(os.path.join(HERE, "log.jsonl"), "a") as log:
        log.write(json.dumps(frame) + "\n")
    method, rid = frame.get("method"), frame.get("id")
    if rid is None or method is None:
        continue
    if method == "initialize":
        send({"id": rid, "result": initialize})
    elif method == "authenticate":
        if frame["params"]["methodId"] == "xai.api_key" and os.environ.get("XAI_API_KEY"):
            signed_in = True
            send({"id": rid, "result": {}})
        else:
            send({"id": rid, "error": {"code": -32000, "message": "Authentication required"}})
    elif method == "session/new":
        for name in ["auth", "resolve_workspace", "folder_trust", "model_catalog"]:
            phase(name)
        if signed_in:
            send({"id": rid, "result": {"sessionId": "grok-session-1",
                                        "models": initialize["_meta"]["modelState"]}})
            phase("response_ready")
        else:
            send({"id": rid, "error": {"code": -32000, "message": "Authentication required",
                                       "data": "no auth method id provided"}})
    elif method == "session/prompt":
        for line in open(os.path.join(HERE, "updates.jsonl")):
            send({"method": "session/update",
                  "params": {"sessionId": "grok-session-1", "update": json.loads(line)}})
        send({"id": rid, "result": {"stopReason": "end_turn"}})
    else:
        send({"id": rid, "result": {}})
"#;

struct Fake {
    dir: tempfile::TempDir,
}

impl Fake {
    fn new(updates: &[Value]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("work")).unwrap();
        std::fs::write(dir.path().join("initialize.json"), INITIALIZE).unwrap();
        let lines: Vec<String> = updates.iter().map(Value::to_string).collect();
        std::fs::write(dir.path().join("updates.jsonl"), lines.join("\n")).unwrap();
        script::write_script(&dir.path().join("grok"), FAKE);
        Self { dir }
    }

    async fn start(&self, key: &str) -> Result<EngineHandle, EngineError> {
        start(
            &self.dir.path().join("grok"),
            &self.dir.path().join("work"),
            key,
        )
        .await
    }

    fn requests(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("log.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|frame| frame["method"] == method)
            .collect()
    }
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: "grok".into(),
        model: "grok-4.6".into(),
        options: None,
    }
}

/// Grok started as GOAT does, with its own empty home below `cwd`.
async fn start(binary: &Path, cwd: &Path, key: &str) -> Result<EngineHandle, EngineError> {
    let home = cwd.join("grok-home");
    std::fs::create_dir_all(&home).unwrap();
    let home = home.to_string_lossy().into_owned();
    let spec = SessionSpec {
        instance: Some(ProviderTarget {
            instance_id: ProviderInstanceId::new("grok"),
            launch: Some(LaunchSpec {
                binary: Some(binary.to_path_buf()),
                args: vec![],
                env: [
                    ("XAI_API_KEY".to_owned(), key.to_owned()),
                    ("HOME".to_owned(), home.clone()),
                    ("GROK_HOME".to_owned(), home),
                ]
                .into(),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            "t".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "grok".into(),
                model_selection: selection(),
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: cwd.to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "fake".into(),
            },
        )
    };
    // The slot store the app gives the driver: it says whether an account is signed in.
    let grok = Grok {
        auth: Some(Arc::new(GrokAuth::with_data_dir(&cwd.join("goat-data")))),
        ..Default::default()
    };
    AcpEngineFactory::new(Arc::new(grok))
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            "/goat2-test/bin/goat2-acp-mcp-bridge",
            Vec::<String>::new(),
        ))
        .with_deferred_finalize(Duration::ZERO)
        .start(spec)
        .await
}

/// 1.0.116 refuses `session/new` until `authenticate`, and takes an API key under a method it does not
/// list (it lists only `grok.com`, which opens a browser).
#[tokio::test]
async fn an_api_key_signs_in_with_the_method_the_cli_does_not_list() {
    let methods = &serde_json::from_str::<Value>(INITIALIZE).unwrap()["authMethods"];
    assert_eq!(methods.as_array().unwrap().len(), 1);
    assert_eq!(methods[0]["id"], "grok.com");
    let fake = Fake::new(&[]);
    let handle = fake.start("xai-test-key").await.expect("start");
    assert_eq!(handle.engine_ref.id, "grok-session-1");
    let used: Vec<Value> = (fake.requests("authenticate").iter())
        .map(|frame| frame["params"]["methodId"].clone())
        .collect();
    assert_eq!(used, ["xai.api_key"]);
    assert_eq!(fake.requests("initialize").len(), 1);
    handle.session.shutdown().await;
}

/// A signed-in account keeps paying for the session: the key next to it is not used to sign in.
#[tokio::test]
async fn a_signed_in_account_is_not_replaced_by_the_key() {
    let fake = Fake::new(&[]);
    std::fs::write(fake.dir.path().join("signed-in"), "").unwrap();
    let data = fake.dir.path().join("work/goat-data");
    let slots = GrokAuth::with_data_dir(&data);
    (slots.slots())
        .save_slot_record(GrokAuthSlot::Unified, "grok", None, None)
        .unwrap();
    let handle = fake.start("xai-test-key").await.expect("start");
    assert!(fake.requests("authenticate").is_empty());
    handle.session.shutdown().await;
}

/// Without a key the start fails and GOAT never picks the listed browser sign-in by itself.
#[tokio::test]
async fn a_signed_out_cli_fails_the_start_without_opening_a_browser() {
    let fake = Fake::new(&[]);
    assert!(fake.start("").await.is_err());
    assert_eq!(fake.requests("session/new").len(), 1);
    assert!(fake.requests("authenticate").is_empty());
}

fn call(id: &str, title: &str, input: Value, output: Value) -> [Value; 2] {
    [
        json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": title, "kind": "other", "status": "in_progress", "rawInput": input}),
        json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "completed", "rawOutput": output}),
    ]
}

/// Every media tool of 1.0.116, by tool name or by typed variant, is one media row: a running and
/// a finished title, and the metadata the clients draw it from.
#[tokio::test]
async fn image_and_video_tools_become_media_rows() {
    let calls = [
        call(
            "image",
            "image_gen",
            json!({"prompt": "a goat"}),
            json!({"path": "/tmp/goat.png"}),
        ),
        call(
            "edit",
            "image_edit",
            json!({"prompt": "bluer"}),
            json!({"path": "/tmp/blue.jpg"}),
        ),
        call(
            "animate",
            "image_to_video",
            json!({"prompt": "it walks", "image": "goat.png", "duration": 6, "aspect_ratio": "16:9"}),
            json!({"path": "/tmp/walk.mp4"}),
        ),
        call(
            "reference",
            "reference_to_video",
            json!({"prompt": "two goats", "images": ["a.png", "b.png"]}),
            json!({"path": "/tmp/two.webm"}),
        ),
        call(
            "typed",
            "Create a clip",
            json!({"variant": "GenerateVideo", "prompt": "hills"}),
            json!({"type": "VideoGen", "path": "/tmp/hills.mp4"}),
        ),
    ];
    let fake = Fake::new(&calls.concat());
    let mut handle = fake.start("xai-test-key").await.expect("start");
    let started = handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: "i".into(),
                text: "make media".into(),
                attachments: vec![],
            }],
            &TurnSettings::new(selection(), RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let (mut running, mut finished) = (Vec::new(), Vec::new());
    let outcome = loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("an event in time")
            .expect("events open");
        match event {
            EngineEvent::ItemStarted { item, .. } => running.push(*item),
            EngineEvent::ItemCompleted { item, .. }
                if matches!(item.body, TurnItemBody::DynamicTool { .. }) =>
            {
                finished.push(*item);
            }
            EngineEvent::TurnFinished { outcome, .. } => break outcome,
            _ => {}
        }
    };
    handle.session.shutdown().await;
    assert!(matches!(outcome, TurnOutcome::Done), "{outcome:?}");
    let titles = |items: &[TurnItem]| -> Vec<String> {
        (items.iter())
            .map(|item| item.title.clone().unwrap_or_default())
            .collect()
    };
    assert_eq!(
        titles(&running),
        [
            "Generating image",
            "Editing image",
            "Generating video",
            "Generating video",
            "Generating video"
        ]
    );
    assert_eq!(
        titles(&finished),
        [
            "Generated image",
            "Edited image",
            "Generated video",
            "Generated video",
            "Generated video"
        ]
    );
    let media: Vec<Value> = (finished.iter())
        .map(|item| {
            assert_eq!(item.status, TurnItemStatus::Completed);
            let TurnItemBody::DynamicTool {
                output: Some(output),
                ..
            } = &item.body
            else {
                panic!("{item:#?}");
            };
            // Where the clients read it from (packages/goat2-client/src/mediaGen.ts).
            output["mediaGen"].clone()
        })
        .collect();
    let kinds: Vec<&Value> = media.iter().map(|m| &m["kind"]).collect();
    assert_eq!(
        kinds,
        ["image", "image", "video", "video", "video"],
        "{media:#?}"
    );
    assert_eq!(media[2]["durationMs"], 6000);
    assert_eq!(media[2]["aspectRatio"], "16:9");
    assert_eq!(media[2]["mimeType"], "video/mp4");
    assert_eq!(media[3]["referenceCount"], 2);
    assert_eq!(media[3]["mimeType"], "video/webm");
}

/// Live: the real CLI named by `GOAT2_LIVE_GROK` opens a session in an empty home. The key is not a real
/// one and no prompt is sent. Run with `-- --ignored live_grok`.
#[tokio::test]
#[ignore = "needs a Grok CLI (GOAT2_LIVE_GROK=<path>)"]
async fn live_grok_opens_a_session() {
    let binary = PathBuf::from(std::env::var_os("GOAT2_LIVE_GROK").expect("GOAT2_LIVE_GROK"));
    let dir = tempfile::tempdir().unwrap();
    let handle = (start(&binary, dir.path(), "xai-not-a-real-key").await).expect("start");
    assert!(!handle.engine_ref.id.is_empty());
    handle.session.shutdown().await;
}
