//! End-to-end Rust-side secret redaction tests for `goat2_engine_sdk::helper` (Wave 10 P1-3).
//! Uses dynamically constructed synthetic secret tokens (zero static GH013 literals).

use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, InputId, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
    TurnItemBody,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineInput, ExternalMcpTransport, McpEndpoint,
    ProviderTarget, ResolvedExternalMcpServer, SessionSpec, TurnOutcome, TurnSettings,
    TurnStartResult,
};
use goat2_engine_sdk::{HelperFactory, HelperLaunch};

fn synthetic_secrets() -> (String, String, String, String) {
    let bearer = ["goat", "mcp", "bearer", "canary", "9a8b7c6d"].join("-");
    let ext_stdio = ["ext", "stdio", "secret", "canary", "11223344"].join("-");
    let ext_http_bare = ["ext", "http", "token", "canary", "55667788"].join("-");
    let server_pw = ["srv", "pass", "canary", "99887766"].join("-");
    (bearer, ext_stdio, ext_http_bare, server_pw)
}

fn temp_helper_script(name: &str, body: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "goat2-helper-redaction-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("helper.mjs");
    std::fs::write(&entry, body).unwrap();
    (dir, entry)
}

fn build_spec(bearer: &str, ext_stdio: &str, ext_http_bare: &str, server_pw: &str) -> SessionSpec {
    SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: ThreadId::from("thr-helper-redact"),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("opencode"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("opencode"),
                model: "test-model".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: bearer.into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: Some(ProviderTarget {
            instance_id: ProviderInstanceId::from("opencode"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: Some("http://127.0.0.1:4096".into()),
            server_password: Some(server_pw.into()),
        }),
        external_mcp_servers: vec![
            ResolvedExternalMcpServer {
                name: "fs".into(),
                provider_name: "fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec![],
                    env: [("API_KEY".to_owned(), ext_stdio.to_owned())].into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "linear".into(),
                provider_name: "linear_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.example.invalid/sse".into(),
                    headers: [(
                        "Authorization".to_owned(),
                        format!("Bearer {ext_http_bare}"),
                    )]
                    .into(),
                },
            },
        ],
        native_subagent_limit: None,
        skills: Default::default(),
    }
}

fn turn_settings() -> TurnSettings {
    TurnSettings {
        interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
        run_id: None,
        model_selection: ModelSelection {
            instance_id: ProviderInstanceId::from("opencode"),
            model: "test-model".into(),
            options: None,
        },
        runtime_mode: RuntimeMode::FullAccess,
    }
}

fn prompt_input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::from("in-1"),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

