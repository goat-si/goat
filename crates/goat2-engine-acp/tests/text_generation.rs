//! `EngineFactory::generate_text` integration tests across all ACP flavors (Grok, Antigravity,
//! fx, and ACP Registry) using the crate's deterministic `acp_mock_agent` binary.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ProviderInstanceId, ThreadId};
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::{
    AntigravityAuthConfig, AntigravityAuthMethod, AntigravityProfile,
};
use goat2_engine_acp::agents::fx::Fx;
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::{AcpEngineFactory, LaunchCommand};
use goat2_engine_api::{
    EngineError, EngineFactory, LaunchSpec, ProviderTarget, TextGenerationRequest,
};

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");
static NEXT_DIR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn scratch_dir(prefix: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "acp-text-gen-{prefix}-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn target(instance_id: &str, env: BTreeMap<String, String>) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new(instance_id),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env,
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn request(cwd: &Path, timeout: Duration) -> TextGenerationRequest {
    TextGenerationRequest {
        thread_id: Some(ThreadId::new("thr_title")),
        model: "default".into(),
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

fn ok_env(log_path: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("GOAT_ACP_SESSION_DELETE".into(), "1".into()),
        (
            "GOAT_ACP_REQUEST_LOG_PATH".into(),
            log_path.to_string_lossy().into_owned(),
        ),
        (
            "GOAT_ACP_PROMPT_RESPONSE_TEXT".into(),
            "```json\n{\"title\":\"ACP Generated Title\",\"needsRefinement\":false}\n```".into(),
        ),
    ])
}

#[tokio::test]
async fn all_acp_flavors_generate_text_isolated_and_delete_ephemeral_sessions() {
    // 1. Grok
    let dir = scratch_dir("grok");
    let log = dir.join("requests.jsonl");
    let grok = AcpEngineFactory::new(Arc::new(Grok {
        has_api_key: true,
        binary_path: Some(PathBuf::from(MOCK)),
        ..Grok::default()
    }));
    let answer = grok
        .generate_text(
            &target("grok", ok_env(&log)),
            request(&dir, Duration::from_secs(20)),
        )
        .await
        .unwrap();
    assert_eq!(
        answer,
        serde_json::json!({"title": "ACP Generated Title", "needsRefinement": false})
    );
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(
        logged.contains("session/delete"),
        "grok called session/delete: {logged}"
    );
    let session_new: serde_json::Value = logged
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|v| v["method"] == "session/new")
        .expect("session/new logged");
    let child_cwd = session_new["params"]["cwd"].as_str().unwrap();
    assert_ne!(Path::new(child_cwd), dir.as_path());
    assert!(
        !Path::new(child_cwd).exists(),
        "temp cwd removed after call"
    );
    assert_eq!(
        session_new["params"]["mcpServers"].as_array().map(Vec::len),
        Some(0),
        "no GOAT MCP server injected"
    );

    // 2. fx
    let dir = scratch_dir("fx");
    let log = dir.join("requests.jsonl");
    let fx = AcpEngineFactory::new(Arc::new(Fx {
        binary_path: Some(MOCK.to_owned()),
        default_model: None,
    }));
    let answer = fx
        .generate_text(
            &target("fx", ok_env(&log)),
            request(&dir, Duration::from_secs(20)),
        )
        .await
        .unwrap();
    assert_eq!(
        answer,
        serde_json::json!({"title": "ACP Generated Title", "needsRefinement": false})
    );
    assert!(
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("session/delete")
    );

    // 3. Antigravity
    let dir = scratch_dir("antigravity");
    let log = dir.join("requests.jsonl");
    let profile_dir = dir.join("agy-profile");
    std::fs::create_dir_all(&profile_dir).unwrap();
    let agy = AcpEngineFactory::new(Arc::new(Antigravity {
        auth: AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::GeminiApiKey,
            api_key: "fake-key".into(),
            gcp_project: String::new(),
            gcp_location: String::new(),
        },
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: PathBuf::from(MOCK),
                harness_path: None,
                version: Some("1.0.0".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(&profile_dir, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Antigravity::default()
    }));
    let mut agy_env = ok_env(&log);
    agy_env.insert("GOAT_ACP_ANTIGRAVITY".into(), "1".into());
    let answer = agy
        .generate_text(
            &target("antigravity", agy_env),
            request(&dir, Duration::from_secs(20)),
        )
        .await
        .unwrap();
    assert_eq!(
        answer,
        serde_json::json!({"title": "ACP Generated Title", "needsRefinement": false})
    );
    assert!(
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("session/delete")
    );

    // 4. ACP Registry
    let dir = scratch_dir("registry");
    let log = dir.join("requests.jsonl");
    let reg = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "kimi",
        LaunchCommand::new(MOCK, Vec::<String>::new()),
        true,
    )));
    let answer = reg
        .generate_text(
            &target("acp:kimi", ok_env(&log)),
            request(&dir, Duration::from_secs(20)),
        )
        .await
        .unwrap();
    assert_eq!(
        answer,
        serde_json::json!({"title": "ACP Generated Title", "needsRefinement": false})
    );
    assert!(
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("session/delete")
    );
}

