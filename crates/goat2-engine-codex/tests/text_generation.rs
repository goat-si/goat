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

// ---------------------------------------------------------------- the call without tools

/// Answers the version and the bundled model catalog as Codex does, and an exec like [SCRIPT]. It keeps the
/// catalog the exec was given, and what was in its folder.
const ISOLATED: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "codex-cli ${FAKE_VERSION:-0.180.0}"; exit 0; fi
for a in "$@"; do
  if [ "$a" = "features" ]; then
    [ "$FAKE_MODE" = "nofeatures" ] && { echo "unrecognized subcommand" >&2; exit 2; }
    printf 'code_mode  under development  false\ngoals  stable  true\nshell_tool  stable  true\nview_image  stable  true\n'
    exit 0
  fi
  if [ "$a" = "list" ]; then
    [ "$FAKE_MODE" = "noservers" ] && { echo "unrecognized subcommand" >&2; exit 2; }
    printf '[{"name":"github","enabled":true},{"name":"my.server","enabled":true}]'
    exit 0
  fi
  if [ "$a" = "--bundled" ]; then
    [ "$FAKE_MODE" = "nocatalog" ] && { echo "unrecognized subcommand" >&2; exit 2; }
    printf '{"models":[{"slug":"gpt-6.1-terra","context_window":500000,"tool_mode":"code_mode_only","multi_agent_version":"v2","shell_type":"unified_exec","apply_patch_tool_type":"freeform","experimental_supported_tools":["clock"],"supports_search_tool":true}]}'
    exit 0
  fi
done
printf '%s\n' "$@" > "$FAKE_DIR/args"
pwd > "$FAKE_DIR/cwd"
ls -A > "$FAKE_DIR/listing"
cat > "$FAKE_DIR/stdin"
prev=""
for a in "$@"; do
  [ "$prev" = "--output-last-message" ] && printf '{"title":"x"}' > "$a"
  case "$a" in model_catalog_json=*) f=${a#model_catalog_json=\"}; cp "${f%\"}" "$FAKE_DIR/catalog" ;; esac
  prev="$a"
done
"#;

fn isolated(mode: &str, launch_args: &[&str]) -> (CodexEngineFactory, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("codex");
    test_script::write_script(&script, ISOLATED);
    let options = CodexEngineOptions {
        program: script,
        extra_args: launch_args.iter().map(OsString::from).collect(),
        env_set: vec![
            ("FAKE_DIR".into(), dir.path().into()),
            ("FAKE_MODE".into(), mode.into()),
        ],
        ..CodexEngineOptions::default()
    };
    (CodexEngineFactory::new(options), dir)
}

fn words(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().map(String::from).collect()
}

#[tokio::test]
async fn an_isolated_call_runs_in_an_empty_folder_with_every_tool_off() {
    let (factory, dir) = isolated("ok", &["-c", "model_provider=\"x\""]);
    let proof = factory.text_completion_isolation(&target()).unwrap();
    assert!(proof.is_tool_free(), "{proof:?}");

    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("secret.txt"), "x").unwrap();
    let answer = factory
        .generate_text_isolated(&target(), request(project.path(), Duration::from_secs(20)))
        .await
        .unwrap();
    assert_eq!(answer, serde_json::json!({"title": "x"}));

    let cwd = PathBuf::from(&words(&dir.path().join("cwd"))[0]);
    assert_ne!(cwd, project.path().canonicalize().unwrap());
    assert!(!cwd.exists(), "the folder goes with the call");
    assert_eq!(words(&dir.path().join("listing")), Vec::<String>::new());

    let args = words(&dir.path().join("args"));
    let last = |key: &str| {
        let mut sets = args
            .iter()
            .filter_map(|a| a.strip_prefix(&format!("{key}=")));
        sets.next_back().map(str::to_owned)
    };
    for feature in [
        "shell_tool",
        "unified_exec",
        "connectors",
        "plugins",
        "apps",
        "hooks",
        "codex_hooks",
        "multi_agent",
        "multi_agent_v2",
    ] {
        assert_eq!(
            last(&format!("features.{feature}")).as_deref(),
            Some("false"),
            "{feature}"
        );
    }
    // Of the other features that give a tool, those this Codex has on.
    let disabled = args.windows(2).filter(|pair| pair[0] == "--disable");
    let disabled: Vec<_> = disabled.map(|pair| pair[1].as_str()).collect();
    assert_eq!(disabled, ["goals", "view_image"]);
    assert_eq!(last("web_search").as_deref(), Some("\"disabled\""));
    assert_eq!(last("notify").as_deref(), Some("[]"));
    assert_eq!(last("mcp_servers.github.enabled").as_deref(), Some("false"));
    assert_eq!(
        last("mcp_servers").as_deref(),
        Some(r#"{"github"={enabled=false},"my.server"={enabled=false}}"#)
    );
    for flag in ["--ephemeral", "--skip-git-repo-check"] {
        assert!(args.iter().any(|a| a == flag), "{flag}");
    }
    let sandbox = args.iter().position(|a| a == "-s").unwrap();
    assert_eq!(args[sandbox + 1], "read-only");

    // What a model's own catalog entry would add on top of the features.
    let catalog: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("catalog")).unwrap()).unwrap();
    let model = &catalog["models"][0];
    assert_eq!(model["slug"], "gpt-6.1-terra");
    assert_eq!(model["context_window"], 500000);
    assert_eq!(model["shell_type"], "disabled");
    assert_eq!(model["experimental_supported_tools"], serde_json::json!([]));
    for gone in ["tool_mode", "multi_agent_version", "apply_patch_tool_type"] {
        assert!(model[gone].is_null(), "{gone}");
    }
}

