//! The probe against a scripted `cursor-agent`, in the shapes cursor-agent 2026.12.23 answers.
use super::*;
use goat2_contracts::{ProviderOptionDescriptor, ProviderOptionRole};
use goat2_engine_api::LaunchSpec;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const CURRENT: &str = "2026.12.23-045d656";
const SIGNED_IN: &str =
    r#"{"status":"authenticated","isAuthenticated":true,"userInfo":{"email":"dev@example.test"}}"#;

/// How the scripted CLI answers. Shell text, run with `$D` as the scratch folder.
struct Cli {
    version: &'static str,
    status_json: String,
    status_text: &'static str,
    acp: String,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            version: CURRENT,
            status_json: format!("echo '{SIGNED_IN}'"),
            status_text: "echo 'Logged in as text@example.test'",
            acp: serve_models(&catalog()),
        }
    }
}

/// An ACP server that answers `initialize` and lists `models`, with a stray line and a notification
/// before the answer.
fn serve_models(models: &Value) -> String {
    let result = json!({"jsonrpc": "2.0", "id": 2, "result": {"models": models}});
    acp_answering(&format!(
        "echo 'starting up'\n echo '{{\"jsonrpc\":\"2.0\",\"method\":\"cursor/notice\",\"params\":{{}}}}'\n echo '{result}'"
    ))
}

fn acp_answering(list: &str) -> String {
    format!(
        r#"echo $$ > "$D/pid"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$D/rpc"
  case "$line" in
    *'"initialize"'*) echo '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{}}}}}}' ;;
    *cursor/list_available_models*) {list} ;;
  esac
done"#
    )
}

fn select(id: &str, category: &str, current: &str, values: &[&str]) -> Value {
    let options: Vec<Value> = values
        .iter()
        .map(|value| json!({"value": value, "name": value.to_uppercase()}))
        .collect();
    json!({"id": id, "name": id, "category": category, "type": "select",
        "currentValue": current, "options": options})
}

fn catalog() -> Value {
    json!([
        {"value": "default", "name": "Auto", "configOptions": []},
        {"value": "gpt-5.6", "name": "GPT-5.6", "configOptions": [
            select("context", "model_config", "272k", &["272k", "1m"]),
            select("reasoning", "thought_level", "extra-high", &["low", "medium", "high", "extra-high"]),
            select("fast", "model_config", "false", &["false", "true"]),
        ]},
        {"value": "claude-opus-5-6", "name": "Opus 5.6", "configOptions": [
            select("thinking", "thought_level", "true", &["false", "true"]),
            select("effort", "thought_level", "high", &["low", "high", "xhigh", "max"]),
            select("unknown", "model_config", "a", &["a", "b"]),
        ]},
    ])
}

fn install(cli: &Cli) -> (tempfile::TempDir, ProviderTarget) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("cursor-agent");
    let script = format!(
        r#"#!/bin/sh
D='{dir}'
printf '%s\n' "$*" >> "$D/argv"
case "$*" in
  --version) echo '{version}' ;;
  'status --format json') {status_json} ;;
  status) {status_text} ;;
  --list-models) printf 'Available models\n\nlisted-model - Listed model (default)\n' ;;
  '--disable-auto-update acp')
{acp}
 ;;
  *) exit 64 ;;
