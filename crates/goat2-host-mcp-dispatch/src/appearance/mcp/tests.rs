//! Tests of goat2-host-core's appearance MCP tools (theme read and update) that call McpHost on a whole Host.

use crate::HostMcp as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    AppearanceThemeSetInput, ClientFrame, CssSanitizerErrorCode, MachineColorSetInput,
    ModelSelection, RuntimeMode, ThreadId, ThreadKind,
};

use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult, WsHost};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

async fn open_test_host() -> (tempfile::TempDir, Host, FakeEngine) {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        )
    };
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let factories: std::collections::BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [(
        "codex".to_owned(),
        Arc::new(engine.clone()) as Arc<dyn crate::engine::EngineFactory>,
    )]
    .into();
    let host = Host::open_with_factories(
        opts,
        store,
        factories,
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (dir, host, engine)
}

async fn start_active_caller(
    host: &Host,
    engine: &FakeEngine,
    key: &str,
    cwd: &str,
) -> (ThreadId, Caller) {
    let id = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some(cwd.into()),
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    let start = Instant::now();
    let token = loop {
        let token = engine.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == id => Some(mcp_token),
            _ => None,
        });
        if let Some(token) = token {
            break token;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "engine never started"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        match host.mcp().caller(&grant).await {
            Ok(caller) => break caller,
            Err(_) if start.elapsed() < Duration::from_secs(30) => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("no active run: {err:?}"),
        }
    };
    (id, caller)
}

