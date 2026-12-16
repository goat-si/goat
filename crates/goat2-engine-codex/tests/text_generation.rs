//! `EngineFactory::generate_text` for Codex (src/text_generation.rs, v1 CodexTextGeneration.ts
//! `runCodexJson`), against a fake `codex` script that records what it was given.
#![cfg(unix)]

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::ProviderInstanceId;
use goat2_engine_api::{EngineError, EngineFactory, ProviderTarget, TextGenerationRequest};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};

const SCRIPT: &str = r#"#!/bin/sh
for a in "$@"; do
  if [ "$a" = "list" ]; then
    printf '[{"name":"github","enabled":true},{"name":"my.server","enabled":true},{"name":"off","enabled":false}]'
    exit 0
  fi
done
printf '%s\n' "$@" > "$FAKE_DIR/args"
cat > "$FAKE_DIR/stdin"
out=""; schema=""; prev=""
for a in "$@"; do
  [ "$prev" = "--output-last-message" ] && out="$a"
  [ "$prev" = "--output-schema" ] && schema="$a"
  prev="$a"
done
cp "$schema" "$FAKE_DIR/schema"
printf '%s' "$out" > "$FAKE_DIR/out-path"
printf '%s' "$$" > "$FAKE_DIR/pid.tmp" && mv "$FAKE_DIR/pid.tmp" "$FAKE_DIR/pid"
case "$FAKE_MODE" in
  fail) echo "boom: unknown model, key sk-test-StderrSecret0123456789, prompt: $(cat "$FAKE_DIR/stdin") in $(pwd)" >&2; exit 3 ;;
  slow) sleep 30 ;;
  garbage) printf 'not json' > "$out" ;;
  *) printf '{"title":"Fix Sidebar Flicker","needsRefinement":false}' > "$out" ;;
esac
"#;

/// Each fake gets its own folder: tests run in parallel and two of them use the same mode.
static NEXT_FAKE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn fake(mode: &str) -> (CodexEngineFactory, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "text-gen-{mode}-{}-{}",
        std::process::id(),
        NEXT_FAKE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("codex");
    test_script::write_script(&script, SCRIPT);
    let options = CodexEngineOptions {
        program: script,
        extra_args: [
            "--config",
            "model_provider=\"x\"",
            "--enable",
            "plugins",
            "--listen",
            "stdio://",
        ]
        .map(OsString::from)
        .to_vec(),
        env_set: vec![
            ("FAKE_DIR".into(), dir.clone().into()),
            ("FAKE_MODE".into(), mode.into()),
        ],
        ..CodexEngineOptions::default()
    };
    (CodexEngineFactory::new(options), dir)
}

fn target() -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn request(dir: &Path, timeout: Duration) -> TextGenerationRequest {
    TextGenerationRequest {
        thread_id: Some(goat2_contracts::ThreadId::new("thr_title")),
        model: "gpt-5.4-mini".into(),
        reasoning_effort: None,
        prompt: "Generate a title.\n\nUser message:\nthe sidebar flickers".into(),
        output_schema: serde_json::json!({
            "type": "object",
            "properties": {"title": {"type": "string"}, "needsRefinement": {"type": "boolean"}},
            "required": ["title", "needsRefinement"],
            "additionalProperties": false
        }),
        cwd: dir.to_path_buf(),
        timeout,
    }
}

#[tokio::test]
async fn codex_exec_answers_with_the_structured_output_and_runs_without_the_persons_tools() {
    let (factory, dir) = fake("ok");
    let answer = factory
        .generate_text(&target(), request(&dir, Duration::from_secs(20)))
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
    let out_path = std::fs::read_to_string(dir.join("out-path")).unwrap();
    let schema_path = args[args.iter().position(|a| a == "--output-schema").unwrap() + 1].clone();
    let expected: Vec<String> = [
        "exec",
        "--config",
        r#"mcp_servers={"github"={enabled=false},"my.server"={enabled=false}}"#,
        // The person's config flag stays; their plugins enable and app-server flags do not.
        "--config",
        "model_provider=\"x\"",
        "--config",
        "features.connectors=false",
        "--config",
        "features.plugins=false",
        "--config",
        "features.apps=false",
        "--config",
        "mcp_servers.github.enabled=false",
        "--ephemeral",
        "--skip-git-repo-check",
        "-s",
        "read-only",
        "--model",
        "gpt-5.4-mini",
        "--config",
        "model_reasoning_effort=\"low\"",
        "--config",
        "features.codex_hooks=false",
        "--config",
        "features.hooks=false",
        "--output-schema",
        &schema_path,
        "--output-last-message",
        &out_path,
        "-",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(args, expected);
    assert_eq!(
        std::fs::read_to_string(dir.join("stdin")).unwrap(),
        "Generate a title.\n\nUser message:\nthe sidebar flickers"
    );
    let schema: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("schema")).unwrap()).unwrap();
    assert_eq!(
        schema["required"],
        serde_json::json!(["title", "needsRefinement"])
    );
    // The schema and answer files are gone after the call.
    assert!(!Path::new(&out_path).exists());
    assert!(!Path::new(&schema_path).parent().unwrap().exists());
}

