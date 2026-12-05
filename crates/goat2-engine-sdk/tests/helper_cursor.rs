//! Cursor SDK helper against the offline SDK double; no Cursor login or network.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, InputId, ModelSelection, PlanStepStatus, ProviderAuthInteraction,
    ProviderAuthMethodType, ProviderAuthPhase, ProviderInstanceId, RuntimeMode,
    ServerProviderAuthStatus, ServerProviderState, SubagentOrigin, ThreadId, TurnItemBody,
    TurnItemStatus,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, LaunchSpec, McpEndpoint, ProviderTarget, SessionSpec,
    TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_sdk::{HelperFactory, HelperLaunch};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

fn setup(thread: &str) -> (HelperFactory, SessionSpec, TurnSettings) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Resolve the real Node executable before isolating HOME: a version-manager shim may
    // otherwise try to install Node into the disposable test home.
    let node = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .expect("resolve node");
    assert!(node.status.success(), "node executable must resolve");
    let node = String::from_utf8(node.stdout).expect("node path");
    let node_dir = std::path::Path::new(node.trim())
        .parent()
        .expect("node directory");
    let mut paths = vec![node_dir.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(paths).expect("test PATH");
    let launch = HelperLaunch::new("node", root.join("apps/engine-helper/src/main.ts"))
        .with_env("PATH", path)
        .with_env(
            "GOAT2_ENGINE_HELPER_SDK_CURSOR",
            root.join("apps/engine-helper/test/fakes/cursor-sdk.ts"),
        )
        .with_env("HOME", "/nonexistent")
        .with_env("CURSOR_API_KEY", "fake-key");
    let factory = HelperFactory::new(EngineDriver::Cursor, launch).expect("cursor factory");
    let model = ModelSelection {
        instance_id: ProviderInstanceId::from("cursor"),
        model: "auto".into(),
        options: None,
    };
    let spec = SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: ThreadId::from(thread),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("cursor"),
            model_selection: model.clone(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "fake-mcp".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    };
    let settings = TurnSettings {
        interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
        run_id: None,
        model_selection: model,
        runtime_mode: RuntimeMode::FullAccess,
    };
    (factory, spec, settings)
}

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::from("input"),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

