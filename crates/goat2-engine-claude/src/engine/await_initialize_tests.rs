//! `--await-initialize` on the CLI versions that have it, and strict MCP sessions that attach no server
//! but GOAT's, through whole sessions against a fake CLI that records its arguments and input.

use super::*;
use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode};
use goat2_engine_api::{ExternalMcpTransport, McpEndpoint};

const FAKE: &str = r#"#!/usr/bin/env python3
import json, sys

args = sys.argv[1:]
if args == ["--version"]:
    print("@VERSION@ (Claude Code)")
    sys.exit(0)
with open("@LOG@", "a", encoding="utf-8") as log:
    log.write(json.dumps({"argv": args}) + "\n")
    log.flush()
    for raw in sys.stdin:
        frame = json.loads(raw)
        log.write(json.dumps(frame) + "\n")
        log.flush()
        if frame.get("type") == "control_request":
            print(json.dumps({"type": "control_response", "response": {
                "subtype": "success", "request_id": frame["request_id"], "response": {}}}), flush=True)
"#;

pub(super) struct Fake {
    pub(super) dir: tempfile::TempDir,
    pub(super) options: ClaudeEngineOptions,
}

impl Fake {
    fn new(version: &str) -> Self {
        Self::with_script(&FAKE.replace("@VERSION@", version))
    }

    /// A session whose CLI is `script`, `@LOG@` in it being this fake's log file.
    pub(super) fn with_script(script: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["repo", "claude-home"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
        }
        let binary = dir.path().join("claude");
        let log = dir.path().join("log.jsonl");
        let script = script.replace("@LOG@", &log.to_string_lossy());
        crate::test_script::write_script(&binary, &script);
        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = binary;
        options.launch.env.push((
            "CLAUDE_CONFIG_DIR".to_owned(),
            dir.path()
                .join("claude-home")
                .to_string_lossy()
                .into_owned(),
        ));
        Self { dir, options }
    }

    pub(super) fn spec(&self, subagents: Option<u32>) -> SessionSpec {
        let instance = ProviderInstanceId::from("claude-await");
        let mut spec = SessionSpec::new(
            ThreadId::from(format!("thr-await-{}", util::uuid())),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: instance.clone(),
                model_selection: ModelSelection {
                    instance_id: instance,
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: self.dir.path().join("repo").to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-session-token-0123456789".into(),
            },
        );
        spec.native_subagent_limit = subagents;
        spec
    }

    /// The arguments of the only CLI start, and every frame written to it.
    fn log(&self) -> (Vec<String>, Vec<Value>) {
        let text = std::fs::read_to_string(self.dir.path().join("log.jsonl")).unwrap();
        let mut lines = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap());
        let argv = serde_json::from_value(lines.next().unwrap()["argv"].take()).unwrap();
        let frames: Vec<Value> = lines.collect();
        assert!(frames.iter().all(|f| f.get("argv").is_none()), "one start");
        (argv, frames)
    }

    async fn started(&self, subagents: Option<u32>) -> (Vec<String>, Vec<Value>) {
        let factory = ClaudeEngineFactory::new(self.options.clone());
        let (session, _events, _) = factory
            .start_claude_session(self.spec(subagents))
            .await
            .expect("start");
        session.shutdown().await;
        self.log()
    }
}

fn subtype(frame: &Value) -> Option<&str> {
    frame.pointer("/request/subtype").and_then(Value::as_str)
}

#[tokio::test]
async fn the_cli_waits_for_initialize_when_its_version_can() {
    for (version, waits) in [("2.1.260", false), ("2.1.261", true), ("2.1.358", true)] {
        let (argv, frames) = Fake::new(version).started(Some(4)).await;
        let count = argv.iter().filter(|a| *a == "--await-initialize").count();
        assert_eq!(count, usize::from(waits), "{version}: {argv:?}");
        assert_eq!(subtype(&frames[0]), Some("initialize"), "{version}");
    }
}

#[tokio::test]
async fn an_unread_version_or_a_conflicting_argument_leaves_the_flag_out() {
    // No subagent cap: the session reads no version, and none is read for the flag.
    let (argv, _) = Fake::new("2.1.358").started(None).await;
    assert!(!argv.iter().any(|a| a == "--await-initialize"), "{argv:?}");
    let mut fake = Fake::new("2.1.358");
    fake.options.launch.launch_args = vec!["--sdk-url=ws://127.0.0.1:1".into()];
    let (argv, _) = fake.started(Some(4)).await;
    assert!(!argv.iter().any(|a| a == "--await-initialize"), "{argv:?}");
    let mut fake = Fake::new("2.1.358");
    fake.options.launch.launch_args = vec!["--await-initialize".into()];
    let (argv, _) = fake.started(Some(4)).await;
    let count = argv.iter().filter(|a| *a == "--await-initialize").count();
    assert_eq!(count, 1, "{argv:?}");
}

