//! Smoke test against the real installed codex (0.167.0), driven through [CodexEngineFactory] with
//! production defaults. Ignored by default: it signs in with the local Codex account and makes a
//! few small model calls.
//!
//! cargo test -p goat2-engine-codex --test real_codex -- --ignored --nocapture
//! (GOAT2_SMOKE_MODEL overrides the model, default gpt-6-luna.)

use std::time::Duration;

use goat2_contracts::{
    EngineConfig, InputId, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId, TurnItemBody,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, McpEndpoint, SessionSpec, SteerResult,
    TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::json;

const WAIT: Duration = Duration::from_secs(180);

fn model() -> String {
    std::env::var("GOAT2_SMOKE_MODEL").unwrap_or_else(|_| "gpt-6-luna".into())
}

fn selection() -> ModelSelection {
    serde_json::from_value(json!({
        "instanceId": "codex",
        "model": model(),
        "options": [{"id": "reasoningEffort", "value": "low"}]
    }))
    .expect("model selection")
}

fn spec(cwd: &std::path::Path, resume: Option<goat2_contracts::EngineRef>) -> SessionSpec {
    SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: ThreadId::new("goat-smoke-thread"),
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: selection(),
            runtime_mode: RuntimeMode::AutoAcceptEdits,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        resume,
        // Nothing listens here; Codex reports the GOAT MCP server as failed, the turn still runs.
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "smoketoken0123456789".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        prompt_suggestions: false,
        vault_fence: None,
        skills: Default::default(),
    }
}

fn settings() -> TurnSettings {
    TurnSettings::new(selection(), RuntimeMode::AutoAcceptEdits)
}