#[tokio::test]
async fn a_failed_exec_keeps_codexs_stderr_out_of_the_error_and_in_the_diagnostics_log() {
    // Owner rule for the Codex driver: stderr can echo the prompt, a key or the folder, so the
    // error is fixed text naming a diagnostic, and only the scrubbed text goes to the sink.
    let (mut factory, dir) = fake("fail");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let keep = std::sync::Arc::clone(&seen);
    factory.options.diagnostics = Some(std::sync::Arc::new(move |d| {
        keep.lock().unwrap().push(d);
        true
    }));
    let err = factory
        .generate_text(&target(), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap_err();
    let EngineError::Transport(message) = err else {
        panic!("{err:?}")
    };
    assert!(
        message.starts_with("Codex CLI command failed (status 3); details: diag "),
        "{message}"
    );
    for leak in [
        "boom",
        "sk-test-StderrSecret0123456789",
        "the sidebar flickers",
        dir.to_str().unwrap(),
    ] {
        assert!(!message.contains(leak), "{message}");
    }
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].what, "text_generation");
        // Filed with the title's thread.
        assert_eq!(seen[0].thread_id, "thr_title");
        assert!(
            seen[0].text.contains("boom: unknown model"),
            "{}",
            seen[0].text
        );
        assert!(
            !seen[0].text.contains("sk-test-StderrSecret0123456789"),
            "{}",
            seen[0].text
        );
    }

    // Text not tied to a thread files under the provider instance.
    let mut unthreaded = request(&dir, Duration::from_secs(20));
    unthreaded.thread_id = None;
    let _ = factory
        .generate_text(&target(), unthreaded)
        .await
        .unwrap_err();
    assert_eq!(seen.lock().unwrap()[1].thread_id, "codex");

    // Without a diagnostics log the error is the fixed text alone.
    let (factory, dir) = fake("fail");
    let err = factory
        .generate_text(&target(), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap_err();
    assert!(
        matches!(err, EngineError::Transport(ref m) if m == "Codex CLI command failed (status 3)"),
        "{err:?}"
    );
}

#[tokio::test]
async fn invalid_output_and_the_deadline_give_v1s_messages() {
    let (factory, dir) = fake("garbage");
    let err = factory
        .generate_text(&target(), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap_err();
    assert!(
        matches!(err, EngineError::Transport(ref m) if m == "Codex returned invalid structured output."),
        "{err:?}"
    );

    let (factory, dir) = fake("slow");
    let started = Instant::now();
    let err = factory
        .generate_text(&target(), request(&dir, Duration::from_millis(500)))
        .await
        .unwrap_err();
    assert!(
        matches!(err, EngineError::Transport(ref m) if m == "Codex CLI request timed out."),
        "{err:?}"
    );
    // The deadline (a timer) ends the call however slowly the fake starts; the temp folder and
    // process cleanup on that path is the drop below (the deadline drops the same future).
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the deadline ends the call"
    );
}