#[tokio::test]
async fn acp_text_generation_cancels_permissions_refuses_fs_hides_raw_errors_and_kills_on_drop() {
    // 1. Permission request cancelled, elicitation declined, fs/read_text_file refused with -32601
    let dir = scratch_dir("deny");
    let perm_log = dir.join("perm.jsonl");
    let elicit_log = dir.join("elicit.jsonl");
    let fs_log = dir.join("fs.jsonl");
    let script_file = dir.join("script.jsonl");
    let steps = format!(
        "{}\n{}\n{}\n",
        serde_json::json!({
            "request": "session/request_permission",
            "params": {
                "sessionId": "$SESSION",
                "toolCall": {"toolCallId": "tc1", "title": "Run shell"},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
            },
            "log": perm_log.to_string_lossy()
        }),
        serde_json::json!({
            "request": "elicitation/create",
            "params": {"message": "Confirm?"},
            "log": elicit_log.to_string_lossy()
        }),
        serde_json::json!({
            "request": "fs/read_text_file",
            "params": {"path": "/etc/passwd"},
            "log": fs_log.to_string_lossy()
        }),
    );
    std::fs::write(&script_file, steps).unwrap();
    let reg = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "test-agent",
        LaunchCommand::new(MOCK, Vec::<String>::new()),
        true,
    )));
    // The script's request steps log their exact answers before the prompt finishes.
    let _ = reg
        .generate_text(
            &target(
                "acp:test-agent",
                BTreeMap::from([(
                    "GOAT_ACP_SCRIPT".into(),
                    script_file.to_string_lossy().into_owned(),
                )]),
            ),
            request(&dir, Duration::from_secs(20)),
        )
        .await;
    let perm_reply = std::fs::read_to_string(&perm_log).unwrap();
    assert!(perm_reply.contains("cancelled"), "{perm_reply}");
    let elicit_reply = std::fs::read_to_string(&elicit_log).unwrap();
    assert!(elicit_reply.contains("decline"), "{elicit_reply}");
    let fs_reply = std::fs::read_to_string(&fs_log).unwrap();
    assert!(fs_reply.contains("-32601"), "{fs_reply}");

    // And a prompt whose permission request is cancelled settles cleanly as cancelled.
    let err = reg
        .generate_text(
            &target(
                "acp:test-agent",
                BTreeMap::from([
                    ("GOAT_ACP_PERMISSION_REQUEST_COUNT".into(), "1".into()),
                    (
                        "GOAT_ACP_PROMPT_RESPONSE_TEXT".into(),
                        r#"{"title":"Should Not Run","needsRefinement":false}"#.into(),
                    ),
                ]),
            ),
            request(&dir, Duration::from_secs(20)),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, EngineError::Transport(ref m) if m == "ACP agent text generation was cancelled."),
        "{err:?}"
    );

    // 2. Invalid JSON never leaks raw output
    let dir = scratch_dir("garbage");
    let reg = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "test-agent",
        LaunchCommand::new(MOCK, Vec::<String>::new()),
        true,
    )));
    let err = reg
        .generate_text(
            &target(
                "acp:test-agent",
                BTreeMap::from([(
                    "GOAT_ACP_PROMPT_RESPONSE_TEXT".into(),
                    "SECRET_RAW_MODEL_OUTPUT".into(),
                )]),
            ),
            request(&dir, Duration::from_secs(20)),
        )
        .await
        .unwrap_err();
    let EngineError::Transport(message) = err else {
        panic!("expected transport error, got {err:?}");
    };
    assert_eq!(message, "ACP agent returned invalid structured output.");
    assert!(!message.contains("SECRET_RAW_MODEL_OUTPUT"));

    // 3. Drop kills live child process cleanly (wait for pid file first per AGENTS.md)
    let dir = scratch_dir("drop");
    let pid_file = dir.join("agent.pid");
    let wrapper = dir.join("run-mock.sh");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nprintf '%s' \"$$\" > \"{}.tmp\" && mv \"{}.tmp\" \"{}\"\nexec \"{}\" \"$@\"\n",
            pid_file.display(),
            pid_file.display(),
            pid_file.display(),
            MOCK,
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let reg = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "test-agent",
        LaunchCommand::new(&wrapper, Vec::<String>::new()),
        true,
    )));
    let dir_clone = dir.clone();
    let call = tokio::spawn(async move {
        reg.generate_text(
            &target(
                "acp:test-agent",
                BTreeMap::from([("GOAT_ACP_HANG_PROMPT_FOREVER".into(), "1".into())]),
            ),
            request(&dir_clone, Duration::from_secs(60)),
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
        assert!(Instant::now() < ready, "acp mock agent never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    call.abort();
    let _ = call.await;
    let gone = |pid: i32| unsafe { libc_kill(pid, 0) } != 0;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !gone(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone(pid), "acp mock agent still running after drop");
}

#[tokio::test]
async fn acp_text_generation_kills_process_group_if_dropped_during_slow_session_delete() {
    let dir = scratch_dir("drop-during-delete");
    let pid_file = dir.join("agent.pid");
    let delete_seen = dir.join("delete-seen.txt");
    std::fs::write(&delete_seen, "").unwrap();
    let wrapper = dir.join("run-mock.sh");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nprintf '%s' \"$$\" > \"{}.tmp\" && mv \"{}.tmp\" \"{}\"\nexec \"{}\" \"$@\"\n",
            pid_file.display(),
            pid_file.display(),
            pid_file.display(),
            MOCK,
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

    let reg = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "test-agent",
        LaunchCommand::new(&wrapper, Vec::<String>::new()),
        true,
    )));
    let dir_clone = dir.clone();
    let delete_seen_clone = delete_seen.clone();
    let call = tokio::spawn(async move {
        reg.generate_text(
            &target(
                "acp:test-agent",
                BTreeMap::from([
                    ("GOAT_ACP_SESSION_DELETE".into(), "1".into()),
                    (
                        "GOAT_ACP_SESSION_DELETE_HANG".into(),
                        delete_seen_clone.to_string_lossy().into_owned(),
                    ),
                    (
                        "GOAT_ACP_PROMPT_RESPONSE_TEXT".into(),
                        r#"{"title":"Delete Hang","needsRefinement":false}"#.into(),
                    ),
                ]),
            ),
            request(&dir_clone, Duration::from_secs(60)),
        )
        .await
    });

    let ready = Instant::now() + Duration::from_secs(10);
    let pid: i32 = loop {
        let maybe_pid = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse().ok());
        let in_delete = std::fs::read_to_string(&delete_seen)
            .ok()
            .is_some_and(|s| s.contains("delete"));
        if let Some(pid) = maybe_pid
            && in_delete
        {
            break pid;
        }
        assert!(
            Instant::now() < ready,
            "acp mock agent never entered session/delete"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    // Abort while `teardown` is awaiting `session/delete`; KillOnDrop must still kill the agent.
    call.abort();
    let _ = call.await;
    let gone = |pid: i32| unsafe { libc_kill(pid, 0) } != 0;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !gone(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        gone(pid),
        "acp mock agent leaked when dropped during slow session/delete"
    );
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}
