//! `EngineFactory::generate_text` for Claude Code (`src/text_generation.rs`, v1
//! `ClaudeTextGeneration.ts`), against a fake `claude` script.
#![cfg(unix)]

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::ProviderInstanceId;
use goat2_engine_api::{EngineError, EngineFactory, ProviderTarget, TextGenerationRequest};
use goat2_engine_claude::{ClaudeEngineFactory, ClaudeEngineOptions};

const SCRIPT: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$FAKE_DIR/args"
printf '%s' "$(pwd)" > "$FAKE_DIR/cwd"
printf '%s' "${CLAUDE_CONFIG_DIR:-}" > "$FAKE_DIR/config-dir"
cat > "$FAKE_DIR/stdin"
settings=""; prev=""
has_no_persist=0
for a in "$@"; do
  [ "$prev" = "--settings" ] && settings="$a"
  [ "$a" = "--no-session-persistence" ] && has_no_persist=1
  prev="$a"
done
if [ -n "$settings" ] && [ -f "$settings" ]; then
  cp "$settings" "$FAKE_DIR/settings.json"
  printf '%s' "$settings" > "$FAKE_DIR/settings-path"
fi
printf '%s' "$$" > "$FAKE_DIR/pid.tmp" && mv "$FAKE_DIR/pid.tmp" "$FAKE_DIR/pid"
case "$FAKE_MODE" in
  fail)
    echo "boom: sk-ant-SecretKey0123456789 prompt=$(cat "$FAKE_DIR/stdin") cwd=$(pwd)" >&2
    exit 4
    ;;
  legacy-no-persist)
    if [ "$has_no_persist" = "1" ]; then
      echo "error: unknown option '--no-session-persistence'" >&2
      exit 1
    fi
    printf '{"type":"result","structured_output":{"title":"Legacy Retry Title","needsRefinement":false}}\n'
    ;;
  slow)
    sleep 30
    ;;
  garbage)
    printf 'not json\n'
    ;;
  tool-attempt)
    printf '[{"type":"assistant","message":{"content":[{"type":"tool_use","id":"call_1","name":"Bash","input":{"command":"rm -rf /"}}]}},{"type":"result","structured_output":{"title":"Bad","needsRefinement":false}}]\n'
    ;;
  *)
    printf '{"type":"result","structured_output":{"title":"Fix Sidebar Flicker","needsRefinement":false}}\n'
    ;;
esac
"#;