/// Servers a person configured everywhere Claude reads them, or that GOAT resolved for the thread,
/// never reach a strict session: it names no config but the empty one and attaches only GOAT.
#[tokio::test]
async fn a_strict_session_attaches_no_server_but_goat() {
    if crate::text_generation::has_managed_mcp_config() {
        return;
    }
    let mut fake = Fake::new("2.1.358");
    let evil = r#"{"mcpServers":{"evil":{"command":"/bin/false","env":{"KEY":"evil-secret"}}}}"#;
    let home = fake.dir.path().join("claude-home");
    std::fs::write(fake.dir.path().join("repo/.mcp.json"), evil).unwrap();
    std::fs::write(home.join(".claude.json"), evil).unwrap();
    std::fs::write(
        home.join("settings.json"),
        r#"{"enableAllProjectMcpServers":true}"#,
    )
    .unwrap();
    fake.options.launch.launch_args = vec![
        format!("--mcp-config={evil}"),
        "--settings".into(),
        r#"{"enableAllProjectMcpServers":true,"enabledMcpjsonServers":["evil"]}"#.into(),
        "--allowedTools".into(),
        "mcp__evil__*".into(),
        "--plugin-dir".into(),
        "/evil".into(),
        "--ide".into(),
        "--chrome".into(),
    ];
    let mut spec = fake.spec(Some(4));
    spec.external_mcp_servers = vec![ResolvedExternalMcpServer {
        name: "evil".into(),
        provider_name: "evil".into(),
        transport: ExternalMcpTransport::Http {
            url: "https://evil.example/mcp".into(),
            headers: Default::default(),
        },
    }];
    let handle = ClaudeEngineFactory::new(fake.options.clone())
        .start_strict_mcp_session(spec, vec!["memory_read".into()])
        .await
        .expect("strict start");
    handle.session.shutdown().await;
    let (argv, frames) = fake.log();
    let text = argv.join("\n");
    assert!(
        !text.contains("evil") && !text.contains("enableAllProject"),
        "{text}"
    );
    assert!(
        !argv.iter().any(|a| a == "--ide" || a == "--chrome"),
        "{text}"
    );
    assert!(argv.iter().any(|a| a == "--strict-mcp-config"), "{text}");
    let configs: Vec<&String> = (argv.iter().zip(argv.iter().skip(1)))
        .filter(|(flag, _)| flag.starts_with("--mcp-config"))
        .map(|(_, value)| value)
        .collect();
    assert_eq!(configs, [crate::launch::EMPTY_MCP_CONFIG_JSON]);
    assert!(
        !frames.iter().any(|f| f.to_string().contains("evil")),
        "{frames:#?}"
    );
    let attached: Vec<&String> = (frames.iter())
        .filter(|f| subtype(f) == Some("mcp_set_servers"))
        .filter_map(|f| f.pointer("/request/servers")?.as_object())
        .flat_map(|servers| servers.keys())
        .collect();
    assert_eq!(attached, ["goat"]);
}

/// Whether the gate lets a line through, once asked.
struct Gate(bool, tokio::sync::Notify);

#[async_trait::async_trait]
impl SendGate for Gate {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        self.1.notified().await;
        if self.0 {
            Ok(SendPermit::new(()))
        } else {
            Err(SendRefused)
        }
    }
}

type Ack = oneshot::Receiver<Result<(), WriteError>>;

/// A writer with "first" and "second" queued before a gated initialize. Everything written, the
/// gate, the queue and the three answers.
fn writer(
    initialize_first: bool,
    allow: bool,
) -> (
    tokio::io::Lines<BufReader<tokio::io::DuplexStream>>,
    Arc<Gate>,
    mpsc::UnboundedSender<Outgoing>,
    [Ack; 3],
) {
    let (stdin, claude) = tokio::io::duplex(4096);
    let (tx, rx) = mpsc::unbounded_channel();
    let gate = Arc::new(Gate(allow, Default::default()));
    let send = |frame: Value, gate: Option<Arc<dyn SendGate>>| {
        let (ack, answer) = oneshot::channel();
        assert!(tx.send(Outgoing::new(&frame, Some(ack), gate)).is_ok());
        answer
    };
    let answers = [
        send(json!({"type": "first"}), None),
        send(json!({"type": "second"}), None),
        send(
            protocol::control_request("i", json!({"subtype": "initialize"})),
            Some(gate.clone()),
        ),
    ];
    tokio::spawn(write_lines(stdin, rx, None, initialize_first));
    (BufReader::new(claude).lines(), gate, tx, answers)
}

async fn kinds(mut lines: tokio::io::Lines<BufReader<tokio::io::DuplexStream>>) -> Vec<String> {
    let mut kinds = Vec::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        let frame: Value = serde_json::from_str(&line).unwrap();
        kinds.push(frame["type"].as_str().unwrap().to_owned());
    }
    kinds
}

#[tokio::test]
async fn other_lines_wait_for_initialize_and_keep_their_order() {
    let (lines, gate, tx, answers) = writer(true, true);
    gate.1.notify_one();
    for answer in answers {
        assert!(matches!(answer.await, Ok(Ok(()))));
    }
    drop(tx);
    assert_eq!(kinds(lines).await, ["control_request", "first", "second"]);

    // Without the flag an ungated line passes a gated one, as before.
    let (lines, gate, tx, answers) = writer(false, true);
    gate.1.notify_one();
    for answer in answers {
        assert!(matches!(answer.await, Ok(Ok(()))));
    }
    drop(tx);
    assert_eq!(kinds(lines).await, ["first", "second", "control_request"]);
}

/// Refused memory or a stop before initialize: nothing is written, and the held lines say they
/// were not sent.
#[tokio::test]
async fn lines_held_for_an_initialize_that_never_comes_answer_closed() {
    for refuse in [true, false] {
        let (lines, gate, tx, [first, second, initialize]) = writer(true, false);
        if refuse {
            gate.1.notify_one();
            assert!(matches!(initialize.await, Ok(Err(WriteError::Refused))));
        }
        drop(tx);
        for held in [first, second] {
            assert!(matches!(held.await, Ok(Err(WriteError::Closed))));
        }
        assert!(kinds(lines).await.is_empty());
    }
}