#[tokio::test]
async fn theme_and_machine_color_handlers_enforce_toggle_and_sanitizer() {
    let (dir, host, engine) = open_test_host().await;
    let cwd = dir.path().display().to_string();
    let (_tid, caller) = start_active_caller(&host, &engine, "appearance-basic", &cwd).await;

    // Initially disabled.
    let SurfaceResult::Ok { value: initial, .. } =
        goat2_host_core::appearance::mcp::theme_read(&host).await
    else {
        panic!("expected ok theme_read");
    };
    assert_eq!(initial["enableAgentThemeWrites"], false);

    // theme_set refused with AGENT_THEME_DISABLED when toggle is off.
    let disabled_res = goat2_host_core::appearance::mcp::theme_set(
        &host,
        &caller,
        AppearanceThemeSetInput {
            theme_id: Some("forest".into()),
            label: Some("Forest".into()),
            appearance: Some("dark".into()),
            colors: None,
            variants: None,
            css: Some(".note { color: #ececec; }".into()),
            clear: None,
            client_request_id: "k-disabled".into(),
        },
    )
    .await;
    let SurfaceResult::Error { error } = disabled_res else {
        panic!("expected disabled error");
    };
    assert_eq!(error.code, ErrorCode::FailedPrecondition);
    assert_eq!(
        error.reason,
        CssSanitizerErrorCode::AgentThemeDisabled.as_str()
    );
    for path in ["appearance.theme_set", "theme.set"] {
        let precheck_err = goat2_host_core::appearance::mcp::precheck(
            &host,
            path,
            &serde_json::json!({
                "themeId": "forest",
                "css": ".note { color: #ececec; }",
                "clientRequestId": "k-precheck"
            }),
        )
        .unwrap_err();
        let SurfaceResult::Error { error: pe } = precheck_err else {
            panic!("expected precheck disabled error for {path}");
        };
        assert_eq!(pe.code, ErrorCode::FailedPrecondition);
        assert_eq!(
            pe.reason,
            CssSanitizerErrorCode::AgentThemeDisabled.as_str()
        );
    }

    // machine.color_set also refused with AGENT_THEME_DISABLED when toggle is off.
    let color_disabled = goat2_host_core::appearance::mcp::machine_color_set(
        &host,
        &caller,
        MachineColorSetInput {
            color: Some("#0169cc".into()),
            label: Some("Blue".into()),
            clear: None,
            client_request_id: "mc-disabled".into(),
        },
    )
    .await;
    let SurfaceResult::Error { error } = color_disabled else {
        panic!("expected disabled error");
    };
    assert_eq!(error.code, ErrorCode::FailedPrecondition);
    assert_eq!(
        error.reason,
        CssSanitizerErrorCode::AgentThemeDisabled.as_str()
    );

    // Enable agent theme writes.
    host.settings_store()
        .update(|s| s.enable_agent_theme_writes = true)
        .unwrap();

    // Low-contrast CSS is rejected with NEEDS_CONTRAST_LOW.
    let low_contrast = goat2_host_core::appearance::mcp::theme_set(
        &host,
        &caller,
        AppearanceThemeSetInput {
            theme_id: Some("dim".into()),
            label: Some("Dim".into()),
            appearance: Some("light".into()),
            colors: None,
            variants: None,
            css: Some(".card { background: #ffffff; color: #dddddd; }".into()),
            clear: None,
            client_request_id: "k-low".into(),
        },
    )
    .await;
    let SurfaceResult::Error { error } = low_contrast else {
        panic!("expected contrast error");
    };
    assert_eq!(
        error.reason,
        CssSanitizerErrorCode::NeedsContrastLow.as_str()
    );

    // Valid theme persists and is returned by theme_read.
    let applied = goat2_host_core::appearance::mcp::theme_set(
        &host,
        &caller,
        AppearanceThemeSetInput {
            theme_id: Some("midnight".into()),
            label: Some("Midnight".into()),
            appearance: Some("dark".into()),
            colors: Some(std::collections::BTreeMap::from([
                ("canvas".into(), "#141414".into()),
                ("text".into(), "#ececec".into()),
            ])),
            variants: None,
            css: Some(".badge { color: #ececec; background-color: #141414; }".into()),
            clear: None,
            client_request_id: "k-ok".into(),
        },
    )
    .await;
    let SurfaceResult::Ok {
        value: applied_v, ..
    } = applied
    else {
        panic!("expected ok theme_set");
    };
    assert_eq!(applied_v["applied"], true);
    assert_eq!(applied_v["theme"]["id"], "midnight");

    // Machine color persists and is returned by theme_read.
    let mc_ok = goat2_host_core::appearance::mcp::machine_color_set(
        &host,
        &caller,
        MachineColorSetInput {
            color: Some("#0169cc".into()),
            label: Some("Cobalt".into()),
            clear: None,
            client_request_id: "mc-ok".into(),
        },
    )
    .await;
    let SurfaceResult::Ok { value: mc_v, .. } = mc_ok else {
        panic!("expected ok machine_color_set");
    };
    assert_eq!(mc_v["machineColor"]["color"], "#0169cc");

    let SurfaceResult::Ok { value: after, .. } =
        goat2_host_core::appearance::mcp::theme_read(&host).await
    else {
        panic!("expected ok theme_read");
    };
    assert_eq!(after["enableAgentThemeWrites"], true);
    assert_eq!(after["activeThemeId"], "midnight");
    assert_eq!(after["machineColor"]["color"], "#0169cc");

    // Clear works cleanly.
    let cleared = goat2_host_core::appearance::mcp::theme_set(
        &host,
        &caller,
        AppearanceThemeSetInput {
            theme_id: None,
            label: None,
            appearance: None,
            colors: None,
            variants: None,
            css: None,
            clear: Some(true),
            client_request_id: "k-clear".into(),
        },
    )
    .await;
    assert!(matches!(cleared, SurfaceResult::Ok { .. }));
    let SurfaceResult::Ok {
        value: final_read, ..
    } = goat2_host_core::appearance::mcp::theme_read(&host).await
    else {
        panic!("expected ok theme_read");
    };
    assert!(final_read.get("environmentTheme").is_none());
}

