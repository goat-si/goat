//! `EngineFactory::generate_text` integration tests for Pi and OmO.
#![cfg(unix)]

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::{ProviderInstanceId, ThreadId};
use goat2_engine_api::{
    EngineError, EngineFactory, LaunchSpec, ProviderTarget, TextGenerationRequest,
};
use goat2_engine_sdk::{PiFactory, PiProfile};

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

const FAKE_PI_SCRIPT: &str = r#"#!/bin/sh
printf '%s\0' "$@" > "$FAKE_DIR/args"
printf '%s' "$(pwd)" > "$FAKE_DIR/cwd"
printf '%s' "$$" > "$FAKE_DIR/pid.tmp" && mv "$FAKE_DIR/pid.tmp" "$FAKE_DIR/pid"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"type":"get_available_models"'*)
      printf '{"type":"response","id":"%s","command":"get_available_models","success":true,"data":{"models":[{"provider":"openai","id":"gpt-5-mini","name":"GPT 5 Mini"}]}}\n' "$id"
      ;;
    *'"type":"get_protocol_info"'*)
      printf '{"type":"response","id":"%s","command":"get_protocol_info","success":true,"data":{"capabilities":["session_model_scope"]}}\n' "$id"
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
        schema-*)
          echo prompt >> "$FAKE_DIR/prompts"
          failure='{"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"SECRET (schema_enforcement_failed)"}}'
          case "$FAKE_MODE" in
            schema-once) [ "$(wc -l < "$FAKE_DIR/prompts")" -gt 1 ] || printf '%s\n' "$failure" ;;
            schema-always) printf '%s\n' "$failure" ;;
            schema-own-retries)
              for attempt in 1 2 3 4 5 6; do
                printf '%s\n{"type":"auto_retry_start","attempt":%s,"maxAttempts":9,"delayMs":1,"errorMessage":"schema_enforcement_failed"}\n' "$failure" "$attempt"
              done
              sleep 30
              ;;
          esac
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
    test_script::write_script(&script, FAKE_PI_SCRIPT);
    let factory = PiFactory::new(profile).with_binary(&script);
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new(match profile {
            PiProfile::Pi => "pi",
            PiProfile::Omo => "omo",
            PiProfile::Mhc => "mhc",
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
        // NUL-terminated, so an argument that spans lines stays one.
        let args: Vec<String> = std::fs::read_to_string(dir.join("args"))
            .unwrap()
            .split_terminator('\0')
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

#[tokio::test]
async fn a_schema_failure_is_tried_again_at_most_three_times_counting_pis_own_retries() {
    for (mode, prompts) in [
        ("schema-once", 2),
        ("schema-always", 4),
        ("schema-own-retries", 1),
    ] {
        let (factory, dir, target) = fake_pi(PiProfile::Pi, mode);
        let started = Instant::now();
        let result = factory
            .generate_text(
                &target,
                request(&dir, "openai/gpt-5-mini", Duration::from_secs(25)),
            )
            .await;
        if mode == "schema-once" {
            assert_eq!(result.unwrap()["title"], "Pi Generated Title");
        } else {
            let error = result.unwrap_err();
            assert!(
                matches!(error, EngineError::SchemaEnforcement { .. }),
                "{mode}: {error:?}"
            );
            assert!(!error.to_string().contains("SECRET"));
        }
        assert!(started.elapsed() < Duration::from_secs(20), "{mode}");
        let asked = std::fs::read_to_string(dir.join("prompts")).unwrap();
        assert_eq!(asked.lines().count(), prompts, "{mode}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