esac
"#,
        dir = dir.path().display(),
        version = cli.version,
        status_json = cli.status_json,
        status_text = cli.status_text,
        acp = cli.acp,
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let target = ProviderTarget {
        instance_id: "cursor-test".into(),
        launch: Some(LaunchSpec {
            binary: Some(program),
            args: vec![],
            // Blank: whatever key this machine has stays out of the test.
            env: BTreeMap::from([
                ("CURSOR_API_KEY".to_owned(), String::new()),
                ("CURSOR_AUTH_TOKEN".to_owned(), String::new()),
            ]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    (dir, target)
}

fn lines(dir: &Path, file: &str) -> Vec<String> {
    std::fs::read_to_string(dir.join(file))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn slugs(result: &ProviderProbeResult) -> Vec<&str> {
    result.models.iter().map(|m| m.slug.as_str()).collect()
}

fn descriptors(result: &ProviderProbeResult, slug: &str) -> Vec<ProviderOptionDescriptor> {
    result
        .models
        .iter()
        .find(|model| model.slug == slug)
        .and_then(|model| model.capabilities.clone())
        .and_then(|capabilities| capabilities.option_descriptors)
        .unwrap_or_default()
}

fn choice_ids(descriptor: &ProviderOptionDescriptor) -> (&str, Vec<&str>, Option<&str>) {
    match descriptor {
        ProviderOptionDescriptor::Select {
            id,
            options,
            current_value,
            ..
        } => (
            id,
            options.iter().map(|o| o.id.as_str()).collect(),
            current_value.as_deref(),
        ),
        ProviderOptionDescriptor::Boolean { id, .. } => (id, vec![], None),
    }
}

#[tokio::test]
async fn the_parameterized_catalog_becomes_goat_option_descriptors() {
    let (dir, target) = install(&Cli::default());
    let result = probe(&target).await;
    assert_eq!(
        result.status,
        ServerProviderState::Ready,
        "{:?}",
        result.message
    );
    assert_eq!(slugs(&result), ["default", "gpt-5.6", "claude-opus-5-6"]);
    assert_eq!(result.models[0].is_default, Some(true));
    assert_eq!(result.models[1].name, "GPT-5.6");
    assert_eq!(result.models[1].is_default, None);

    let gpt = descriptors(&result, "gpt-5.6");
    assert_eq!(gpt.len(), 3);
    assert_eq!(
        choice_ids(&gpt[0]),
        ("contextWindow", vec!["272k", "1m"], Some("272k"))
    );
    assert_eq!(
        choice_ids(&gpt[1]),
        (
            "reasoning",
            vec!["low", "medium", "high", "xhigh"],
            Some("xhigh")
        )
    );
    assert!(matches!(
        &gpt[1],
        ProviderOptionDescriptor::Select {
            role: Some(ProviderOptionRole::Reasoning),
            ..
        }
    ));
    assert!(matches!(
        &gpt[2],
        ProviderOptionDescriptor::Boolean { id, current_value: Some(false), .. } if id == "fastMode"
    ));

    let opus = descriptors(&result, "claude-opus-5-6");
    assert_eq!(opus.len(), 2, "an unknown option is left out: {opus:?}");
    assert!(matches!(
        &opus[0],
        ProviderOptionDescriptor::Boolean { id, current_value: Some(true), .. } if id == "thinking"
    ));
    assert_eq!(
        choice_ids(&opus[1]),
        (
            "reasoning",
            vec!["low", "high", "xhigh", "max"],
            Some("high")
        )
    );

    // Two requests, no session, no sign-in, and no second model listing.
    let rpc: Vec<Value> = lines(dir.path(), "rpc")
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let methods: Vec<&str> = rpc.iter().filter_map(|m| m["method"].as_str()).collect();
    assert_eq!(methods, ["initialize", "cursor/list_available_models"]);
    assert_eq!(
        rpc[0]["params"]["clientCapabilities"]["_meta"]["parameterizedModelPicker"],
        json!(true)
    );
    assert!(!lines(dir.path(), "argv").contains(&"--list-models".to_owned()));
    // The server does not end when its stdin closes: the probe ends it.
    let pid: u32 = lines(dir.path(), "pid")[0].parse().unwrap();
    assert!(!goat2_engine_sdk::process::process_exists(pid));
}

#[tokio::test]
async fn a_cli_without_the_catalog_falls_back_to_list_models() {
    let unsupported = acp_answering(
        r#"echo '{"jsonrpc":"2.0","id":2,"error":{"code":-32601,"message":"Method not found"}}'"#,
    );
    let empty = serve_models(&json!([]));
    // Nothing to choose anywhere: the text listing says as much and marks the default.
    let plain = serve_models(&json!([{"value": "only", "name": "Only", "configOptions": []}]));
    for acp in [unsupported, empty, plain, "exit 1".to_owned()] {
        let (dir, target) = install(&Cli {
            acp,
            ..Cli::default()
        });
        let result = probe(&target).await;
        assert_eq!(result.status, ServerProviderState::Ready);
        assert_eq!(slugs(&result), ["listed-model"]);
        assert_eq!(result.models[0].is_default, Some(true));
        assert!(
            lines(dir.path(), "argv").contains(&"--disable-auto-update acp".to_owned()),
            "the catalog was asked for first"
        );
    }
}

/// A rejected or unconfirmed sign-in is never handed to another command.
#[tokio::test]
async fn models_are_only_asked_for_after_a_confirmed_sign_in() {
    for (json, text, expected, commands) in [
        (
            r#"echo '{"status":"unauthenticated","isAuthenticated":false}'"#,
            "exit 1",
            ServerProviderAuthStatus::Unauthenticated,
            vec!["--version", "status --format json"],
        ),
        (
            r#"echo '{"status":"error","message":"Status check error: offline"}'"#,
            "exit 1",
            ServerProviderAuthStatus::Unknown,
            vec!["--version", "status --format json"],
        ),
        (
            "exit 1",
            "echo 'connection failed'",
            ServerProviderAuthStatus::Unknown,
            vec!["--version", "status --format json", "status"],
        ),
    ] {
        let (dir, target) = install(&Cli {
            status_json: json.into(),
            status_text: text,
            ..Cli::default()
        });
        let result = probe(&target).await;
        assert_eq!(result.auth.status, expected);
        assert_eq!(lines(dir.path(), "argv"), commands);
        assert!(result.models.is_empty());
        if expected == ServerProviderAuthStatus::Unknown {
            assert_eq!(result.status, ServerProviderState::Warning);
            assert_eq!(
                result.message.as_deref(),
                Some("Cursor sign-in state is unknown.")
            );
        }
    }
    // Signed in: status is over before discovery starts.
    let (dir, target) = install(&Cli::default());
    probe(&target).await;
    assert_eq!(
        lines(dir.path(), "argv"),
        [
            "--version",
            "status --format json",
            "--disable-auto-update acp"
        ]
    );
}

#[tokio::test]
async fn structured_status_wins_and_older_text_still_works() {
    let (dir, target) = install(&Cli::default());
    let result = probe(&target).await;
    assert_eq!(result.auth.email.as_deref(), Some("dev@example.test"));
    assert!(!lines(dir.path(), "argv").contains(&"status".to_owned()));

    // A CLI without `--format` refuses the option: the plain command answers.
    let (_dir, target) = install(&Cli {
        status_json: "echo \"error: unknown option '--format'\" >&2; exit 1".into(),
        ..Cli::default()
    });
    let result = probe(&target).await;
    assert_eq!(result.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(result.auth.email.as_deref(), Some("text@example.test"));

    let (dir, target) = install(&Cli {
        status_json: r#"echo '{"status":"unauthenticated","isAuthenticated":false,"message":"Not logged in"}'"#.into(),
        acp: acp_answering(
            r#"echo '{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}}'"#,
        ),
        ..Cli::default()
    });
    let result = probe(&target).await;
    assert_eq!(result.status, ServerProviderState::Error);
    assert_eq!(
        result.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    assert_eq!(result.message.as_deref(), Some(SIGN_IN_MESSAGE));
    assert!(!lines(dir.path(), "argv").contains(&"--list-models".to_owned()));
}

#[tokio::test]
async fn an_old_cli_works_with_a_warning_that_says_how_to_upgrade() {
    for (version, warned) in [
        ("2026.09.18-aaa111", true),
        ("2026.10.20-aaa111", true),
        ("2026.10.21-aaa111", false),
        (CURRENT, false),
        // A dotted version that is no calendar date says nothing about its age.
        ("Cursor Agent 1.2.3", false),
    ] {
        let (_dir, target) = install(&Cli {
            version,
            ..Cli::default()
        });
        let result = probe(&target).await;
        assert_eq!(result.models.len(), 3, "{version}: models stay usable");
        assert_eq!(result.auth.status, ServerProviderAuthStatus::Authenticated);
        if warned {
            assert_eq!(result.status, ServerProviderState::Warning, "{version}");
            let message = result.message.unwrap();
            assert!(message.contains("2026.10.21"), "{message}");
            assert!(message.contains(crate::INSTALL_DOCS_URL), "{message}");
        } else {
            assert_eq!(result.status, ServerProviderState::Ready, "{version}");
            assert_eq!(result.message, None);
        }
    }
}

/// Usage and models are read at the same time: each side waits (bounded) until the other has
/// started. The plan name of the usage answer reaches the provider row.
#[tokio::test]
async fn usage_is_read_next_to_model_discovery_and_names_the_plan() {
    use goat2_engine_api::{EngineFactory, ProbeOptions, ProbeUsageUpdate};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let wait = r#"n=0; while [ ! -e "$D/usage-up" ] && [ $n -lt 80 ]; do sleep 0.05; n=$((n+1)); done; [ -e "$D/usage-up" ] || exit 1"#;
    let (dir, mut target) = install(&Cli {
        acp: format!(": > \"$D/acp-up\"\n{wait}\n{}", serve_models(&catalog())),
        ..Cli::default()
    });
    let scratch = dir.path().to_path_buf();
    let server = tokio::spawn(async move {
        for body in [
            json!({"accessToken": "access"}),
            json!({"planUsage": {"totalPercentUsed": 5}, "planInfo": {"planName": " Pro+ "}}),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            std::fs::write(scratch.join("usage-up"), "").unwrap();
            let mut request = [0; 8192];
            let _ = stream.read(&mut request).await.unwrap();
            // A probe that reads usage first never starts discovery, and times this answer out.
            let started = async {
                let mut poll = tokio::time::interval(Duration::from_millis(20));
                while !scratch.join("acp-up").exists() {
                    poll.tick().await;
                }
            };
            tokio::time::timeout(Duration::from_secs(10), started)
                .await
                .expect("discovery started");
            let body = body.to_string();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream
                .write_all(format!("{head}{body}").as_bytes())
                .await
                .unwrap();
        }
    });
    let env = &mut target.launch.as_mut().unwrap().env;
    env.insert("CURSOR_API_KEY".into(), "test-key".into());
    env.insert("CURSOR_BACKEND_URL".into(), endpoint);
    let outcome = crate::factory::CursorFactory::new(None)
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .unwrap();
    assert!(matches!(outcome.usage, ProbeUsageUpdate::Snapshot(_)));
    assert_eq!(outcome.probe.auth.plan_tier.as_deref(), Some("Pro+"));
    assert_eq!(
        slugs(&outcome.probe),
        ["default", "gpt-5.6", "claude-opus-5-6"]
    );
    server.await.unwrap();
}
