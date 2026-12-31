#[tokio::test]
async fn dynamic_capability_delta_injects_cua_and_screen_code_on_enable_and_preserves_on_decline() {
    use crate::api::WsHost;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::fake::FakeApp;
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{ClientFrame, LogEvent, ModelSelection, ThreadStatus};
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().to_path_buf();
    let (store, _) = LaneAStore::open(&data).unwrap();
    let store = Arc::new(store);
    let fake = FakeEngine::new(FakeScript {
        auto_finish: true,
        turn_ms: 10,
        ..FakeScript::default()
    });
    let mut opts = crate::core::HostOptions::new(data.clone(), 1, "t".into(), "/tmp".into());
    opts.memory_sample = Duration::from_secs(3600);
    opts.app_engine = Some(Arc::new(FakeApp::new()));
    let host = crate::core::Host::open(
        opts,
        store.clone(),
        Arc::new(fake.clone()),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    // Start with Computer Use disabled in settings.
    let disable_cua: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "cua-off-0",
        "clientRequestId": "cua-off-0",
        "computerUseEnabled": false
    }))
    .unwrap();
    host.command(disable_cua).await.unwrap();
    assert!(!host.settings_store().get().computer_use_enabled);

    let resp = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            interaction_mode: None,
            attachments: None,
            context_records: None,
            machine: None,
            req_id: "start-dyn".into(),
            client_request_id: "start-dyn".into(),
            kind: ThreadKind::User,
            title: Some("dyn-cap".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("first turn".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    let tid = resp.thread_id.expect("thread_id");

    let wait_attempts_and_idle = |count: usize| {
        let fake = fake.clone();
        let host = host.clone();
        let tid = tid.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let matching: Vec<Vec<String>> = fake
                        .turn_attempts()
                        .into_iter()
                        .filter(|(id, _)| id == &tid)
                        .map(|(_, texts)| texts)
                        .collect();
                    let idle = host
                        .store()
                        .card(&tid)
                        .is_some_and(|c| c.status == ThreadStatus::Idle);
                    if matching.len() >= count && idle {
                        return matching;
                    }
                    // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("timed out waiting for turn attempts and idle")
        }
    };

    let send_turn = |req_id: &str, text: &str| {
        let host = host.clone();
        let tid = tid.clone();
        let req = req_id.to_owned();
        let txt = text.to_owned();
        async move {
            let _ = crate::core::commands::ask(&host, &tid, |tx| {
                Msg::Input(
                    NewInput {
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        from: InputSource::User,
                        kind: None,
                        source: None,
                        request_hash: None,
                        mode: Some(InputMode::Followup),
                        text: txt,
                        attachments: Vec::new(),
                        context_records: Vec::new(),
                        client_request_id: req,
                        caller_run: None,
                        target_boundary: None,
                        model_override: None,
                        quoted_message: None, trigger: None,
                    },
                    tx,
                )
            })
            .await
            .unwrap();
        }
    };

    // Turn 1: computerUseEnabled=false -> session instructions omit <computer_use>,
    // GOAT_CUA_ENABLED="off", and turn 1 has no capability delta.
    let attempts = wait_attempts_and_idle(1).await;
    let prompt = fake
        .start_instructions()
        .into_iter()
        .next()
        .flatten()
        .and_then(|i| i.append_system_prompt)
        .unwrap_or_default();
    assert!(
        !prompt.contains("<computer_use>"),
        "session started with computerUseEnabled=false must omit <computer_use>: {prompt}"
    );
    assert!(prompt.contains("<screen_code>"), "{prompt}");
    let start_env: std::collections::BTreeMap<_, _> =
        fake.start_skills()[0].safe_env().into_iter().collect();
    assert_eq!(
        start_env.get("GOAT_CUA_ENABLED").map(String::as_str),
        Some("off")
    );
    assert_eq!(attempts[0][0], "first turn");

    // Toggle computerUseEnabled=true mid-thread, and make the next turn Decline first!
    let enable_cua: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "cua-on-1",
        "clientRequestId": "cua-on-1",
        "computerUseEnabled": true
    }))
    .unwrap();
    host.command(enable_cua).await.unwrap();
    assert!(host.settings_store().get().computer_use_enabled);

    fake.push_turn_result(
        &tid,
        TurnStartResult::Declined {
            reason: "transient engine busy".into(),
        },
    );
    send_turn("turn-2-declined", "please click the button").await;
    let (attempts, resend_req_id) = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let matching: Vec<Vec<String>> = fake
                .turn_attempts()
                .into_iter()
                .filter(|(id, _)| id == &tid)
                .map(|(_, texts)| texts)
                .collect();
            let open_resend = store.fold(&tid).and_then(|fold| {
                fold.open_requests
                    .into_iter()
                    .find(|r| r.request_id.as_str().starts_with("resend:"))
                    .map(|r| r.request_id)
            });
            if matching.len() >= 2
                && let Some(req_id) = open_resend
            {
                return (matching, req_id);
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting for declined turn and resend request");
    // Joined part by part, as production builds them (native separators on Windows).
    let builtin = data.join("builtin-skills");
    let expected_sc_path = builtin.join("screen-code").join("SKILL.md");
    let expected_cua_path = builtin.join("computer-use").join("SKILL.md");
    assert!(expected_sc_path.is_file());
    assert!(expected_cua_path.is_file());
    let expected_sc_hint = format!(
        "Guide: {} (read when needed or on error).",
        crate::skills::compress_path_for_prompt(&expected_sc_path)
    );
    assert!(
        attempts[1][0].contains("<goat_capability_update>"),
        "{}",
        attempts[1][0]
    );
    assert!(
        attempts[1][0].contains("<computer_use>"),
        "{}",
        attempts[1][0]
    );
    assert!(
        attempts[1][0].contains(&expected_sc_hint),
        "{}",
        attempts[1][0]
    );

    // Resend the declined turn: because the previous turn Declined, injected_caps MUST NOT
    // have advanced, so the retried turn still receives the <goat_capability_update> delta!
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "resolve-resend".into(),
        client_request_id: "resolve-resend".into(),
        thread_id: tid.clone(),
        request_id: resend_req_id,
        outcome: goat2_contracts::RequestOutcome::Resend,
        option_id: None,
        text: None,
        answers: None,
    })
    .await
    .unwrap();
    let attempts = wait_attempts_and_idle(3).await;
    assert!(
        attempts[2][0].contains("<goat_capability_update>"),
        "declined turn must preserve capability delta for retry: {}",
        attempts[2][0]
    );
    assert!(
        attempts[2][0].contains("<computer_use>"),
        "{}",
        attempts[2][0]
    );
    assert!(
        attempts[2][0].contains(&expected_sc_hint),
        "{}",
        attempts[2][0]
    );
    assert!(attempts[2][0].ends_with("please click the button"));

    // Persisted InputAccepted.text must remain clean (never mutated with capability delta).
    let persisted_texts: Vec<String> = store
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(a) => Some(a.text),
            _ => None,
        })
        .collect();
    assert!(
        persisted_texts
            .iter()
            .any(|t| t == "please click the button")
    );
    assert!(
        persisted_texts
            .iter()
            .all(|t| !t.contains("<goat_capability_update>")),
        "persisted inputs must never contain capability delta: {persisted_texts:?}"
    );

    // Turn 4 with no capability change: must NOT repeat <goat_capability_update>.
    send_turn("turn-4-steady", "steady follow up").await;
    let attempts = wait_attempts_and_idle(4).await;
    assert_eq!(attempts[3][0], "steady follow up");

    // Turn 5 after shrinking (CUA OFF): no delta emitted, and injected_caps updates on accept.
    let disable_again: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "cua-off-2",
        "clientRequestId": "cua-off-2",
        "computerUseEnabled": false
    }))
    .unwrap();
    host.command(disable_again).await.unwrap();
    send_turn("turn-5-shrunk", "cua off turn").await;
    let attempts = wait_attempts_and_idle(5).await;
    assert_eq!(attempts[4][0], "cua off turn");

    // Turn 6 after re-enabling (CUA ON again): delta is cleanly re-announced.
    let enable_again: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "cua-on-3",
        "clientRequestId": "cua-on-3",
        "computerUseEnabled": true
    }))
    .unwrap();
    host.command(enable_again).await.unwrap();
    send_turn("turn-6-reenabled", "cua back on").await;
    let attempts = wait_attempts_and_idle(6).await;
    assert!(
        attempts[5][0].contains("<goat_capability_update>"),
        "re-enabling CUA should re-announce capability delta: {}",
        attempts[5][0]
    );
    assert!(
        attempts[5][0].contains("<computer_use>"),
        "{}",
        attempts[5][0]
    );

    host.shutdown().await;
}