#[tokio::test]
async fn helper_redacts_secrets_across_all_events_chunks_and_errors() {
    let (bearer, ext_stdio, ext_http_bare, server_pw) = synthetic_secrets();
    let script = r#"
import * as readline from "node:readline";
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
let secrets = { bearer: "", extStdio: "", extHttp: "", serverPw: "" };
const emit = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");

rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    secrets.bearer = req.params.mcp.bearerToken;
    secrets.extStdio = req.params.externalMcpServers[0].env.API_KEY;
    secrets.extHttp = req.params.externalMcpServers[1].headers.Authorization;
    secrets.serverPw = req.params.serverPassword;
    emit({ id: req.id, result: { engineRef: "eng-redact-1" } });
    return;
  }
  if (req.method === "turn.start") {
    const text = req.params.inputs[0].text;
    if (text === "decline") {
      emit({ id: req.id, result: { status: "declined", reason: `bad auth ${secrets.bearer} ${secrets.serverPw}` } });
      return;
    }
    emit({ id: req.id, result: { status: "accepted", turnId: "t1" } });
    // Split bearer across two TextDelta chunks!
    const mid = Math.floor(secrets.bearer.length / 2);
    emit({ event: { type: "text_delta", turnId: "t1", itemId: "msg-1", text: "prefix " + secrets.bearer.slice(0, mid) } });
    emit({ event: { type: "text_delta", turnId: "t1", itemId: "msg-1", text: secrets.bearer.slice(mid) + " suffix" } });
    // Split serverPw across two ContentDelta chunks!
    const pwMid = Math.floor(secrets.serverPw.length / 2);
    emit({ event: { type: "content_delta", turnId: "t1", itemId: "cmd-1", streamKind: "command_output", text: "pw=" + secrets.serverPw.slice(0, pwMid) } });
    emit({ event: { type: "content_delta", turnId: "t1", itemId: "cmd-1", streamKind: "command_output", text: secrets.serverPw.slice(pwMid) + "!" } });
    // ItemCompleted with AssistantMessage + CommandExecution + DynamicTool
    const base = (id, title) => ({
      id,
      providerTurnId: "t1",
      nativeItemRef: { driver: "opencode", nativeId: null, strength: "none" },
      parentItemId: null,
      status: "completed",
      title,
      startedAt: null,
      completedAt: "2026-12-06T00:00:00Z",
      updatedAt: "2026-12-06T00:00:00Z"
    });
    emit({
      event: {
        type: "item_completed",
        turnId: "t1",
        item: {
          ...base("msg-1", `title ${secrets.extStdio}`),
          type: "assistant_message",
          messageId: "m-1",
          text: `all: ${secrets.bearer} ${secrets.extStdio} ${secrets.extHttp} ${secrets.serverPw}`,
          streaming: false
        }
      }
    });
    emit({
      event: {
        type: "item_completed",
        turnId: "t1",
        item: {
          ...base("cmd-1", `cmd ${secrets.bearer}`),
          type: "command_execution",
          input: `curl -H "Authorization: Bearer ${secrets.bearer}"`,
          output: `pw=${secrets.serverPw} ext=${secrets.extStdio}`
        }
      }
    });
    emit({
      event: {
        type: "item_completed",
        turnId: "t1",
        item: {
          ...base("tool-1", `tool ${secrets.serverPw}`),
          type: "dynamic_tool",
          toolName: "ext_call",
          input: { token: secrets.bearer, nested: [secrets.extStdio] },
          output: { body: `${secrets.extHttp} ${secrets.serverPw}` },
          toolSummary: `called with ${secrets.serverPw}`
        }
      }
    });
    emit({
      event: {
        type: "request_opened",
        turnId: "t1",
        key: "req-1",
        kind: "approval",
        summary: `approve ${secrets.bearer}`
      }
    });
    emit({
      event: {
        type: "session_request_opened",
        key: "sreq-1",
        kind: "question",
        summary: `ask ${secrets.extStdio}`
      }
    });
    emit({
      event: {
        type: "auth_required",
        turnId: "t1",
        message: `sign in failed with ${secrets.extHttp}`
      }
    });
    emit({
      event: {
        type: "subagent_update",
        turnId: "t1",
        subagentId: "sub-1",
        status: "running",
        title: `sub ${secrets.bearer}`,
        progress: `step ${secrets.serverPw}`
      }
    });
    emit({ log: { level: "warn", message: `debug leaked ${secrets.bearer} ${secrets.serverPw}` } });
    emit({
      event: {
        type: "turn_finished",
        turnId: "t1",
        outcome: { type: "failed", reason: `boom ${secrets.extStdio} ${secrets.serverPw}` }
      }
    });
    return;
  }
  if (req.method === "turn.interrupt") {
    emit({ id: req.id, error: { code: "internal", message: `interrupt failed ${secrets.bearer}` } });
    return;
  }
  if (req.method === "shutdown") {
    emit({ id: req.id, result: {} });
    emit({ event: { type: "exited", reason: `exited with ${secrets.serverPw}` } });
    process.exit(0);
  }
});
"#;
    let (dir, entry) = temp_helper_script("events", script);
    let factory = HelperFactory::fake(EngineDriver::Opencode, HelperLaunch::new("node", &entry));
    let mut handle = factory
        .start(build_spec(&bearer, &ext_stdio, &ext_http_bare, &server_pw))
        .await
        .expect("helper starts");

    // 1. Declined turn_start_result must redact secrets.
    let declined = handle
        .session
        .start_turn(prompt_input("decline"), &turn_settings())
        .await;
    match declined {
        TurnStartResult::Declined { reason } => {
            assert!(
                !reason.contains(&bearer),
                "bearer leaked in turn_start_result: {reason}"
            );
            assert!(
                !reason.contains(&server_pw),
                "server_pw leaked in turn_start_result: {reason}"
            );
        }
        other => panic!("expected Declined, got {other:?}"),
    }

    // 2. transport_error from interrupt must redact secrets.
    let interrupt_err = handle.session.interrupt("t1").await.unwrap_err();
    let interrupt_msg = interrupt_err.to_string();
    assert!(
        !interrupt_msg.contains(&bearer),
        "bearer leaked in transport_error: {interrupt_msg}"
    );

    // 3. Turn events: split deltas, items, requests, auth, subagent, turn_finished, exited.
    let start_res = handle
        .session
        .start_turn(prompt_input("run"), &turn_settings())
        .await;
    assert!(matches!(start_res, TurnStartResult::Accepted { .. }));

    let mut events = Vec::new();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event within 10s")
            .expect("channel open");
        let done = matches!(ev, EngineEvent::TurnFinished { .. });
        events.push(ev);
        if done {
            break;
        }
    }
    handle.session.shutdown().await;
    while let Ok(Some(ev)) =
        tokio::time::timeout(Duration::from_millis(200), handle.events.recv()).await
    {
        events.push(ev);
    }
    let _ = std::fs::remove_dir_all(&dir);

    let serialized = format!("{events:?}");
    for (name, secret) in [
        ("bearer", &bearer),
        ("ext_stdio", &ext_stdio),
        ("ext_http_bare", &ext_http_bare),
        ("server_pw", &server_pw),
    ] {
        assert!(
            !serialized.contains(secret.as_str()),
            "{name} leaked in emitted helper events:\n{serialized}"
        );
    }

    // Verify chunked deltas reassembled cleanly with [redacted] in place of split secrets.
    let text_deltas: String = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text_deltas, "prefix [redacted] suffix");

    let cmd_deltas: String = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ContentDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(cmd_deltas, "pw=[redacted]!");

    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { reason },
            ..
        } if reason.contains("[redacted]")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::ItemCompleted { item, .. }
            if matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text.contains("[redacted]"))
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::ItemCompleted { item, .. }
            if matches!(&item.body, TurnItemBody::CommandExecution { output: Some(out), .. } if out.contains("[redacted]"))
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::ItemCompleted { item, .. }
            if matches!(&item.body, TurnItemBody::DynamicTool { tool_summary: Some(summary), .. } if summary.contains("[redacted]"))
    )));
}

