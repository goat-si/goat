#![cfg(unix)]

mod support;
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::path::Path;

use goat2_contracts::{RuntimeMode, ServerProviderState};
use goat2_engine_api::EngineFactory;
use goat2_engine_api::macos_asks::test_support::ask_about;
use goat2_engine_claude::{ClaudeEngineFactory, ClaudeEngineOptions};
use support::Run;

fn fixture() -> (tempfile::TempDir, Run) {
    let dir = tempfile::tempdir().unwrap();
    let run = Run {
        dir: dir.path().to_owned(),
        script: support::fixture("wire/gate_open_only.ndjson"),
        log: dir.path().join("fake.log"),
    };
    (dir, run)
}

fn candidates(root: &Path, first: &str, second: &str) -> ClaudeEngineOptions {
    let mut options = ClaudeEngineOptions::default();
    for (folder, script) in [("first", first), ("second", second)] {
        let dir = root.join(folder);
        std::fs::create_dir(&dir).unwrap();
        test_script::write_script(&dir.join("claude"), script);
    }
    options.launch.env = vec![
        (
            "PATH".into(),
            format!("{0}/first:{0}/second", root.display()),
        ),
        ("HOME".into(), root.display().to_string()),
        ("MARK".into(), root.join("mark").display().to_string()),
    ];
    options
}

const BROKEN: &str = r#"#!/bin/sh
[ "$1" = --version ] || echo leaked >> "$MARK"
echo 'private contents' >&2
echo 'env: node: No such file or directory' >&2
exit 127
"#;
const WORKS: &str = r#"#!/bin/sh
case "$1 $2" in
  "--version ") echo '2.1.332 (Claude Code)' ;;
  "auth status") echo '{"loggedIn":true}' ;;
  "auth logout") echo logout >> "$MARK" ;;
  "--output-format stream-json")
    read -r frame
    echo '{"type":"control_response","response":{"subtype":"success","request_id":"probe_init","response":{}}}' ;;
  *) echo unexpected >> "$MARK"; exit 1 ;;
esac
"#;