/// A started host with one fake claudeAgent instance; runner replaces the platform's
/// start-time sandbox probe when set.
async fn claude_code_mode_host(
    dir: &std::path::Path,
    runner: Option<crate::core::SandboxProbeRunner>,
) -> (Host, crate::engine::fake::FakeEngine) {
    use crate::engine::EngineFactory;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::collections::BTreeMap;
    use std::time::Duration;

    let (store, _) = LaneAStore::open(dir).unwrap();
    let claude = FakeEngine::new(FakeScript::default());
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [(
        "claudeAgent".to_owned(),
        Arc::new(claude.clone()) as Arc<dyn EngineFactory>,
    )]
    .into_iter()
    .collect();
    let mut opts = crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.memory_sample = Duration::from_secs(3600);
    opts.sandbox_probe_runner = runner;
    let host = crate::core::Host::open_with_factories(
        opts,
        Arc::new(store),
        factories,
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, claude)
}

/// The start-time probe runs off the request path. The timeout only guards against a hang.
async fn probe_settles(host: &Host) {
    let limit = std::time::Duration::from_secs(180);
    (tokio::time::timeout(limit, host.sandbox_probe().wait_settled()).await).expect("settles");
}

/// A sandbox test that ends with this result once it is released, or when nobody can release it.
fn sandbox_test(
    release: tokio::sync::oneshot::Receiver<()>,
    result: Result<(), String>,
) -> crate::core::SandboxProbeRunner {
    use crate::screen::win_sandbox::SandboxProbeOutcome;
    let once = std::sync::Mutex::new(Some((release, result)));
    Arc::new(move |state, _helper| {
        let (release, result) = once.lock().unwrap().take().expect("one test per host");
        Box::pin(async move {
            let test = move || async move {
                let _ = release.await;
                result
            };
            let hour = std::time::Duration::from_secs(3600);
            match state.probe_once(hour, test).await.outcome {
                SandboxProbeOutcome::Ok => Ok(()),
                SandboxProbeOutcome::Failed(reason) => Err(reason),
            }
        })
    })
}