#[tokio::test]
async fn dropping_the_call_kills_codex_and_removes_its_files() {
    let (factory, dir) = fake("slow");
    let call = {
        let dir = dir.clone();
        tokio::spawn(async move {
            factory
                .generate_text(&target(), request(&dir, Duration::from_secs(60)))
                .await
        })
    };
    // Wait until the fake codex is running (it writes its pid last, then sleeps), so the drop
    // below is measured against a live process, not against shell startup under load.
    let ready = Instant::now() + Duration::from_secs(10);
    let pid: i32 = loop {
        if let Some(pid) = std::fs::read_to_string(dir.join("pid"))
            .ok()
            .and_then(|p| p.trim().parse().ok())
        {
            break pid;
        }
        assert!(
            Instant::now() < ready,
            "the fake codex never started; its folder holds {:?}",
            std::fs::read_dir(&dir).map(|d| d
                .filter_map(|e| e.ok())
                .map(|e| e.file_name())
                .collect::<Vec<_>>())
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let out_path = std::fs::read_to_string(dir.join("out-path")).unwrap();
    // The caller gives up (a superseded title, a host shutdown): the future is dropped.
    call.abort();
    let _ = call.await;
    let gone = |pid: i32| unsafe { libc_kill(pid, 0) } != 0;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !gone(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        gone(pid),
        "codex exec still running after the call was dropped"
    );
    assert!(!Path::new(&out_path).parent().unwrap().exists());
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

fn path_pair(first: &str, second: &str) -> (CodexEngineFactory, PathBuf) {
    let (_, dir) = fake("path-pair");
    let a = dir.join("first");
    let b = dir.join("second");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    test_script::write_script(&a.join("codex"), first);
    test_script::write_script(&b.join("codex"), second);
    let path = std::env::join_paths([a, b]).unwrap();
    let options = CodexEngineOptions {
        program: "codex".into(),
        env_set: vec![
            ("PATH".into(), path),
            ("FAKE_DIR".into(), dir.clone().into()),
        ],
        ..CodexEngineOptions::default()
    };
    (CodexEngineFactory::new(options), dir)
}

#[tokio::test]
async fn broken_shim_falls_back_before_prompt_and_disables_fallback_mcp() {
    let (factory, dir) = path_pair(
        r##"#!/bin/sh
echo first >> "$FAKE_DIR/first-calls"
echo "Error: Missing optional dependency @openai/codex-darwin-arm64" >&2
exit 1
"##,
        r##"#!/bin/sh
echo call >> "$FAKE_DIR/second-calls"
for arg in "$@"; do
  if [ "$arg" = list ]; then printf '[{"name":"fallback-server","enabled":true}]'; exit 0; fi
done
printf '%s\n' "$@" > "$FAKE_DIR/fallback-args"
/bin/cat > "$FAKE_DIR/fallback-prompt"
prev=""
for arg in "$@"; do
  if [ "$prev" = --output-last-message ]; then printf '{"title":"ok","needsRefinement":false}' > "$arg"; fi
  prev="$arg"
done
"##,
    );
    let answer = factory
        .generate_text(&target(), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap();
    assert_eq!(answer["title"], "ok");
    assert_eq!(
        std::fs::read_to_string(dir.join("first-calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("second-calls"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let args = std::fs::read_to_string(dir.join("fallback-args")).unwrap();
    assert!(args.contains("mcp_servers.fallback-server.enabled=false"));
    assert!(dir.join("fallback-prompt").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn generation_failure_never_replays_the_prompt_on_another_candidate() {
    let (factory, dir) = path_pair(
        r##"#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = list ]; then printf '[]'; exit 0; fi
done
/bin/cat > "$FAKE_DIR/first-prompt"
echo 'Error: Cannot find module secret' >&2
exit 3
"##,
        r##"#!/bin/sh
echo called > "$FAKE_DIR/second-called"
exit 1
"##,
    );
    let error = factory
        .generate_text(&target(), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap_err();
    assert!(
        matches!(error, EngineError::Transport(ref m) if m == "Codex CLI command failed (status 3)")
    );
    assert!(dir.join("first-prompt").exists());
    assert!(!dir.join("second-called").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn explicit_program_does_not_fall_back() {
    let (mut factory, dir) = path_pair(
        r##"#!/bin/sh
echo "Error: Cannot find module 'platform'" >&2
exit 1
"##,
        r##"#!/bin/sh
echo called > "$FAKE_DIR/second-called"
exit 1
"##,
    );
    factory.options.program = dir.join("first/codex");
    assert!(
        factory
            .generate_text(&target(), request(&dir, Duration::from_secs(20)))
            .await
            .is_err()
    );
    assert!(!dir.join("second-called").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
#[ignore = "runs the real installed codex with the local account (one small model call)"]
async fn real_codex_generates_a_structured_title() {
    let cwd = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("text-gen-live-{}", std::process::id()));
    std::fs::create_dir_all(&cwd).unwrap();
    let factory = CodexEngineFactory::new(CodexEngineOptions::default());
    let mut req = request(&cwd, Duration::from_secs(180));
    // v1 DEFAULT_TEXT_GENERATION_MODEL (packages/contracts/src/model.ts:134).
    req.model = "gpt-6-luna".into();
    let answer = factory
        .generate_text(&target(), req)
        .await
        .expect("codex exec");
    let title = answer["title"].as_str().expect("a title");
    assert!(
        !title.trim().is_empty() && title.chars().count() < 80,
        "{title:?}"
    );
    assert!(answer["needsRefinement"].is_boolean());
}

#[tokio::test]
async fn all_broken_shims_keep_only_the_known_launcher_cause() {
    let (factory, dir) = path_pair(
        r#"#!/bin/sh
echo 'Error: Missing optional dependency @openai/codex-linux-x64. private-input' >&2
echo 'Node.js v26.12.1' >&2
exit 1
"#,
        "#!/missing/interpreter\n",
    );
    let error = factory
        .generate_text(&target(), request(&dir, Duration::from_secs(20)))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("Missing optional dependency @openai/codex-linux-x64"));
    assert!(error.contains("candidate #1") && error.contains("candidate #2"));
    assert!(!error.contains("private-input"));
    std::fs::remove_dir_all(dir).unwrap();
}
