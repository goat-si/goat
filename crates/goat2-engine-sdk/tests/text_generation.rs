//! `EngineFactory::generate_text` integration tests for `HelperFactory` (Cursor/OpenCode/Muse
//! helper RPC) and `PiFactory` (Pi & OmO direct RPC).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::{EngineDriver, ProviderInstanceId, ThreadId};
use goat2_engine_api::{
    EngineError, EngineFactory, LaunchSpec, ProviderTarget, TextGenerationRequest,
};
use goat2_engine_sdk::{HelperFactory, HelperLaunch, PiFactory, PiProfile};

static NEXT_DIR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn scratch_dir(prefix: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "sdk-text-gen-{prefix}-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn request(cwd: &Path, model: &str, timeout: Duration) -> TextGenerationRequest {
    TextGenerationRequest {
        thread_id: Some(ThreadId::new("thr_title")),
        model: model.into(),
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

fn helper_entry() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/engine-helper/src/main.ts")
        .canonicalize()
        .expect("apps/engine-helper/src/main.ts")
}

#[tokio::test]
async fn helper_factory_generate_text_succeeds_classifies_errors_and_kills_process_on_drop() {
    let dir = scratch_dir("helper");
    let record_file = dir.join("record.json");
    let factory = HelperFactory::fake(
        EngineDriver::Cursor,
        HelperLaunch::new("node", helper_entry()),
    );
    let mut env = BTreeMap::new();
    env.insert(
        "GOAT2_FAKE_TEXT_RECORD_FILE".into(),
        record_file.to_string_lossy().into_owned(),
    );
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("cursor"),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env,
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };

    let answer = factory
        .generate_text(
            &target,
            request(&dir, "claude-4-sonnet", Duration::from_secs(20)),
        )
        .await
        .unwrap();
    assert_eq!(
        answer,
        serde_json::json!({"title": "Fake Generated Title", "needsRefinement": false})
    );
    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&record_file).unwrap()).unwrap();
    assert_eq!(recorded["model"], "claude-4-sonnet");
    assert_eq!(recorded["reasoningEffort"], "low");

    // Refused maps to EngineError::Refused
    let refused_target = ProviderTarget {
        instance_id: ProviderInstanceId::new("cursor"),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([("GOAT2_FAKE_TEXT_MODE".into(), "refused".into())]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let err = factory
        .generate_text(
            &refused_target,
            request(&dir, "claude-4-sonnet", Duration::from_secs(20)),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, EngineError::Refused { .. }), "{err:?}");

    // Drop kills live helper process group cleanly (wait for pid file first per AGENTS.md)
    let pid_file = dir.join("helper.pid");
    let hang_target = ProviderTarget {
        instance_id: ProviderInstanceId::new("cursor"),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([
                ("GOAT2_FAKE_TEXT_MODE".into(), "hang".into()),
                (
                    "GOAT2_FAKE_TEXT_PID_FILE".into(),
                    pid_file.to_string_lossy().into_owned(),
                ),
            ]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let factory_hang = HelperFactory::fake(
        EngineDriver::Cursor,
        HelperLaunch::new("node", helper_entry()),
    );
    let dir_clone = dir.clone();
    let call = tokio::spawn(async move {
        factory_hang
            .generate_text(
                &hang_target,
                request(&dir_clone, "claude-4-sonnet", Duration::from_secs(60)),
            )
            .await
    });
    let ready = Instant::now() + Duration::from_secs(10);
    let pid: i32 = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse().ok())
        {
            break pid;
        }
        assert!(Instant::now() < ready, "helper never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    call.abort();
    let _ = call.await;
    let gone = |pid: i32| unsafe { libc_kill(pid, 0) } != 0;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !gone(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone(pid), "helper still running after drop");
}

const FAKE_PI_SCRIPT: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$FAKE_DIR/args"
printf '%s' "$(pwd)" > "$FAKE_DIR/cwd"
printf '%s' "$$" > "$FAKE_DIR/pid.tmp" && mv "$FAKE_DIR/pid.tmp" "$FAKE_DIR/pid"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"type":"get_available_models"'*)
      printf '{"type":"response","id":"%s","command":"get_available_models","success":true,"data":{"models":[{"provider":"openai","id":"gpt-5-mini","name":"GPT 5 Mini"}]}}\n' "$id"
      ;;
    *'"type":"set_model"'*)
      printf '%s\n' "$line" > "$FAKE_DIR/set-model"
      printf '{"type":"response","id":"%s","command":"set_model","success":true,"data":{}}\n' "$id"
      ;;
    *'"type":"set_thinking_level"'*)
      printf '%s\n' "$line" > "$FAKE_DIR/set-thinking"
      printf '{"type":"response","id":"%s","command":"set_thinking_level","success":true,"data":{}}\n' "$id"
      ;;
    *'"type":"prompt"'*)
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":{}}\n' "$id"
      case "$FAKE_MODE" in
        auth-error)
          printf '{"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"401 bad key sk-secret-999"}}\n'
          printf '{"type":"agent_settled","aborted":false}\n'
          ;;
        slow)
          sleep 30
          ;;
        *)
          printf '{"type":"agent_settled","aborted":false}\n'
          ;;
      esac
      ;;
    *'"type":"get_last_assistant_text"'*)
      case "$FAKE_MODE" in
        garbage)
          printf '{"type":"response","id":"%s","command":"get_last_assistant_text","success":true,"data":{"text":"not json"}}\n' "$id"
          ;;
        *)
          printf '{"type":"response","id":"%s","command":"get_last_assistant_text","success":true,"data":{"text":"```json\\n{\\"title\\":\\"Pi Generated Title\\",\\"needsRefinement\\":false}\\n```"}}\n' "$id"
          ;;
      esac
      ;;
  esac