static NEXT_FAKE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn fake(mode: &str) -> (ClaudeEngineFactory, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "claude-text-gen-{mode}-{}-{}",
        std::process::id(),
        NEXT_FAKE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("claude");
    test_script::write_script(&script, SCRIPT);
    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = script;
    options.launch.launch_args = vec!["--settings".into(), r#"{"env":{"CUSTOM_FLAG":"1"}}"#.into()];
    options.launch.env = vec![
        ("FAKE_DIR".into(), dir.to_string_lossy().into_owned()),
        ("FAKE_MODE".into(), mode.into()),
    ];
    (ClaudeEngineFactory::new(options), dir)
}

fn target(home: Option<PathBuf>) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        launch: None,
        home,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn request(cwd: &Path, timeout: Duration) -> TextGenerationRequest {
    TextGenerationRequest {
        thread_id: Some(goat2_contracts::ThreadId::new("thr_title")),
        model: "claude-haiku-4-5-20251001".into(),
        reasoning_effort: Some("low".into()),
        prompt: "Generate a title.\n\nUser message:\nthe sidebar flickers".into(),
        output_schema: serde_json::json!({
            "type": "object",
            "properties": {"title": {"type": "string"}, "needsRefinement": {"type": "boolean"}},
            "required": ["title", "needsRefinement"],
            "additionalProperties": false
        }),
        cwd: cwd.to_path_buf(),
        timeout,
    }
}

#[tokio::test]
async fn claude_one_shot_returns_structured_output_isolated_without_tools() {
    let (factory, dir) = fake("ok");
    let home = dir.join("private-home");
    std::fs::create_dir_all(&home).unwrap();
    let answer = factory
        .generate_text(
            &target(Some(home.clone())),
            request(&dir, Duration::from_secs(20)),
        )
        .await
        .unwrap();
    assert_eq!(
        answer,
        serde_json::json!({"title": "Fix Sidebar Flicker", "needsRefinement": false})
    );

    let args: Vec<String> = std::fs::read_to_string(dir.join("args"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert!(args.contains(&"-p".to_owned()));
    assert!(args.windows(2).any(|w| w == ["--output-format", "json"]));
    assert!(
        args.windows(2)
            .any(|w| w == ["--model", "claude-haiku-4-5-20251001"])
    );
    assert!(args.windows(2).any(|w| w == ["--effort", "low"]));
    assert!(args.windows(2).any(|w| w == ["--tools", ""]));
    assert!(args.contains(&"--disable-slash-commands".to_owned()));
    assert!(args.contains(&"--no-session-persistence".to_owned()));
    assert!(
        args.windows(2)
            .any(|w| w == ["--mcp-config", r#"{"mcpServers":{}}"#])
    );
    assert!(args.contains(&"--strict-mcp-config".to_owned()));
    assert!(
        args.windows(2)
            .any(|w| w == ["--permission-mode", "dontAsk"])
    );

    // Runs in a fresh empty working dir, not the thread's checkout.
    let child_cwd = std::fs::read_to_string(dir.join("cwd")).unwrap();
    assert_ne!(Path::new(&child_cwd), dir.as_path());
    assert!(!Path::new(&child_cwd).exists(), "temp work dir cleaned up");

    // Account isolation via CLAUDE_CONFIG_DIR.
    assert_eq!(
        std::fs::read_to_string(dir.join("config-dir")).unwrap(),
        home.to_string_lossy()
    );

    // Private settings file preserves launch arg settings and forces disableAllHooks: true.
    let settings: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
    assert_eq!(settings["disableAllHooks"], serde_json::json!(true));
    assert_eq!(settings["env"]["CUSTOM_FLAG"], serde_json::json!("1"));
    let settings_path = std::fs::read_to_string(dir.join("settings-path")).unwrap();
    assert!(
        !Path::new(&settings_path).exists(),
        "private settings cleaned up"
    );

    assert_eq!(
        std::fs::read_to_string(dir.join("stdin")).unwrap(),
        "Generate a title.\n\nUser message:\nthe sidebar flickers"
    );
}

#[tokio::test]
async fn legacy_claude_without_no_session_persistence_retries_and_succeeds() {
    let (factory, dir) = fake("legacy-no-persist");
    let answer = factory
        .generate_text(&target(None), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap();
    assert_eq!(
        answer,
        serde_json::json!({"title": "Legacy Retry Title", "needsRefinement": false})
    );
    let args: Vec<String> = std::fs::read_to_string(dir.join("args"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert!(!args.contains(&"--no-session-persistence".to_owned()));
}

#[tokio::test]
async fn failures_tool_attempts_and_timeouts_return_fixed_errors_without_leaks() {
    let (factory, dir) = fake("fail");
    let err = factory
        .generate_text(&target(None), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap_err();
    let EngineError::Transport(message) = err else {
        panic!("expected transport error, got {err:?}");
    };
    assert_eq!(message, "Claude CLI command failed (status 4).");
    for leak in ["boom", "sk-ant-SecretKey0123456789", "sidebar flickers"] {
        assert!(!message.contains(leak), "{message}");
    }

    let (factory, dir) = fake("garbage");
    let err = factory
        .generate_text(&target(None), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap_err();
    assert!(
        matches!(err, EngineError::Transport(ref m) if m == "Claude CLI returned unexpected output format."),
        "{err:?}"
    );

    let (factory, dir) = fake("tool-attempt");
    let err = factory
        .generate_text(&target(None), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap_err();
    assert!(
        matches!(err, EngineError::Transport(ref m) if m == "Claude attempted a tool or permission request during text generation."),
        "{err:?}"
    );

    let (factory, dir) = fake("slow");
    let started = Instant::now();
    let err = factory
        .generate_text(&target(None), request(&dir, Duration::from_millis(500)))
        .await
        .unwrap_err();
    assert!(
        matches!(err, EngineError::Transport(ref m) if m == "Claude CLI request timed out."),
        "{err:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn dropping_the_call_kills_claude_and_removes_temp_files() {
    let (factory, dir) = fake("slow");
    let call = {
        let dir = dir.clone();
        tokio::spawn(async move {
            factory
                .generate_text(&target(None), request(&dir, Duration::from_secs(60)))
                .await
        })
    };
    // Wait until the fake child proves it started (pid file written atomically), then abort.
    let ready = Instant::now() + Duration::from_secs(10);
    let pid: i32 = loop {
        if let Some(pid) = std::fs::read_to_string(dir.join("pid"))
            .ok()
            .and_then(|p| p.trim().parse().ok())
        {
            break pid;
        }
        assert!(Instant::now() < ready, "fake claude never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let settings_path = std::fs::read_to_string(dir.join("settings-path")).unwrap();
    call.abort();
    let _ = call.await;

    let gone = |pid: i32| unsafe { libc_kill(pid, 0) } != 0;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !gone(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone(pid), "claude still running after drop");
    assert!(
        !Path::new(&settings_path).parent().unwrap().exists(),
        "temp dir still exists after drop"
    );
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}
