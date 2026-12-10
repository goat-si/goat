//! GOAT's stored Cursor browser sign-in (written by the engine helper, crate::stored_sign_in) keeps
//! working on the native driver: sessions and probe commands get its key as CURSOR_API_KEY, the probe
//! reports the browser sign-in, an API key wins over it, and sign-out removes it.
use goat2_contracts::{
    EngineConfig, ModelSelection, ProviderAuthSource, RuntimeMode, ServerProviderAuthStatus,
};
use goat2_engine_api::{EngineFactory, LaunchSpec, McpEndpoint, ProviderTarget, SessionSpec};
use goat2_engine_cursor::factory::CursorFactory;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FAKE: &str = env!("CARGO_BIN_EXE_goat2-fake-cursor-acp");

fn target(log: &Path, env: &[(&str, &str)]) -> ProviderTarget {
    let mut vars: BTreeMap<String, String> = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    vars.insert("FAKE_CURSOR_LOG".into(), log.to_string_lossy().into_owned());
    ProviderTarget {
        instance_id: "cursor".into(),
        launch: Some(LaunchSpec {
            binary: Some(FAKE.into()),
            args: vec![],
            env: vars,
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

/// The helper's sign-in file for instance "cursor" under `data`.
fn store(data: &Path) -> PathBuf {
    let file = data.join("provider-auth/cursor/cursor.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        json!({"version":1, "backendUrl":"https://api2.cursor.sh", "apiKey":"stored-key",
            "createdAtMs":1, "email":"stored@example.test"})
        .to_string(),
    )
    .unwrap();
    file
}

fn factory(data: &Path) -> CursorFactory {
    CursorFactory::new(None)
        .with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            "/goat2-test/bin/goat2-acp-mcp-bridge",
            Vec::<String>::new(),
        ))
        .with_data_dir(data.to_path_buf())
}

/// The CURSOR_API_KEY each fixture process saw, by its first argument.
fn keys(log: &Path) -> Vec<(String, Value)> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|line| {
            let argv = line.get("argv")?.as_array()?.clone();
            let first = argv
                .first()
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            Some((first, line["apiKey"].clone()))
        })
        .collect()
}

#[tokio::test]
async fn rejected_credentials_stop_model_discovery() {
    let dir = tempfile::tempdir().unwrap();
    store(dir.path());
    let factory = factory(dir.path());
    for (key, expected, action) in [
        ("", "stored-key", "Sign in again"),
        ("own-key", "own-key", "Replace CURSOR_API_KEY"),
    ] {
        let log = dir.path().join(format!("requests-{expected}.jsonl"));
        let target = target(
            &log,
            &[("FAKE_CURSOR_SCENARIO", "auth"), ("CURSOR_API_KEY", key)],
        );
        let probe = factory.probe_instance(&target).await.unwrap();
        let sent = keys(&log);
        assert!(
            sent.iter()
                .any(|(cmd, value)| cmd == "status" && value == expected)
        );
        assert_eq!(probe.auth.status, ServerProviderAuthStatus::Unauthenticated);
        assert!(probe.message.unwrap().contains(action));
        assert!(!sent.iter().any(|(cmd, _)| cmd == "--list-models"));
    }
}

#[tokio::test]
async fn a_stored_sign_in_serves_sessions_probes_and_is_signed_out() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let file = store(&data);
    let log = dir.path().join("requests.jsonl");
    let target = target(&log, &[]);
    let factory = factory(&data);

    let probe = factory.probe_instance(&target).await.unwrap();
    assert_eq!(probe.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(
        probe.auth.source,
        Some(ProviderAuthSource::SubscriptionOauth)
    );
    assert_eq!(probe.auth.auth_type.as_deref(), Some("browser"));
    assert_eq!(probe.auth.label.as_deref(), Some("Cursor account"));
    assert_eq!(probe.auth.email.as_deref(), Some("stored@example.test"));
    assert_eq!(probe.auth.can_logout, Some(true));

    let mut handle = factory
        .start(SessionSpec {
            instance: Some(target.clone()),
            ..SessionSpec::new(
                "t".into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "cursor".into(),
                    model_selection: ModelSelection {
                        instance_id: "cursor".into(),
                        model: "test-model".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().to_string_lossy().into_owned(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:9/mcp".into(),
                    bearer_token: "fake".into(),
                },
            )
        })
        .await
        .expect("start");
    handle.session.shutdown().await;
    while handle.events.try_recv().is_ok() {}

    let seen = keys(&log);
    for command in ["status", "--list-models", "--disable-auto-update"] {
        assert!(
            seen.iter()
                .any(|(first, key)| first == command && key == "stored-key"),
            "{command}: {seen:?}"
        );
    }
    assert!(
        seen.iter()
            .any(|(first, key)| first == "--version" && key.is_null()),
        "{seen:?}"
    );

    factory.auth_logout(&target).await.unwrap();
    assert!(!file.exists());
    let probe = factory.probe_instance(&target).await.unwrap();
    assert_eq!(probe.auth.email.as_deref(), Some("test@example.test"));
}

#[tokio::test]
async fn an_api_key_wins_over_the_stored_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let file = store(&data);
    let log = dir.path().join("requests.jsonl");
    let target = target(&log, &[("CURSOR_API_KEY", "own-key")]);
    let factory = factory(&data);
    let probe = factory.probe_instance(&target).await.unwrap();
    assert_eq!(probe.auth.auth_type.as_deref(), Some("api-key"));
    assert_eq!(probe.auth.can_logout, Some(false));
    assert!(
        keys(&log).iter().all(|(_, key)| key == "own-key"),
        "{:?}",
        keys(&log)
    );
    assert!(factory.auth_logout(&target).await.is_err());
    assert!(file.exists());
}

#[tokio::test]
async fn a_sign_in_for_another_backend_is_not_used() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    store(&data);
    let log = dir.path().join("requests.jsonl");
    let target = target(
        &log,
        &[("CURSOR_BACKEND_URL", "https://staging.example.test")],
    );
    let probe = factory(&data).probe_instance(&target).await.unwrap();
    assert_ne!(probe.auth.email.as_deref(), Some("stored@example.test"));
    assert!(
        keys(&log).iter().all(|(_, key)| key.is_null()),
        "{:?}",
        keys(&log)
    );
}