#[tokio::test]
async fn stopped_or_fenced_run_cannot_commit_appearance_writes() {
    let (dir, host, engine) = open_test_host().await;
    let cwd = dir.path().display().to_string();
    host.settings_store()
        .update(|s| s.enable_agent_theme_writes = true)
        .unwrap();
    let (tid, caller) = start_active_caller(&host, &engine, "appearance-fence", &cwd).await;

    // 1. Hold the run fence so a concurrent theme_set parks waiting for the fence.
    //    While the fence is held, stop the run. Once the fence is released, the write
    //    must either commit cleanly if it raced ahead or fail closed with `no_active_run`;
    //    after stop completes, NO further writes from that stopped caller may commit.
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    assert!(host.send(
        &tid,
        crate::core::actor::Msg::Stop {
            hold: false,
            reply: Some(stop_tx),
        }
    ));
    tokio::time::timeout(Duration::from_secs(5), stop_rx)
        .await
        .expect("stop completed")
        .expect("stop reply")
        .expect("stop succeeded");

    // Wait until the stopped run is no longer active on the host.
    let start = Instant::now();
    while host.runtime_of(&tid).and_then(|rt| rt.active_run).as_ref() == Some(&caller.run_id) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "run did not stop in time"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // Stopped run MUST be refused with `no_active_run` and write NOTHING to AppearanceStore.
    let theme_res = goat2_host_core::appearance::mcp::theme_set(
        &host,
        &caller,
        AppearanceThemeSetInput {
            theme_id: Some("stale-theme".into()),
            label: Some("Stale".into()),
            appearance: Some("dark".into()),
            colors: None,
            variants: None,
            css: None,
            clear: None,
            client_request_id: "k-stopped-theme".into(),
        },
    )
    .await;
    match theme_res {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::FailedPrecondition);
            assert_eq!(error.reason, "no_active_run");
        }
        other => panic!("expected no_active_run for theme_set, got {other:?}"),
    }

    let color_res = goat2_host_core::appearance::mcp::machine_color_set(
        &host,
        &caller,
        MachineColorSetInput {
            color: Some("#0169cc".into()),
            label: Some("Stale".into()),
            clear: None,
            client_request_id: "k-stopped-color".into(),
        },
    )
    .await;
    match color_res {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::FailedPrecondition);
            assert_eq!(error.reason, "no_active_run");
        }
        other => panic!("expected no_active_run for machine_color_set, got {other:?}"),
    }

    // Verify AppearanceStore was untouched on disk and in memory.
    let client = host.appearance_store().read_client();
    assert!(client.environment_theme.is_none());
    assert!(client.machine_color.is_none());

    // 2. Active run fence serialization proof: while `fence_lock` is held, a concurrent
    //    `theme_set` blocks until the fence is released (proving the write executes inside
    //    the thread's run fence rather than bypassing it).
    let (tid2, caller2) = start_active_caller(&host, &engine, "appearance-fence-live", &cwd).await;
    let fence_guard = host.fence_lock(&tid2).lock_owned().await;
    let host_clone = host.clone();
    let caller2_clone = caller2.clone();
    let mut rx = host.appearance_store().watch_client();
    rx.borrow_and_update();
    let write_task = tokio::spawn(async move {
        goat2_host_core::appearance::mcp::theme_set(
            &host_clone,
            &caller2_clone,
            AppearanceThemeSetInput {
                theme_id: Some("fenced-ok".into()),
                label: Some("Fenced OK".into()),
                appearance: Some("dark".into()),
                colors: None,
                variants: None,
                css: None,
                clear: None,
                client_request_id: "k-fenced-ok".into(),
            },
        )
        .await
    });

    // Give the spawned task time to reach `fence_lock` — AppearanceStore must NOT mutate
    // while `fence_guard` is held.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !rx.has_changed().unwrap(),
        "theme_set must not write to AppearanceStore while run fence is held"
    );
    assert!(
        host.appearance_store()
            .read_client()
            .environment_theme
            .is_none()
    );

    // Release the fence: now the write completes and commits cleanly.
    drop(fence_guard);
    let res = tokio::time::timeout(Duration::from_secs(5), write_task)
        .await
        .expect("theme_set finished after fence release")
        .expect("theme_set task ok");
    assert!(matches!(res, SurfaceResult::Ok { .. }), "{res:?}");
    assert_eq!(
        host.appearance_store()
            .read_client()
            .environment_theme
            .as_ref()
            .map(|t| t.id.as_str()),
        Some("fenced-ok")
    );
}