#[tokio::test]
async fn cursor_checkpoint_usage_reaches_engine_event() {
    let (factory, spec, settings) = setup("cursor-usage");
    let mut handle = factory.start(spec).await.expect("helper starts");
    let turn_id = match handle.session.start_turn(input("usage"), &settings).await {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("turn not accepted: {other:?}"),
    };
    let mut seen = false;
    loop {
        match handle.events.recv().await.expect("event stream") {
            EngineEvent::TokenUsage { turn_id: id, usage } => {
                assert_eq!(id.as_deref(), Some(turn_id.as_str()));
                assert_eq!(usage.used_tokens, 123);
                assert_eq!(usage.max_tokens, Some(1000));
                seen = true;
            }
            EngineEvent::TurnFinished { .. } => break,
            EngineEvent::Exited { reason } => panic!("helper exited: {reason}"),
            _ => {}
        }
    }
    assert!(seen, "usage must precede turn completion");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn cursor_helper_turn_validates_items() {
    let (factory, spec, settings) = setup("cursor-thread");
    let mut handle = factory.start(spec).await.expect("helper starts");
    assert_eq!(handle.engine_ref.id, "cursor-new");
    assert!(matches!(
        handle.session.start_turn(input("hello"), &settings).await,
        TurnStartResult::Accepted { .. }
    ));
    let (mut message, mut tool, mut done) = (false, false, false);
    while !done {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream");
        match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => {
                    assert_eq!(text, "hello world");
                    message = true;
                }
                TurnItemBody::DynamicTool { tool_name, .. } => {
                    assert_eq!(tool_name.as_deref(), Some("mcp__goat__goat_describe"));
                    tool = true;
                }
                _ => {}
            },
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            } => done = true,
            EngineEvent::Exited { reason } => panic!("helper exited: {reason}"),
            _ => {}
        }
    }
    assert!(message && tool, "both validated items must reach Rust");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn cursor_projects_validated_items_and_subagent_lifecycle() {
    let (factory, spec, settings) = setup("cursor-projects");
    let mut handle = factory.start(spec).await.expect("helper starts");
    assert!(matches!(
        handle
            .session
            .start_turn(input("projects"), &settings)
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let (mut command, mut edit, mut todos, mut subagent, mut message) =
        (false, false, false, false, false);
    let mut lifecycle = Vec::new();
    let mut reasoning_delta = false;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream");
        match event {
            EngineEvent::ContentDelta {
                stream_kind: goat2_contracts::ContentStreamKind::ReasoningText,
                text,
                ..
            } => {
                reasoning_delta |= text == "reason";
            }
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                title,
                ..
            } => {
                assert_eq!(subagent_id, "task");
                assert_eq!(title.as_deref(), Some("research"));
                lifecycle.push(status);
            }
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => {
                    assert_eq!(text, "hello world");
                    message = true;
                }
                TurnItemBody::CommandExecution {
                    input,
                    output,
                    exit_code,
                    ..
                } => {
                    assert_eq!(input, "ls");
                    assert_eq!(output.as_deref(), Some("file"));
                    assert_eq!(*exit_code, Some(0));
                    command = true;
                }
                TurnItemBody::FileChange {
                    file_name,
                    diff_str,
                    additions,
                    deletions,
                    ..
                } => {
                    assert_eq!(file_name, "a.ts");
                    assert_eq!(diff_str.as_deref(), Some("+x"));
                    assert_eq!(*additions, Some(1));
                    assert_eq!(*deletions, Some(0));
                    edit = true;
                }
                TurnItemBody::TodoList { steps, .. } => {
                    assert_eq!(steps.len(), 1);
                    assert_eq!(steps[0].text, "work");
                    assert_eq!(steps[0].status, PlanStepStatus::Completed);
                    todos = true;
                }
                TurnItemBody::Subagent {
                    subagent_id,
                    origin,
                    driver,
                    prompt,
                    result,
                    ..
                } => {
                    assert_eq!(subagent_id, "task");
                    assert_eq!(*origin, SubagentOrigin::ProviderNative);
                    assert_eq!(driver, "cursor");
                    assert_eq!(prompt, "inspect");
                    assert_eq!(result.as_deref(), Some("done"));
                    subagent = true;
                }
                _ => {}
            },
            EngineEvent::TurnFinished { outcome, .. } => {
                assert!(matches!(outcome, TurnOutcome::Done), "{outcome:?}");
                break;
            }
            EngineEvent::Exited { reason } => panic!("helper exited: {reason}"),
            _ => {}
        }
    }
    assert!(reasoning_delta, "reasoning must stream to Rust");
    assert!(
        command && edit && todos && subagent && message,
        "all projected items must reach Rust"
    );
    assert_eq!(
        lifecycle,
        vec![TurnItemStatus::Running, TurnItemStatus::Completed]
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn cursor_crash_is_isolated_from_another_session() {
    let (factory, spec, settings) = setup("cursor-crashing");
    let mut crashing = factory.start(spec).await.expect("crashing helper starts");
    let (_, spec, _) = setup("cursor-healthy");
    let mut healthy = factory.start(spec).await.expect("healthy helper starts");
    assert!(matches!(
        crashing.session.start_turn(input("crash"), &settings).await,
        TurnStartResult::Accepted { .. }
    ));
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), crashing.events.recv())
            .await
            .expect("crash timeout")
            .expect("crash event stream");
        if matches!(event, EngineEvent::Exited { .. }) {
            break;
        }
        assert!(
            !matches!(
                event,
                EngineEvent::TurnFinished {
                    outcome: TurnOutcome::Done,
                    ..
                }
            ),
            "crashing turn completed"
        );
    }
    assert!(matches!(
        healthy.session.start_turn(input("hello"), &settings).await,
        TurnStartResult::Accepted { .. }
    ));
    let mut message = false;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), healthy.events.recv())
            .await
            .expect("healthy timeout")
            .expect("healthy event stream");
        match event {
            EngineEvent::ItemCompleted { item, .. } => {
                if let TurnItemBody::AssistantMessage { text, .. } = &item.body {
                    assert_eq!(text, "hello world");
                    message = true;
                }
            }
            EngineEvent::TurnFinished { outcome, .. } => {
                assert!(matches!(outcome, TurnOutcome::Done), "{outcome:?}");
                break;
            }
            EngineEvent::Exited { reason } => panic!("healthy helper exited: {reason}"),
            _ => {}
        }
    }
    assert!(message, "healthy session must produce its message");
    healthy.session.shutdown().await;
}