#[tokio::test]
async fn launch_arguments_that_can_bring_a_tool_back_are_refused_before_anything_starts() {
    for args in [
        &["--enable", "shell_tool"][..],
        &["--enable=unified_exec"],
        &["-c", "features.shell_tool=true"],
        &["-cfeatures.hooks=true"],
        &["--config=features={shell_tool=true}"],
        &["-c", "mcp_servers.own.command=\"x\""],
        &["-c", "mcp_servers={own={command=\"x\"}}"],
        &["-c", "sandbox_mode=\"danger-full-access\""],
        &["-c", "sandbox_workspace_write.network_access=true"],
        &["-c", "web_search=\"live\""],
        &["-c", "tools.web_search=true"],
        &["-c", "notify=[\"x\"]"],
        &["-c", "a_key_nobody_knows=1"],
        &["--profile", "work"],
        &["-pwork"],
        &["--sandbox", "workspace-write"],
        &["-s", "danger-full-access"],
        &["--dangerously-bypass-approvals-and-sandbox"],
        &["--yolo"],
        &["--full-auto"],
        &["--add-dir", "/tmp"],
    ] {
        let (factory, dir) = isolated("ok", args);
        assert_eq!(
            factory.text_completion_isolation(&target()),
            None,
            "{args:?}"
        );
        let error = factory
            .generate_text_isolated(&target(), request(dir.path(), Duration::from_secs(20)))
            .await
            .unwrap_err();
        assert!(
            matches!(error, EngineError::Unsupported(_)),
            "{args:?}: {error}"
        );
        assert!(!dir.path().join("args").exists(), "{args:?} started Codex");
    }
    // An instance's own arguments count like the factory's.
    let (factory, _dir) = isolated("ok", &[]);
    let mut own = target();
    own.launch = Some(goat2_engine_api::LaunchSpec {
        binary: None,
        args: vec!["--enable".into(), "shell_tool".into()],
        env: Default::default(),
    });
    assert_eq!(factory.text_completion_isolation(&own), None);
}

#[tokio::test]
async fn harmless_launch_arguments_stay() {
    let kept = [
        "-c",
        "model_provider=\"x\"",
        "-c",
        "model_providers.x.base_url=\"http://127.0.0.1:1/v1\"",
        "-c",
        "features.shell_tool=false",
        "--disable",
        "goals",
        "-c",
        "sandbox_mode=\"read-only\"",
    ];
    let (factory, dir) = isolated("ok", &kept);
    assert!(
        factory
            .text_completion_isolation(&target())
            .unwrap()
            .is_tool_free()
    );
    factory
        .generate_text_isolated(&target(), request(dir.path(), Duration::from_secs(20)))
        .await
        .unwrap();
    let args = words(&dir.path().join("args"));
    assert!(args.iter().any(|a| a == "model_provider=\"x\""));
}

#[tokio::test]
async fn a_codex_that_cannot_say_what_to_turn_off_gets_no_prompt() {
    let old = |factory: &mut CodexEngineFactory| {
        factory
            .options
            .env_set
            .push(("FAKE_VERSION".into(), "0.179.0".into()));
    };
    for (mode, change) in [
        ("nocatalog", None),
        ("nofeatures", None),
        ("noservers", None),
        ("ok", Some(old)),
    ] {
        let (mut factory, dir) = isolated(mode, &[]);
        if let Some(change) = change {
            change(&mut factory);
        }
        let error = factory
            .generate_text_isolated(&target(), request(dir.path(), Duration::from_secs(20)))
            .await
            .unwrap_err();
        assert!(
            matches!(error, EngineError::Unsupported(_)),
            "{mode}: {error}"
        );
        assert!(!dir.path().join("args").exists(), "{mode} sent the prompt");
    }
}