done
"#;

fn fake_pi(profile: PiProfile, mode: &str) -> (PiFactory, PathBuf, ProviderTarget) {
    let dir = scratch_dir(&format!("pi-{mode}"));
    let script = dir.join("fake-pi");
    std::fs::write(&script, FAKE_PI_SCRIPT).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let factory = PiFactory::new(profile).with_binary(&script);
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new(match profile {
            PiProfile::Pi => "pi",
            PiProfile::Omo => "omo",
        }),
        launch: Some(LaunchSpec {
            binary: None,
            args: vec![
                "--tools".into(),
                "bash".into(),
                "--extension".into(),
                "x.ts".into(),
            ],
            env: BTreeMap::from([
                ("FAKE_DIR".into(), dir.to_string_lossy().into_owned()),
                ("FAKE_MODE".into(), mode.into()),
            ]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    (factory, dir, target)
}

#[tokio::test]
async fn pi_and_omo_generate_text_disable_tools_and_extensions_and_handle_errors_and_drop() {
    for profile in [PiProfile::Pi, PiProfile::Omo] {
        let (factory, dir, target) = fake_pi(profile, "ok");
        let answer = factory
            .generate_text(
                &target,
                request(&dir, "openai/gpt-5-mini", Duration::from_secs(20)),
            )
            .await
            .unwrap();
        assert_eq!(
            answer,
            serde_json::json!({"title": "Pi Generated Title", "needsRefinement": false})
        );
        let args: Vec<String> = std::fs::read_to_string(dir.join("args"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        assert!(args.windows(2).any(|w| w == ["--mode", "rpc"]));
        assert!(args.contains(&"--no-session".to_owned()));
        assert!(args.contains(&"--no-extensions".to_owned()));
        assert!(args.contains(&"--no-tools".to_owned()));
        assert!(!args.contains(&"bash".to_owned()), "user --tools stripped");
        assert!(
            !args.contains(&"x.ts".to_owned()),
            "user --extension stripped"
        );

        let child_cwd = std::fs::read_to_string(dir.join("cwd")).unwrap();
        assert_ne!(Path::new(&child_cwd), dir.as_path());
        assert!(!Path::new(&child_cwd).exists(), "temp cwd cleaned up");
    }

    // 401 auth error -> Refused without leaking key
    let (factory, dir, target) = fake_pi(PiProfile::Pi, "auth-error");
    let err = factory
        .generate_text(
            &target,
            request(&dir, "openai/gpt-5-mini", Duration::from_secs(20)),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            EngineError::Refused {
                reason: goat2_engine_api::RefusalReason::Auth,
                ref message,
            } if message.contains("HTTP 401") && !message.contains("sk-secret-999")
        ),
        "{err:?}"
    );

    // Invalid JSON output
    let (factory, dir, target) = fake_pi(PiProfile::Pi, "garbage");
    let err = factory
        .generate_text(
            &target,
            request(&dir, "openai/gpt-5-mini", Duration::from_secs(20)),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, EngineError::Transport(_)), "{err:?}");

    // Drop kills live child process cleanly (wait for pid file first per AGENTS.md)
    let (factory, dir, target) = fake_pi(PiProfile::Pi, "slow");
    let dir_clone = dir.clone();
    let call = tokio::spawn(async move {
        factory
            .generate_text(
                &target,
                request(&dir_clone, "openai/gpt-5-mini", Duration::from_secs(60)),
            )
            .await
    });
    let ready = Instant::now() + Duration::from_secs(10);
    let pid: i32 = loop {
        if let Some(pid) = std::fs::read_to_string(dir.join("pid"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
        {
            break pid;
        }
        assert!(Instant::now() < ready, "fake pi never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    call.abort();
    let _ = call.await;
    let gone = |pid: i32| unsafe { libc_kill(pid, 0) } != 0;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !gone(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone(pid), "fake pi still running after drop");
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}