#[tokio::test]
async fn helper_redacts_secrets_in_start_error_and_reported_sign_in() {
    let (bearer, ext_stdio, ext_http_bare, server_pw) = synthetic_secrets();
    let script = r#"
import * as readline from "node:readline";
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
const emit = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    const bearer = req.params.mcp.bearerToken;
    const pw = req.params.serverPassword;
    emit({ event: { type: "auth_required", message: `auth failed for ${bearer}` } });
    emit({ id: req.id, error: { code: "start_failed", message: `cannot connect with ${pw}` } });
  }
});
"#;
    let (dir, entry) = temp_helper_script("start-err", script);
    let factory = HelperFactory::fake(EngineDriver::Opencode, HelperLaunch::new("node", &entry));
    let err = factory
        .start(build_spec(&bearer, &ext_stdio, &ext_http_bare, &server_pw))
        .await
        .expect_err("initialize should fail");
    let _ = std::fs::remove_dir_all(&dir);
    let msg = match err {
        EngineError::StartFailed(m) => m,
        other => panic!("expected StartFailed, got {other:?}"),
    };
    assert!(
        !msg.contains(&bearer),
        "bearer leaked in reported_sign_in: {msg}"
    );
    assert!(
        !msg.contains(&server_pw),
        "server_pw leaked in start_error: {msg}"
    );
    assert!(
        msg.contains("[redacted]"),
        "expected redaction marker in {msg}"
    );
}