/// Starts a claudeAgent thread and returns the system prompt its session started with.
async fn start_claude_code_mode_thread(
    host: &Host,
    claude: &crate::engine::fake::FakeEngine,
) -> String {
    let sessions = claude.start_instructions().len();
    open_claude_thread(host, "start-claude-cm").await;
    next_prompt(claude, sessions).await
}

async fn open_claude_thread(host: &Host, request: &str) {
    use crate::api::WsHost;
    use goat2_contracts::{ClientFrame, ModelSelection};

    let _resp = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            interaction_mode: None,
            attachments: None,
            context_records: None,
            machine: None,
            req_id: request.into(),
            client_request_id: request.into(),
            kind: ThreadKind::User,
            title: Some("claude-cm".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "claudeAgent".into(),
                model: "claude-sonnet-4-6".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("use code mode".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
}

/// The system prompt of the session that starts after so many others.
async fn next_prompt(claude: &crate::engine::fake::FakeEngine, sessions: usize) -> String {
    use std::time::Duration;

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(next) = claude.start_instructions().into_iter().nth(sessions) {
                return next
                    .and_then(|i| i.append_system_prompt)
                    .unwrap_or_default();
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("claude session start")
}

#[tokio::test]
async fn code_mode_skill_materializes_at_start_and_injects_pointer_for_claude_driver() {
    use std::collections::BTreeMap;

    // Windows lists code mode only after the AppContainer first-run probe passed, and the
    // probe spawns the real helper.
    #[cfg(windows)]
    crate::screen::test_support::ensure_helper();
    let dir = tempfile::tempdir().unwrap();
    let (host, claude) = claude_code_mode_host(dir.path(), None).await;
    probe_settles(&host).await;
    assert_eq!(host.sandbox_probe().gate_reason(), None);

    let prompt = start_claude_code_mode_thread(&host, &claude).await;

    let skills = claude.start_skills();
    assert_eq!(skills.len(), 1);
    let cm_path = skills[0]
        .code_mode_skill_path
        .as_ref()
        .expect("code-mode skill path materialized");
    assert!(cm_path.is_file());
    let env: BTreeMap<_, _> = skills[0].safe_env().into_iter().collect();
    assert_eq!(env["GOAT_CODE_MODE_SKILL"], "on");
    assert_eq!(env["GOAT_CODE_MODE_SKILL_PATH"], cm_path.to_string_lossy());
    assert!(prompt.contains("<code_mode>"), "{prompt}");
    let expected_cm_path = crate::skills::compress_path_for_prompt(cm_path);
    assert!(
        prompt.contains(&format!("Guide: {expected_cm_path} (when needed)."))
            || prompt.contains("Guide: [r0]/code-mode/SKILL.md (when needed)."),
        "{prompt}"
    );

    host.shutdown().await;
}

/// code-mode turned off in Settings keeps the code-mode skill and the <code_mode> block out of a
/// new session even though the provider, the probe and the sandbox would allow it.
#[tokio::test]
async fn a_disabled_code_mode_skill_keeps_code_mode_out_of_the_session_prompt() {
    #[cfg(windows)]
    crate::screen::test_support::ensure_helper();
    let dir = tempfile::tempdir().unwrap();
    let (host, claude) = claude_code_mode_host(dir.path(), None).await;
    probe_settles(&host).await;
    assert_eq!(host.sandbox_probe().gate_reason(), None);
    host.settings_store()
        .update(|s| s.disabled_built_in_skills = vec!["code-mode".to_owned()])
        .expect("settings update");

    let prompt = start_claude_code_mode_thread(&host, &claude).await;

    let skills = claude.start_skills();
    assert_eq!(skills.len(), 1);
    assert!(skills[0].code_mode_skill_path.is_none());
    assert!(!skills[0].built_in_skills.iter().any(|s| s == "code-mode"));
    assert!(!prompt.contains("<code_mode>"), "{prompt}");

    host.shutdown().await;
}

/// A sandbox_probe.json left in the data dir (what an earlier build wrote, or a forgery) does
/// not turn code mode on: the host deletes it, and the gate says pending until this start's probe
/// passes. A session that starts before waits for it, and a Stop ends that wait.
#[tokio::test]
async fn a_session_waits_for_the_sandbox_probe_which_no_forged_file_replaces() {
    use crate::screen::win_sandbox::{LEGACY_PROBE_CACHE_FILE, PROBE_PENDING_REASON};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let forged = dir.path().join(LEGACY_PROBE_CACHE_FILE);
    std::fs::write(&forged, r#"{"version":1,"sandbox":"win-appcontainer-v1"}"#).unwrap();
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let runner = sandbox_test(released, Ok(()));
    let (host, claude) = claude_code_mode_host(dir.path(), Some(runner)).await;
    assert!(!forged.exists(), "deleted at host open");
    let waits = async |sessions| {
        let started = next_prompt(&claude, sessions);
        let started = tokio::time::timeout(Duration::from_millis(500), started).await;
        assert!(started.is_err(), "started before the probe passed");
        assert_eq!(
            host.sandbox_probe().gate_reason().as_deref(),
            Some(PROBE_PENDING_REASON)
        );
    };
    open_claude_thread(&host, "stopped").await;
    waits(0).await;
    let cards = host.store().cards();
    let stopped = cards.iter().find(|c| c.kind == ThreadKind::User).unwrap();
    host.stop_thread(&stopped.id, true).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.admitted_starts() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("a stop ends the wait");

    let sessions = claude.start_instructions().len();
    open_claude_thread(&host, "waiting").await;
    waits(sessions).await;
    release.send(()).unwrap();
    assert!((next_prompt(&claude, sessions).await).contains("<code_mode>"));
    host.shutdown().await;
}

#[tokio::test]
async fn failed_sandbox_probe_keeps_code_mode_off_and_surfaces_its_reason() {
    use std::time::Duration;

    const REASON: &str = "appcontainer_verify_failed: injected";
    let (_, released) = tokio::sync::oneshot::channel::<()>();
    let runner = sandbox_test(released, Err(REASON.to_owned()));
    let dir = tempfile::tempdir().unwrap();
    let (host, claude) = claude_code_mode_host(dir.path(), Some(runner)).await;
    probe_settles(&host).await;
    assert_eq!(host.sandbox_probe().gate_reason().as_deref(), Some(REASON));

    // Code mode is not offered: no skill, no pointer, no code_mode guidance.
    let prompt = start_claude_code_mode_thread(&host, &claude).await;
    let skills = claude.start_skills();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].code_mode_skill_path, None);
    assert!(!prompt.contains("<code_mode>"), "{prompt}");

    // The reason shows on the provider row (Auto code mode note)...
    let providers = host.providers_ready(Duration::from_secs(10)).await;
    let claude_row = providers
        .iter()
        .flatten()
        .find(|p| p.instance_id.as_str() == "claudeAgent")
        .expect("claudeAgent row");
    assert_eq!(
        claude_row.code_mode_note.as_deref(),
        Some(format!("Auto (currently Off: {REASON})").as_str())
    );

    // ...and in the host diagnostics log, written right after the outcome is recorded.
    let diag = host.diagnostics().expect("host diagnostics");
    let entry = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let found = diag
                .host_log()
                .recent(50, None, Some("sandbox"))
                .into_iter()
                .find(|e| e.level == crate::diagnostics::HostLogLevel::Warn);
            if let Some(entry) = found {
                return entry;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("sandbox probe failure in the host log");
    assert_eq!(entry.fields.unwrap()["reason"], REASON);

    host.shutdown().await;
}