fn input(id: &str, text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::new(id),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

async fn turn(h: &EngineHandle, id: &str, text: &str) -> String {
    match h.session.start_turn(input(id, text), &settings()).await {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("turn not accepted: {other:?}"),
    }
}

/// Collect events until the turn finishes. Requests are unexpected in auto-accept-edits mode.
async fn until_finished(h: &mut EngineHandle) -> Vec<EngineEvent> {
    let deadline = tokio::time::Instant::now() + WAIT;
    let mut events = Vec::new();
    loop {
        let event = tokio::time::timeout_at(deadline, h.events.recv())
            .await
            .expect("turn finished in time")
            .expect("event stream open");
        match &event {
            EngineEvent::Exited { reason } => panic!("codex exited: {reason}"),
            EngineEvent::RequestOpened { summary, .. } => panic!("unexpected request: {summary}"),
            _ => {}
        }
        let done = matches!(event, EngineEvent::TurnFinished { .. });
        events.push(event);
        if done {
            return events;
        }
    }
}

fn answer(events: &[EngineEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn outcome(events: &[EngineEvent]) -> TurnOutcome {
    match events.last() {
        Some(EngineEvent::TurnFinished { outcome, .. }) => outcome.clone(),
        other => panic!("no turn end: {other:?}"),
    }
}

#[cfg(unix)]
fn group_alive(pgid: i32) -> bool {
    // SAFETY: signal 0 only checks that the group exists.
    unsafe { libc::kill(-pgid, 0) == 0 }
}

#[cfg(unix)]
fn nice_of(pid: i32) -> i32 {
    let out = std::process::Command::new("ps")
        .args(["-o", "nice=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("nice value")
}

#[tokio::test]
#[ignore = "runs the real installed codex with the local account"]
async fn real_codex_smoke() {
    let cwd = std::env::temp_dir().join(format!("goat2-codex-smoke-{}", std::process::id()));
    std::fs::create_dir_all(&cwd).expect("cwd");
    let factory = CodexEngineFactory::new(CodexEngineOptions::default());

    // Start, one plain turn.
    let mut h = factory.start(spec(&cwd, None)).await.expect("start codex");
    let pgid = h.session.process_group_id();
    #[cfg(unix)]
    {
        let pgid = pgid.expect("process group id");
        assert!(group_alive(pgid));
        assert_eq!(nice_of(pgid), 10, "codex app-server runs under nice 10");
        assert!(h.session.group_rss_bytes().is_some_and(|rss| rss > 0));
    }
    let t1 = turn(&h, "smoke-1", "Reply with exactly: GOAT2-OK").await;
    let events = until_finished(&mut h).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::TextDelta { .. })),
        "text streamed live"
    );
    assert!(
        answer(&events).contains("GOAT2-OK"),
        "answer: {}",
        answer(&events)
    );
    assert_eq!(outcome(&events), TurnOutcome::Done);
    eprintln!(
        "smoke: turn {t1} done, pgid {pgid:?}, rss {:?}",
        h.session.group_rss_bytes()
    );

    // Steer a running turn.
    let t2 = turn(
        &h,
        "smoke-2",
        "Run the shell command `sleep 5` exactly once, then reply with exactly: DONE",
    )
    .await;
    let steered = h
        .session
        .steer(
            &t2,
            input("smoke-3", "After that, reply with exactly: DONE STEERED"),
        )
        .await;
    assert_eq!(steered, SteerResult::Accepted);
    let events = until_finished(&mut h).await;
    assert_eq!(outcome(&events), TurnOutcome::Done);
    assert!(
        answer(&events).contains("STEERED"),
        "answer: {}",
        answer(&events)
    );

    // Interrupt a running turn.
    let t3 = turn(
        &h,
        "smoke-4",
        "Run the shell command `sleep 30` exactly once, then reply with exactly: DONE",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(2000)).await;
    h.session.interrupt(&t3).await.expect("interrupt");
    let events = until_finished(&mut h).await;
    assert_eq!(outcome(&events), TurnOutcome::Interrupted);

    // Shutdown kills the whole group.
    let engine_ref = h.engine_ref.clone();
    h.session.shutdown().await;
    #[cfg(unix)]
    {
        let pgid = pgid.expect("process group id");
        for _ in 0..50 {
            if !group_alive(pgid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            !group_alive(pgid),
            "process group {pgid} gone after shutdown"
        );
    }

    // Resume the thread on a fresh process.
    let mut h = factory
        .start(spec(&cwd, Some(engine_ref.clone())))
        .await
        .expect("resume codex");
    assert_eq!(h.engine_ref.id, engine_ref.id, "same Codex thread");
    turn(&h, "smoke-5", "Reply with exactly: RESUMED").await;
    let events = until_finished(&mut h).await;
    assert!(
        answer(&events).contains("RESUMED"),
        "answer: {}",
        answer(&events)
    );
    h.session.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
#[ignore = "runs the real installed codex with the local account"]
async fn real_codex_probe() {
    let factory = CodexEngineFactory::new(CodexEngineOptions::default());
    let started = std::time::Instant::now();
    let probe = factory.probe().await.expect("probe");
    eprintln!(
        "probe in {:?}: status {:?}, version {:?}, auth {:?}/{:?}, {} models, default {:?}, message {:?}",
        started.elapsed(),
        probe.status,
        probe.version,
        probe.auth.status,
        probe.auth.auth_type,
        probe.models.len(),
        probe
            .models
            .iter()
            .find(|m| m.is_default == Some(true))
            .map(|m| &m.slug),
        probe.message
    );
    assert!(probe.installed);
    assert_eq!(probe.cli, Some(goat2_contracts::ServerProviderCli::Present));
    assert_eq!(probe.version.as_deref(), Some("0.167.0"));
    assert!(
        probe
            .binary_path
            .as_deref()
            .is_some_and(|p| p.ends_with("/codex"))
    );
    assert_eq!(probe.status, goat2_contracts::ServerProviderState::Ready);
    assert_eq!(
        probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Authenticated
    );
    assert!(!probe.models.is_empty(), "codex lists its models");
    assert_eq!(
        probe
            .models
            .iter()
            .filter(|m| m.is_default == Some(true))
            .count(),
        1
    );
    assert!(probe.models.iter().all(|m| {
        m.capabilities
            .as_ref()
            .and_then(|c| c.option_descriptors.as_ref())
            .is_some()
    }));
    assert!(goat2_engine_codex::probe::parse_rfc3339_ms(&probe.checked_at).is_some());
}

/// A second instance with no sign-in of its own, in an overlay over a temporary shared home (the
/// person's ~/.codex is not touched): the real Codex accepts the overlay CODEX_HOME and the
/// bundled-marketplace override and reports the missing login.
#[cfg(unix)]
#[tokio::test]
#[ignore = "runs the real installed codex"]
async fn real_codex_instance_probe_in_an_empty_overlay() {
    let root = std::env::temp_dir().join(format!("goat2-real-overlay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("shared")).unwrap();
    std::fs::create_dir_all(root.join("instance")).unwrap();
    let target = goat2_engine_api::ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("codex_2"),
        launch: None,
        home: Some(root.join("instance")),
        shared_home: Some(root.join("shared")),
        server_url: None,
        server_password: None,
    };
    let probe = CodexEngineFactory::new(CodexEngineOptions::default())
        .probe_instance(&target)
        .await
        .expect("probe");
    eprintln!(
        "instance probe: status {:?}, version {:?}, auth {:?}, message {:?}",
        probe.status, probe.version, probe.auth.status, probe.message
    );
    assert_eq!(probe.version.as_deref(), Some("0.167.0"));
    assert_eq!(
        probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Unauthenticated
    );
    assert!(
        std::fs::symlink_metadata(root.join("instance/sessions"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let message = probe.message.unwrap_or_default();
    assert!(
        !message.contains(root.join("instance").to_str().unwrap()),
        "{message}"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// goat-si/goat2-releases#2 with the real Codex on Windows, in temporary homes (the person's ~/.codex
/// is not touched and nothing signs in): two accounts are checked at the same time, again and again,
/// the second one can start its sign-in, and only the shared home holds databases.
#[cfg(windows)]
#[tokio::test]
#[ignore = "runs the real installed codex"]
async fn real_codex_runs_a_second_account_on_windows() {
    use goat2_contracts::{ProviderAuthPhase, ServerProviderAuthStatus};
    let root = tempfile::tempdir().unwrap();
    let (shared, second) = (root.path().join("shared"), root.path().join("second"));
    let account = |id: &str, home: Option<&std::path::Path>| goat2_engine_api::ProviderTarget {
        instance_id: ProviderInstanceId::new(id),
        launch: None,
        home: home.map(std::path::Path::to_path_buf),
        shared_home: Some(shared.clone()),
        server_url: None,
        server_password: None,
    };
    let (first, other) = (account("codex", None), account("codex_2", Some(&second)));
    let factory = CodexEngineFactory::new(CodexEngineOptions::default());
    std::fs::create_dir_all(&shared).unwrap();
    for round in 0..3 {
        // The second account goes first once: it must not make databases of its own.
        if round == 0 {
            factory.probe_instance(&other).await.expect("second alone");
        }
        let (a, b) = tokio::join!(
            factory.probe_instance(&first),
            factory.probe_instance(&other)
        );
        for checked in [a.expect("first"), b.expect("second")] {
            eprintln!(
                "round {round}: version {:?}, auth {:?}",
                checked.version, checked.auth.status
            );
            assert_eq!(
                checked.auth.status,
                ServerProviderAuthStatus::Unauthenticated,
                "{:?}",
                checked.message
            );
        }
        let databases = |home: &std::path::Path| {
            let entries = std::fs::read_dir(home).unwrap();
            let names = entries.map(|e| e.unwrap().file_name().into_string().unwrap());
            names
                .filter(|name| name.contains(".sqlite") && !name.ends_with(".lock"))
                .count()
        };
        assert!(databases(&shared) > 0);
        assert_eq!(databases(&second), 0);
    }

    let (tx, mut updates) = tokio::sync::mpsc::unbounded_channel();
    let started = factory
        .auth_start(&other, Some("chatgpt".into()), tx)
        .await
        .expect("sign-in starts");
    let waiting = tokio::time::timeout(Duration::from_secs(30), updates.recv())
        .await
        .expect("waiting in time")
        .expect("a waiting state");
    assert_eq!(
        waiting.phase,
        ProviderAuthPhase::Waiting,
        "{:?}",
        waiting.message
    );
    let flow = started.flow_id.clone().unwrap();
    let cancelled = factory.auth_cancel(&other, &flow).await.expect("cancel");
    assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
    assert!(!shared.join("auth.json").exists() && !second.join("auth.json").exists());
}

/// Codex's own login, started and cancelled for real in a temporary overlay home (the person's
/// ~/.codex is not touched and nothing signs in): the browser and device-code answers are what
/// the driver reads, and cancel ends the flow.
#[cfg(unix)]
#[tokio::test]
#[ignore = "runs the real installed codex"]
async fn real_codex_sign_in_starts_and_cancels() {
    use goat2_contracts::{ProviderAuthInteraction, ProviderAuthPhase};
    let root = std::env::temp_dir().join(format!("goat2-real-auth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("shared")).unwrap();
    std::fs::create_dir_all(root.join("instance")).unwrap();
    let target = goat2_engine_api::ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("codex_2"),
        launch: None,
        home: Some(root.join("instance")),
        shared_home: Some(root.join("shared")),
        server_url: None,
        server_password: None,
    };
    let factory = CodexEngineFactory::new(CodexEngineOptions::default());
    for method in ["chatgpt", "chatgpt-device-code"] {
        let (tx, mut updates) = tokio::sync::mpsc::unbounded_channel();
        let started = factory
            .auth_start(&target, Some(method.into()), tx)
            .await
            .expect("start");
        let flow = started.flow_id.clone().unwrap();
        let waiting = tokio::time::timeout(Duration::from_secs(30), updates.recv())
            .await
            .expect("waiting in time")
            .expect("a waiting state");
        eprintln!(
            "{method}: phase {:?}, interaction {}",
            waiting.phase,
            match &waiting.interaction {
                Some(Some(ProviderAuthInteraction::Browser { .. })) => "browser",
                Some(Some(ProviderAuthInteraction::DeviceCode { .. })) => "deviceCode",
                _ => "none",
            }
        );
        assert_eq!(
            waiting.phase,
            ProviderAuthPhase::Waiting,
            "{:?}",
            waiting.message
        );
        assert!(
            waiting
                .authorization_url
                .as_deref()
                .is_some_and(|u| u.starts_with("https://")),
            "an https sign-in URL"
        );
        let cancelled = factory.auth_cancel(&target, &flow).await.expect("cancel");
        assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
        let last = tokio::time::timeout(Duration::from_secs(40), updates.recv())
            .await
            .expect("the stream ends with the terminal phase")
            .expect("a cancelled state on the stream");
        assert_eq!(last.phase, ProviderAuthPhase::Cancelled);
        assert!(
            tokio::time::timeout(Duration::from_secs(40), updates.recv())
                .await
                .expect("the flow ends")
                .is_none()
        );
    }
    assert!(
        !root.join("instance/auth.json").exists(),
        "nothing signed in"
    );
    std::fs::remove_dir_all(&root).unwrap();
}