#[tokio::test]
async fn cursor_set_config_reaches_next_send() {
    let (factory, spec, mut settings) = setup("cursor-switch-model");
    let mut handle = factory.start(spec).await.expect("helper starts");
    let original = settings.clone();
    settings.model_selection.model = "new-model".into();
    handle
        .session
        .set_config(&settings)
        .await
        .expect("set model");
    assert!(matches!(
        handle
            .session
            .start_turn(input("switch-model"), &original)
            .await,
        TurnStartResult::Accepted { .. }
    ));
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream");
        match event {
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            } => break,
            EngineEvent::Exited { reason } => panic!("helper exited: {reason}"),
            _ => {}
        }
    }
    handle.session.shutdown().await;
}

/// Minimal local HTTP/1.1 mock for Cursor `/v1/me` and `/v1/models` (no external network).
async fn spawn_mock_cursor_api(
    expected_tokens: Vec<String>,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock cursor api");
    let addr = listener.local_addr().expect("mock addr");
    let handle = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let tokens = expected_tokens.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = match stream.read(&mut buf).await {
                    Ok(n) if n > 0 => n,
                    _ => return,
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("");
                let auth_header = req
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("authorization")
                            .then(|| v.trim().to_string())
                    })
                    .unwrap_or_default();
                let authorized = tokens
                    .iter()
                    .any(|token| auth_header == format!("Bearer {token}"));
                let (status, body) = if !authorized {
                    (
                        "401 Unauthorized",
                        r#"{"error":{"code":"unauthorized","message":"invalid"}}"#,
                    )
                } else if path == "/v1/me" {
                    (
                        "200 OK",
                        r#"{"apiKeyName":"GOAT - Cursor","createdAt":"2026-11-30T00:00:00Z","userEmail":"rust-oauth@example.com"}"#,
                    )
                } else if path == "/v1/models" {
                    (
                        "200 OK",
                        r#"{"items":[{"id":"cursor-fast-model","displayName":"Cursor Fast Model"}]}"#,
                    )
                } else {
                    ("404 Not Found", r#"{}"#)
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}"), handle)
}