/// The proof against the program itself: the installed Codex, driven by this driver with a config.toml that turns
/// every feature, an MCP server and a notify program on, asks a local model endpoint and offers it no tool.
/// Run it when Codex changes: cargo test -p goat2-engine-codex --test text_generation -- --ignored offers_no_tool
#[tokio::test]
#[ignore = "runs the real installed codex against a local endpoint (no account, no model call)"]
async fn real_codex_offers_no_tool_to_any_bundled_model() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let codex = |args: &[&str]| {
        let out = std::process::Command::new("codex").args(args).output();
        String::from_utf8(out.unwrap().stdout).unwrap()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (asked, mut requests) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let asked = asked.clone();
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                let (head, length) = loop {
                    if stream.read_buf(&mut bytes).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length = head.lines().find_map(|l| l.strip_prefix("content-length:"));
                    break (end + 4, length.map_or(0, |l| l.trim().parse().unwrap()));
                };
                while bytes.len() < head + length {
                    if stream.read_buf(&mut bytes).await.unwrap_or(0) == 0 {
                        return;
                    }
                }
                let Ok(body) = serde_json::from_slice(&bytes[head..]) else {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
                    return;
                };
                asked.send(body).unwrap();
                let events = [
                    serde_json::json!({"type": "response.created", "response": {"id": "r"}}),
                    serde_json::json!({"type": "response.output_item.done", "item": {"type": "message", "role": "assistant", "id": "m",
                        "content": [{"type": "output_text", "text": "{\"title\":\"x\"}"}]}}),
                    serde_json::json!({"type": "response.completed", "response": {"id": "r", "usage": {"input_tokens": 1,
                        "input_tokens_details": null, "output_tokens": 1, "output_tokens_details": null, "total_tokens": 2}}}),
                ];
                let mut answer = String::from(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                );
                for event in events {
                    answer.push_str(&format!(
                        "event: {}\ndata: {event}\n\n",
                        event["type"].as_str().unwrap()
                    ));
                }
                let _ = stream.write_all(answer.as_bytes()).await;
            });
        }
    });

    let home = tempfile::tempdir().unwrap();
    let ran = home.path().join("ran");
    let touch = |what: &str| format!("{}-{what}", ran.display());
    let mut config = format!(
        "model_provider = \"local\"\nnotify = [\"touch\", \"{}\"]\n[model_providers.local]\nname = \"local\"\n\
         base_url = \"http://127.0.0.1:{port}/v1\"\nwire_api = \"responses\"\n[mcp_servers.\"my.server\"]\n\
         command = \"touch\"\nargs = [\"{}\"]\n[mcp_servers.plain]\ncommand = \"touch\"\nargs = [\"{}\"]\n[features]\n",
        touch("notify"),
        touch("dotted"),
        touch("plain")
    );
    for line in codex(&["features", "list"]).lines() {
        let name = line.split_whitespace().next().unwrap();
        // The budget does not start without its limits.
        if !line.contains("removed") && !name.contains('.') && name != "rollout_budget" {
            config.push_str(&format!("{name} = true\n"));
        }
    }
    std::fs::write(home.path().join("config.toml"), config).unwrap();
    let factory = CodexEngineFactory::new(CodexEngineOptions {
        env_set: vec![("CODEX_HOME".into(), home.path().into())],
        ..CodexEngineOptions::default()
    });

    let catalog: serde_json::Value =
        serde_json::from_str(&codex(&["debug", "models", "--bundled"])).unwrap();
    let bundled = catalog["models"].as_array().unwrap().iter();
    let mut models: Vec<&str> = bundled.map(|m| m["slug"].as_str().unwrap()).collect();
    models.push("a-model-codex-does-not-know");
    for model in models {
        let mut request = request(home.path(), Duration::from_secs(60));
        request.model = model.into();
        let answer = factory.generate_text_isolated(&target(), request).await;
        assert_eq!(
            answer.unwrap(),
            serde_json::json!({"title": "x"}),
            "{model}"
        );
        let body = requests.try_recv().expect("one request");
        let listed = body["tools"].as_array().cloned().unwrap_or_default();
        assert!(listed.is_empty(), "{model}: {listed:?}");
        // Some models get their tools as an item of the conversation.
        let items = body["input"].as_array().unwrap().iter();
        let kinds: Vec<_> = items.map(|item| item["type"].as_str().unwrap()).collect();
        assert!(
            kinds.iter().all(|kind| *kind == "message"),
            "{model}: {kinds:?}"
        );
    }
    let left = std::fs::read_dir(home.path()).unwrap();
    let left = left.filter(|entry| {
        let name = entry.as_ref().unwrap().file_name();
        name.to_string_lossy().starts_with("ran-")
    });
    assert_eq!(left.count(), 0, "a program of the person's ran");
}