#[tokio::test]
async fn cli_path_pins_version_winner_for_status_and_logout() {
    let (_dir, run) = fixture();
    let mut options = candidates(&run.dir, BROKEN, WORKS);
    let asks = run.dir.join("asks/claude");
    std::fs::create_dir(asks.parent().unwrap()).unwrap();
    test_script::write_script(&asks, "#!/bin/sh\necho started >> \"$MARK\"\nexit 1\n");
    options.launch.env[0].1 = format!("{0}/first:{0}/asks:{0}/second", run.dir.display());
    let _asks = ask_about(&asks);
    let workspace =
        goat2_engine_claude::probe::probe_workspace(&options.launch, run.dir.to_str().unwrap())
            .await;
    assert!(!workspace.slash_commands_pending);
    let factory = ClaudeEngineFactory::new(options);
    let probe = factory.probe().await.unwrap();
    assert_eq!(probe.status, ServerProviderState::Ready);
    assert_eq!(
        probe.binary_path,
        Some(run.dir.join("second/claude").display().to_string())
    );
    assert!(!run.dir.join("mark").exists(), "nobody asked for a check");
    let spec = run.spec("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None);
    factory
        .auth_logout(spec.instance.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(run.dir.join("mark")).unwrap(),
        "started\nlogout\n",
        "a person asked for this one"
    );
}

#[tokio::test]
async fn cli_path_explicit_pin_only_reports_the_safe_cause() {
    let root = tempfile::tempdir().unwrap();
    let mut options = candidates(root.path(), BROKEN, WORKS);
    options.launch.binary = root.path().join("first/claude");
    let probe = ClaudeEngineFactory::new(options).probe().await.unwrap();
    assert_eq!(probe.status, ServerProviderState::Error);
    let message = probe.message.unwrap();
    assert!(message.contains("env: node: No such file or directory"));
    assert!(!message.contains("private contents"));
}

#[tokio::test]
async fn cli_path_session_skips_missing_interpreter() {
    let (_dir, run) = fixture();
    let mut options = candidates(
        &run.dir,
        "#!/missing/claude-interpreter\n",
        "#!/bin/sh\nexec \"$FAKE\" \"$@\"\n",
    );
    options.launch.env.extend([
        (
            "FAKE".into(),
            env!("CARGO_BIN_EXE_goat2-fake-claude").into(),
        ),
        (
            "GOAT2_FAKE_CLAUDE_SCRIPT".into(),
            run.script.display().to_string(),
        ),
        (
            "GOAT2_FAKE_CLAUDE_LOG".into(),
            run.log.display().to_string(),
        ),
    ]);
    let spec = run.spec("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None);
    let handle = ClaudeEngineFactory::new(options).start(spec).await.unwrap();
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn cli_path_never_replays_initialize_after_consumption() {
    let (_dir, run) = fixture();
    let options = candidates(
        &run.dir,
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo 2.1.332; exit; fi
read -r frame
case "$frame" in *initialize*) echo consumed >> "$MARK";; esac
echo 'env: node: No such file or directory' >&2
echo "$frame" >&2
exit 1
"#,
        "#!/bin/sh\necho replayed >> \"$MARK\"\nexit 1\n",
    );
    let spec = run.spec("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None);
    let error = ClaudeEngineFactory::new(options)
        .start(spec)
        .await
        .err()
        .unwrap()
        .to_string();
    assert_eq!(
        std::fs::read_to_string(run.dir.join("mark")).unwrap(),
        "consumed\n"
    );
    assert!(error.contains("env: node: No such file or directory"));
    assert!(!error.contains("GOAT bot brief"));
}

#[tokio::test]
async fn cli_path_one_shot_only_sends_prompt_to_verified_candidate() {
    let (_dir, run) = fixture();
    let options = candidates(
        &run.dir,
        BROKEN,
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo 2.1.332; exit; fi
read -r prompt
[ "$prompt" = private ] && echo consumed >> "$MARK"
echo '{"type":"result","structured_output":{"value":1}}'
"#,
    );
    let spec = run.spec("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None);
    let output = ClaudeEngineFactory::new(options)
        .generate_text(
            spec.instance.as_ref().unwrap(),
            goat2_engine_api::TextGenerationRequest {
                thread_id: None,
                model: "claude-sonnet-5-5".into(),
                reasoning_effort: None,
                prompt: "private".into(),
                output_schema: serde_json::json!({"type":"object"}),
                cwd: run.dir.clone(),
                timeout: std::time::Duration::from_secs(30),
            },
        )
        .await
        .unwrap();
    assert_eq!(output["value"], 1);
    assert_eq!(
        std::fs::read_to_string(run.dir.join("mark")).unwrap(),
        "consumed\n"
    );
}

#[test]
fn cli_path_terminal_handoff_uses_the_verified_program() {
    let (_dir, run) = fixture();
    let options = candidates(&run.dir, BROKEN, WORKS);
    let spec = run.spec(
        "claude-sonnet-5-5",
        RuntimeMode::ApprovalRequired,
        Some("session"),
    );
    let launch = ClaudeEngineFactory::new(options)
        .terminal_resume(
            spec.instance.as_ref().unwrap(),
            spec.resume.as_ref().unwrap(),
            &spec.engine,
        )
        .unwrap();
    assert_eq!(launch.program, run.dir.join("second/claude"));
}

#[tokio::test]
async fn cli_path_signed_out_is_final_even_when_another_cli_would_succeed() {
    let (_dir, run) = fixture();
    let options = candidates(
        &run.dir,
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo 2.1.332; exit; fi
echo '{"loggedIn":false}'
exit 1
"#,
        "#!/bin/sh\necho switched >> \"$MARK\"\necho 2.1.333\n",
    );
    let probe = ClaudeEngineFactory::new(options).probe().await.unwrap();
    assert_eq!(
        probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Unauthenticated
    );
    assert!(!run.dir.join("mark").exists());
}