fn auth_factory(data_dir: PathBuf, extra_env: &[(&str, &str)]) -> HelperFactory {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let node = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .expect("resolve node");
    assert!(node.status.success(), "node executable must resolve");
    let node = String::from_utf8(node.stdout).expect("node path");
    let node_dir = std::path::Path::new(node.trim())
        .parent()
        .expect("node directory");
    let mut paths = vec![node_dir.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(paths).expect("test PATH");
    let mut launch = HelperLaunch::new("node", root.join("apps/engine-helper/src/main.ts"))
        .with_env("PATH", path)
        .with_env(
            "GOAT2_ENGINE_HELPER_SDK_CURSOR",
            root.join("apps/engine-helper/test/fakes/cursor-sdk.ts"),
        )
        .with_env("HOME", "/nonexistent")
        .with_env("CURSOR_API_KEY", "");
    for (k, v) in extra_env {
        launch = launch.with_env(*k, *v);
    }
    HelperFactory::new(EngineDriver::Cursor, launch)
        .expect("cursor factory")
        .with_data_dir(data_dir)
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "goat2-cursor-auth-test-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[tokio::test]
async fn cursor_auth_browser_oauth_probe_and_logout_flow() {
    let dir = temp_test_dir("oauth");
    let secret = "rust-oauth-secret-key-999";
    let (backend, server) = spawn_mock_cursor_api(vec![secret.to_owned()]).await;
    let factory = auth_factory(
        dir.clone(),
        &[
            ("CURSOR_BACKEND_URL", &backend),
            ("GOAT_TEST_AUTH_KEY", secret),
            (
                "GOAT_TEST_AUTH_URL",
                "https://cursor.com/loginDeepControl?challenge=rust-test",
            ),
        ],
    );

    assert!(factory.setup().can_authenticate);
    assert!(!factory.setup().can_install);

    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };

    // 1. Advertises browser auth method
    let methods = factory.auth_methods(&target).await.expect("auth_methods");
    assert_eq!(methods.len(), 1);
    assert_eq!(methods[0].id, "browser");
    assert_eq!(methods[0].name, "Sign in with Cursor");
    assert_eq!(methods[0].r#type, ProviderAuthMethodType::Agent);

    // 2. Before sign-in, probe reports unauthenticated
    let before = factory.probe_instance(&target).await.expect("probe before");
    assert_eq!(before.status, ServerProviderState::Error);
    assert_eq!(
        before.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    assert!(before.models.is_empty());

    // 3. auth_start streams Waiting (with browser URL) -> Verifying -> Succeeded
    let (tx, mut rx) = mpsc::unbounded_channel();
    let initial = factory
        .auth_start(&target, Some("browser".into()), tx)
        .await
        .expect("auth_start");
    assert_eq!(initial.phase, ProviderAuthPhase::Starting);
    assert!(initial.flow_id.is_some());

    let mut saw_browser_url = false;
    let mut saw_verifying = false;
    let mut saw_succeeded = false;
    while let Some(state) = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("auth update timeout")
    {
        let serialized = serde_json::to_string(&state).unwrap();
        assert!(
            !serialized.contains(secret),
            "secret leaked into auth state"
        );
        match state.phase {
            ProviderAuthPhase::Waiting => {
                assert_eq!(
                    state.authorization_url.as_deref(),
                    Some("https://cursor.com/loginDeepControl?challenge=rust-test")
                );
                assert!(matches!(
                    state.interaction,
                    Some(Some(ProviderAuthInteraction::Browser { ref url, requires_consent: false, .. }))
                        if url == "https://cursor.com/loginDeepControl?challenge=rust-test"
                ));
                saw_browser_url = true;
            }
            ProviderAuthPhase::Verifying => saw_verifying = true,
            ProviderAuthPhase::Succeeded => {
                saw_succeeded = true;
                break;
            }
            ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled => {
                panic!("unexpected terminal auth state: {state:?}");
            }
            _ => {}
        }
    }
    assert!(saw_browser_url && saw_verifying && saw_succeeded);

    // 4. Subsequent probe uses saved OAuth credential and returns Ready + models
    let after = factory.probe_instance(&target).await.expect("probe after");
    assert_eq!(after.status, ServerProviderState::Ready);
    assert_eq!(after.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(after.auth.auth_type.as_deref(), Some("browser"));
    assert_eq!(after.auth.can_logout, Some(true));
    assert_eq!(after.auth.email.as_deref(), Some("rust-oauth@example.com"));
    assert_eq!(after.models.len(), 1);
    assert_eq!(after.models[0].slug, "cursor-fast-model");
    assert!(!serde_json::to_string(&after).unwrap().contains(secret));

    // 5. Logout removes stored credential and probe goes back to Unauthenticated
    let logged_out = factory.auth_logout(&target).await.expect("auth_logout");
    assert_eq!(logged_out.phase, ProviderAuthPhase::Idle);
    let post_logout = factory
        .probe_instance(&target)
        .await
        .expect("probe post logout");
    assert_eq!(
        post_logout.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    assert!(post_logout.models.is_empty());

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn cursor_auth_cancel_stops_flow_without_saving_credential() {
    let dir = temp_test_dir("cancel");
    let secret = "cancelled-oauth-secret-key";
    let (backend, server) = spawn_mock_cursor_api(vec![secret.to_owned()]).await;
    let factory = auth_factory(
        dir.clone(),
        &[
            ("CURSOR_BACKEND_URL", &backend),
            ("GOAT_TEST_AUTH_MODE", "late-after-cancel"),
            ("GOAT_TEST_AUTH_KEY", secret),
        ],
    );
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };

    let (tx, mut rx) = mpsc::unbounded_channel();
    let initial = factory
        .auth_start(&target, Some("browser".into()), tx)
        .await
        .expect("auth_start");
    let flow_id = initial.flow_id.clone().expect("flow_id");

    // Wait until the login flow has reached Waiting before cancelling
    loop {
        let state = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("wait timeout")
            .expect("channel open");
        if state.phase == ProviderAuthPhase::Waiting {
            break;
        }
    }

    let cancelled = factory
        .auth_cancel(&target, &flow_id)
        .await
        .expect("auth_cancel");
    assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);

    // Stored credential must not exist after cancel
    let probe = factory.probe_instance(&target).await.expect("probe");
    assert_eq!(probe.auth.status, ServerProviderAuthStatus::Unauthenticated);
    assert!(!serde_json::to_string(&cancelled).unwrap().contains(secret));

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn cursor_probe_env_precedence_and_keychain_fallback_and_redaction() {
    let dir = temp_test_dir("precedence");
    let env_secret = "rust-env-secret-111";
    let keychain_secret = "rust-keychain-secret-222";
    let (backend, server) =
        spawn_mock_cursor_api(vec![env_secret.to_owned(), keychain_secret.to_owned()]).await;

    // 1. Keychain fallback when no env key and no stored credential
    let kc_factory = auth_factory(
        dir.clone(),
        &[
            ("CURSOR_BACKEND_URL", &backend),
            ("GOAT_TEST_KEYCHAIN_TOKEN", keychain_secret),
        ],
    );
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let kc_probe = kc_factory
        .probe_instance(&target)
        .await
        .expect("keychain probe");
    assert_eq!(kc_probe.status, ServerProviderState::Ready);
    assert_eq!(
        kc_probe.auth.status,
        ServerProviderAuthStatus::Authenticated
    );
    assert_eq!(kc_probe.auth.auth_type.as_deref(), Some("keychain"));
    assert_eq!(kc_probe.auth.can_logout, Some(false));
    assert_eq!(kc_probe.models[0].slug, "cursor-fast-model");
    assert!(
        !serde_json::to_string(&kc_probe)
            .unwrap()
            .contains(keychain_secret)
    );

    // 2. CURSOR_API_KEY env outranks Keychain
    let mut env = BTreeMap::new();
    env.insert("CURSOR_API_KEY".to_owned(), env_secret.to_owned());
    let env_target = ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor"),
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
    let env_probe = kc_factory
        .probe_instance(&env_target)
        .await
        .expect("env probe");
    assert_eq!(env_probe.status, ServerProviderState::Ready);
    assert_eq!(env_probe.auth.auth_type.as_deref(), Some("api-key"));
    assert_eq!(env_probe.auth.can_logout, Some(false));
    assert!(
        !serde_json::to_string(&env_probe)
            .unwrap()
            .contains(env_secret)
    );

    // 3. Auth failure with secret never leaks secret in state or errors
    let fail_secret = "sk-fail-never-leak-777";
    let fail_factory = auth_factory(
        dir.clone(),
        &[
            ("CURSOR_BACKEND_URL", &backend),
            ("GOAT_TEST_AUTH_MODE", "fail-secret"),
            ("GOAT_TEST_AUTH_KEY", fail_secret),
        ],
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _ = fail_factory
        .auth_start(&target, Some("browser".into()), tx)
        .await
        .expect("auth_start");
    let mut failed_msg = String::new();
    while let Some(state) = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("fail timeout")
    {
        let json = serde_json::to_string(&state).unwrap();
        assert!(!json.contains(fail_secret));
        if state.phase == ProviderAuthPhase::Failed {
            failed_msg = state.message.unwrap_or_default();
            break;
        }
    }
    assert!(failed_msg.contains("timed out") || failed_msg.contains("failed"));
    assert!(!failed_msg.contains(fail_secret));

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn dropping_helper_factory_cancels_active_auth_flow_and_closes_updates() {
    let dir = temp_test_dir("drop");
    let (backend, server) = spawn_mock_cursor_api(Vec::new()).await;
    let factory = auth_factory(
        dir.clone(),
        &[
            ("CURSOR_BACKEND_URL", &backend),
            ("GOAT_TEST_AUTH_MODE", "hold"),
        ],
    );
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };

    let (tx, mut rx) = mpsc::unbounded_channel();
    let _ = factory
        .auth_start(&target, Some("browser".into()), tx)
        .await
        .expect("auth_start");

    // Wait until helper is live and holding in Waiting
    loop {
        let state = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("waiting timeout")
            .expect("updates open");
        if state.phase == ProviderAuthPhase::Waiting {
            break;
        }
    }

    // Dropping HelperFactory must cancel and kill active flows (no Arc cycle leak)
    drop(factory);

    let terminal = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("drop cancel timeout")
        .expect("cancelled state");
    assert_eq!(terminal.phase, ProviderAuthPhase::Cancelled);
    // Sender must be dropped after terminal phase
    let closed = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("channel close timeout");
    assert!(closed.is_none());

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn second_auth_start_cancels_previous_flow_before_starting_replacement() {
    let dir = temp_test_dir("replace");
    let secret = "replacement-secret-key-456";
    let (backend, server) = spawn_mock_cursor_api(vec![secret.to_owned()]).await;
    let factory = auth_factory(
        dir.clone(),
        &[
            ("CURSOR_BACKEND_URL", &backend),
            ("GOAT_TEST_AUTH_MODE", "hold"),
        ],
    );
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };

    let (tx1, mut rx1) = mpsc::unbounded_channel();
    let first = factory
        .auth_start(&target, Some("browser".into()), tx1)
        .await
        .expect("first auth_start");
    loop {
        let state = tokio::time::timeout(Duration::from_secs(10), rx1.recv())
            .await
            .expect("first wait timeout")
            .expect("first open");
        if state.phase == ProviderAuthPhase::Waiting {
            break;
        }
    }

    // Second start replaces first cleanly
    let mut env = BTreeMap::new();
    env.insert("GOAT_TEST_AUTH_MODE".to_owned(), "succeed".to_owned());
    env.insert("GOAT_TEST_AUTH_KEY".to_owned(), secret.to_owned());
    let target2 = ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor"),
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
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    let second = factory
        .auth_start(&target2, Some("browser".into()), tx2)
        .await
        .expect("second auth_start");
    assert_ne!(first.flow_id, second.flow_id);

    // First flow must be cancelled and closed
    let first_end = tokio::time::timeout(Duration::from_secs(5), rx1.recv())
        .await
        .expect("first cancel timeout")
        .expect("first cancelled state");
    assert_eq!(first_end.phase, ProviderAuthPhase::Cancelled);
    assert!(
        tokio::time::timeout(Duration::from_secs(5), rx1.recv())
            .await
            .expect("first close timeout")
            .is_none()
    );

    // Second flow must complete cleanly
    let mut succeeded = false;
    while let Some(state) = tokio::time::timeout(Duration::from_secs(10), rx2.recv())
        .await
        .expect("second flow timeout")
    {
        if state.phase == ProviderAuthPhase::Succeeded {
            succeeded = true;
            break;
        }
    }
    assert!(succeeded);

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The probe's skills and slash commands (v1 provider-cursor skills.ts:227-294, status.ts:61-74,
/// driver.ts:451-470 @916b5ccc1b2): /compact always, skills only for a folder, from its project roots
/// and the instance's home. The backend port refuses connections, so no Cursor request leaves.
#[tokio::test]
async fn cursor_probe_catalog_lists_compact_and_a_folders_skills() {
    use goat2_engine_sdk::catalog::ProbeCatalogUpdate;
    let dir = temp_test_dir("catalog");
    let (project, home) = (dir.join("project"), dir.join("home"));
    for (root, relative) in [
        (&project, ".cursor/skills/alpha"),
        (&home, ".claude/skills/beta"),
    ] {
        std::fs::create_dir_all(root.join(relative)).unwrap();
        std::fs::write(
            root.join(relative).join("SKILL.md"),
            "---\ndescription: d\n---\n",
        )
        .unwrap();
    }
    let (factory, _, _) = setup("cursor-catalog");
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor"),
        launch: Some(LaunchSpec {
            binary: None,
            args: vec![],
            env: [
                ("HOME".to_owned(), home.display().to_string()),
                (
                    "CURSOR_BACKEND_URL".to_owned(),
                    "http://127.0.0.1:9".to_owned(),
                ),
            ]
            .into_iter()
            .collect(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let names = |update: ProbeCatalogUpdate| match update {
        ProbeCatalogUpdate::Listed(catalog) => (
            catalog
                .skills
                .into_iter()
                .map(|skill| (skill.name, skill.scope))
                .collect::<Vec<_>>(),
            catalog
                .slash_commands
                .into_iter()
                .map(|command| command.name)
                .collect::<Vec<_>>(),
        ),
        other => panic!("{other:?}"),
    };
    let (_, machine) = factory
        .probe_instance_with_catalog(&target, None)
        .await
        .expect("machine probe");
    assert_eq!(names(machine), (vec![], vec!["compact".to_owned()]));
    let (_, folder) = factory
        .probe_instance_with_catalog(&target, Some(&project))
        .await
        .expect("folder probe");
    assert_eq!(
        names(folder),
        (
            vec![
                ("alpha".to_owned(), Some("project".to_owned())),
                ("beta".to_owned(), Some("user".to_owned()))
            ],
            vec!["compact".to_owned()]
        )
    );
    let _ = std::fs::remove_dir_all(&dir);
}
