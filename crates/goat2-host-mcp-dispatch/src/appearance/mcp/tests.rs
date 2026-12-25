//! Tests of goat2-host-core's appearance MCP tools (theme read and update) that call McpHost on a whole Host.

use crate::HostMcp as _;
use serde_json::json;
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
            additional_workspace_roots: None,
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
        crate::appearance::mcp::theme_read(&host, None).await
    else {
        panic!("expected ok theme_read");
    };
    assert_eq!(initial["enableAgentThemeWrites"], false);

    // theme_set refused with AGENT_THEME_DISABLED when toggle is off.
    let disabled_res = crate::appearance::mcp::theme_set(
        &host,
        &caller,
        AppearanceThemeSetInput {
            theme_id: Some("forest".into()),
            label: Some("Forest".into()),
            appearance: Some("dark".into()),
            colors: None,
            variants: None,
            css: Some(".note { color: #ececec; }".into()),
            marks: None,
            layout: None,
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
        let precheck_err = crate::appearance::mcp::precheck(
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
    let color_disabled = crate::appearance::mcp::machine_color_set(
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
    let low_contrast = crate::appearance::mcp::theme_set(
        &host,
        &caller,
        AppearanceThemeSetInput {
            theme_id: Some("dim".into()),
            label: Some("Dim".into()),
            appearance: Some("light".into()),
            colors: None,
            variants: None,
            css: Some(".card { background: #ffffff; color: #dddddd; }".into()),
            marks: None,
            layout: None,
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
    let applied = crate::appearance::mcp::theme_set(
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
            marks: None,
            layout: None,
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
    let mc_ok = crate::appearance::mcp::machine_color_set(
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
        crate::appearance::mcp::theme_read(&host, None).await
    else {
        panic!("expected ok theme_read");
    };
    assert_eq!(after["enableAgentThemeWrites"], true);
    assert_eq!(after["activeThemeId"], "midnight");
    assert_eq!(after["machineColor"]["color"], "#0169cc");

    // Clear works cleanly.
    let cleared = crate::appearance::mcp::theme_set(
        &host,
        &caller,
        AppearanceThemeSetInput {
            theme_id: None,
            label: None,
            appearance: None,
            colors: None,
            variants: None,
            css: None,
            marks: None,
            layout: None,
            clear: Some(true),
            client_request_id: "k-clear".into(),
        },
    )
    .await;
    assert!(matches!(cleared, SurfaceResult::Ok { .. }));
    let SurfaceResult::Ok {
        value: final_read, ..
    } = crate::appearance::mcp::theme_read(&host, None).await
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
            fence: None,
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
    let theme_res = crate::appearance::mcp::theme_set(
        &host,
        &caller,
        AppearanceThemeSetInput {
            theme_id: Some("stale-theme".into()),
            label: Some("Stale".into()),
            appearance: Some("dark".into()),
            colors: None,
            variants: None,
            css: None,
            marks: None,
            layout: None,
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

    let color_res = crate::appearance::mcp::machine_color_set(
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
        crate::appearance::mcp::theme_set(
            &host_clone,
            &caller2_clone,
            AppearanceThemeSetInput {
                theme_id: Some("fenced-ok".into()),
                label: Some("Fenced OK".into()),
                appearance: Some("dark".into()),
                colors: None,
                variants: None,
                css: None,
                marks: None,
                layout: None,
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

// ---- Layout slots, the agent theme review and theme history (devlog 2026-12-11, D2/D3) ----

fn layout_set(key: &str, layout: serde_json::Value) -> AppearanceThemeSetInput {
    serde_json::from_value(serde_json::json!({"clientRequestId": key, "layout": layout})).unwrap()
}

fn warm_theme(key: &str, layout: Option<serde_json::Value>) -> AppearanceThemeSetInput {
    let mut args = serde_json::json!({
        "clientRequestId": key,
        "themeId": "warm-paper",
        "label": "Warm Paper",
        "appearance": "light",
        "colors": {"canvas": "#f7f1e3", "text": "#2b2620", "accent": "#9a4f1c", "accentForeground": "#ffffff"}
    });
    if let Some(layout) = layout {
        args["layout"] = layout;
    }
    serde_json::from_value(args).unwrap()
}

fn ok_value(res: SurfaceResult) -> serde_json::Value {
    match res {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected ok, got {other:?}"),
    }
}

fn expire_review_now(host: &Host) {
    host.appearance_store()
        .update_client(|c| {
            if let Some(review) = c.theme_review.as_mut() {
                review.expires_at = "2000-01-01T00:00:00.000Z".into();
            }
        })
        .unwrap();
}

async fn wait_for(mut done: impl FnMut() -> bool, what: &str) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The marks an agent publishes reach the saved theme every client reads, and a wrong one is refused.
#[tokio::test]
async fn a_theme_carries_its_marks_and_those_of_its_variants_to_every_client() {
    let (dir, host, engine) = open_test_host().await;
    let cwd = dir.path().display().to_string();
    host.settings_store()
        .update(|s| s.enable_agent_theme_writes = true)
        .unwrap();
    let (_tid, caller) = start_active_caller(&host, &engine, "appearance-marks", &cwd).await;
    let marks =
        serde_json::json!({"shape": "band", "intensity": "high", "ranks": {"1": "#f5b83d"}});
    let dark = serde_json::json!({
        "canvas": "#16171a", "text": "#f1f2f5", "marks": {"tones": {"warn": "#d9663f"}}
    });
    let call = |marks: &serde_json::Value| {
        serde_json::json!({
            "clientRequestId": "k-marks", "themeId": "marks", "label": "Marks", "appearance": "light",
            "colors": {"canvas": "#fbfcfd", "text": "#15171b"},
            "variants": {"dark": dark}, "marks": marks
        })
    };
    let bad = call(&serde_json::json!({"shape": "glow"}));
    let refused = crate::appearance::mcp::precheck(&host, "appearance.theme_set", &bad);
    assert!(matches!(refused, Err(SurfaceResult::Error { .. })));

    let args = serde_json::from_value(call(&marks)).unwrap();
    ok_value(crate::appearance::mcp::theme_set(&host, &caller, args).await);
    let read = ok_value(crate::appearance::mcp::theme_read(&host, None).await);
    assert_eq!(read["environmentTheme"]["marks"], marks);
    assert_eq!(read["environmentTheme"]["variants"]["dark"], dark);
}

#[tokio::test]
async fn one_call_sets_colors_and_layout_and_the_host_reverts_it_with_no_window_open() {
    let (dir, host, engine) = open_test_host().await;
    let cwd = dir.path().display().to_string();
    host.settings_store()
        .update(|s| s.enable_agent_theme_writes = true)
        .unwrap();
    let (_tid, caller) = start_active_caller(&host, &engine, "appearance-layout", &cwd).await;

    let value = ok_value(
        crate::appearance::mcp::theme_set(
            &host,
            &caller,
            warm_theme(
                "k-warm",
                Some(serde_json::json!({
                    "composerStyle": "docked", "toolbarDensity": "compact", "cornerRadius": "soft",
                    "sidebarStyle": "compact", "chatWidth": "narrow",
                    "toolbarVisibility": {"voice": false}
                })),
            ),
        )
        .await,
    );
    assert_eq!(value["layout"]["composerStyle"], "docked");
    assert_eq!(value["review"]["generation"], 1);
    let read = ok_value(crate::appearance::mcp::theme_read(&host, None).await);
    assert_eq!(read["activeThemeId"], "warm-paper");
    assert_eq!(read["layout"]["toolbarVisibility"]["voice"], false);
    assert!(read["themeReview"]["expiresAt"].is_string());

    // Nobody keeps it: the host itself puts the previous look back at the deadline.
    expire_review_now(&host);
    host.appearance_store().arm_review_timer();
    wait_for(
        || host.appearance_store().read_client().theme_review.is_none(),
        "host never reverted the review",
    )
    .await;
    let client = host.appearance_store().read_client();
    assert_eq!(client.theme_id, None);
    assert_eq!(client.environment_theme, None);
    assert_eq!(client.layout, None);
}

#[tokio::test]
async fn layout_cannot_hide_protected_controls_and_the_toggle_still_gates_it() {
    let (dir, host, engine) = open_test_host().await;
    let cwd = dir.path().display().to_string();
    let (_tid, caller) = start_active_caller(&host, &engine, "appearance-protected", &cwd).await;

    // Toggle off: a layout-only write is AGENT_THEME_DISABLED like any other.
    let res = crate::appearance::mcp::theme_set(
        &host,
        &caller,
        layout_set("k-off", serde_json::json!({"composerStyle": "minimal"})),
    )
    .await;
    match res {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::FailedPrecondition);
            assert_eq!(
                error.reason,
                CssSanitizerErrorCode::AgentThemeDisabled.as_str()
            );
        }
        other => panic!("expected AGENT_THEME_DISABLED, got {other:?}"),
    }

    host.settings_store()
        .update(|s| s.enable_agent_theme_writes = true)
        .unwrap();
    for (key, refused, code) in [
        ("send", "k-send", CssSanitizerErrorCode::ProtectedUiHidden),
        ("stop", "k-stop", CssSanitizerErrorCode::ProtectedUiHidden),
        (
            "approval",
            "k-approval",
            CssSanitizerErrorCode::ProtectedUiHidden,
        ),
        (
            "settings",
            "k-settings",
            CssSanitizerErrorCode::ProtectedUiHidden,
        ),
        ("sidebar", "k-sidebar", CssSanitizerErrorCode::CssParseError),
    ] {
        let res = crate::appearance::mcp::theme_set(
            &host,
            &caller,
            layout_set(
                refused,
                serde_json::json!({"toolbarVisibility": {key: false}}),
            ),
        )
        .await;
        match res {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::InvalidRequest, "{key}");
                assert_eq!(error.reason, code.as_str(), "{key}");
            }
            other => panic!("{key}: expected refusal, got {other:?}"),
        }
        // The precheck (before approval) refuses it the same way.
        let args = serde_json::json!({"clientRequestId": "p", "layout": {"toolbarVisibility": {key: false}}});
        assert!(crate::appearance::mcp::precheck(&host, "appearance.theme_set", &args).is_err());
    }
    let client = host.appearance_store().read_client();
    assert!(client.layout.is_none() && client.theme_review.is_none());
}

#[tokio::test]
async fn layout_only_keeps_the_persons_palette_and_person_actions_answer_the_review() {
    let (dir, host, engine) = open_test_host().await;
    let cwd = dir.path().display().to_string();
    host.settings_store()
        .update(|s| s.enable_agent_theme_writes = true)
        .unwrap();
    let (_tid, caller) = start_active_caller(&host, &engine, "appearance-actions", &cwd).await;
    host.update_appearance(goat2_contracts::ClientAppearancePatch {
        theme_id: Some(Some("grove".into())),
        ..Default::default()
    })
    .unwrap();

    let value = ok_value(
        crate::appearance::mcp::theme_set(
            &host,
            &caller,
            layout_set("k-layout", serde_json::json!({"composerStyle": "minimal"})),
        )
        .await,
    );
    let generation = value["review"]["generation"].as_u64().unwrap() as u32;
    let client = host.appearance_store().read_client();
    assert_eq!(client.theme_id.as_deref(), Some("grove"));
    assert!(client.environment_theme.is_none());

    // A stale generation changes nothing; the right one keeps it.
    let stale = host
        .update_appearance(goat2_contracts::ClientAppearancePatch {
            theme_action: Some(goat2_contracts::AppearanceThemeAction::Revert {
                generation: generation + 7,
            }),
            ..Default::default()
        })
        .unwrap();
    assert!(stale.theme_review.is_some());
    let kept = host
        .update_appearance(goat2_contracts::ClientAppearancePatch {
            theme_action: Some(goat2_contracts::AppearanceThemeAction::Keep {
                generation,
                save_as: None,
            }),
            ..Default::default()
        })
        .unwrap();
    assert!(kept.theme_review.is_none());
    assert!(kept.layout.is_some());

    // Reset to default goes into history and can be restored.
    let reset = host
        .update_appearance(goat2_contracts::ClientAppearancePatch {
            theme_action: Some(goat2_contracts::AppearanceThemeAction::ResetToDefault),
            ..Default::default()
        })
        .unwrap();
    assert!(reset.layout.is_none() && reset.theme_id.is_none());
    let snapshot = reset.theme_history[0].clone();
    assert_eq!(snapshot.theme_id.as_deref(), Some("grove"));
    let restored = host
        .update_appearance(goat2_contracts::ClientAppearancePatch {
            theme_action: Some(goat2_contracts::AppearanceThemeAction::Restore {
                snapshot_id: snapshot.id,
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(restored.theme_id.as_deref(), Some("grove"));
    assert_eq!(
        restored.layout.and_then(|l| l.composer_style),
        Some(goat2_contracts::ComposerStyle::Minimal)
    );
    // An unknown snapshot is refused and writes nothing.
    assert!(
        host.update_appearance(goat2_contracts::ClientAppearancePatch {
            theme_action: Some(goat2_contracts::AppearanceThemeAction::Restore {
                snapshot_id: "missing".into(),
            }),
            ..Default::default()
        })
        .is_err()
    );
    // Save preset is atomic with Keep.
    let value = ok_value(
        crate::appearance::mcp::theme_set(&host, &caller, warm_theme("k-warm2", None)).await,
    );
    let generation = value["review"]["generation"].as_u64().unwrap() as u32;
    let saved = host
        .update_appearance(goat2_contracts::ClientAppearancePatch {
            theme_action: Some(goat2_contracts::AppearanceThemeAction::Keep {
                generation,
                save_as: Some(goat2_contracts::AppearanceThemeSaveAs {
                    id: "custom-warm-paper".into(),
                    label: "Warm Paper".into(),
                }),
            }),
            ..Default::default()
        })
        .unwrap();
    assert!(saved.theme_review.is_none());
    assert_eq!(
        saved.custom_themes.last().map(|t| t.id.as_str()),
        Some("custom-warm-paper")
    );
}

#[tokio::test]
async fn a_review_left_open_by_a_stopped_host_is_reverted_when_the_host_opens() {
    let dir = tempfile::tempdir().unwrap();
    let settings_dir = dir.path().join("settings");
    std::fs::create_dir_all(&settings_dir).unwrap();
    // As an earlier run left it: an agent theme under review whose deadline passed while stopped,
    // and a field only a newer build knows (kept through the write).
    let file = serde_json::json!({
        "version": 1,
        "settings": {
            "themeMode": "system",
            "themeId": "warm-paper",
            "environmentTheme": {"id": "warm-paper", "label": "Warm", "appearance": "light",
                "colors": {"canvas": "#f7f1e3", "text": "#2b2620"}, "updatedAt": "2026-12-11T00:00:00.000Z"},
            "layout": {"composerStyle": "docked"},
            "themeHistory": [{"id": "base", "savedAt": "2026-12-11T00:00:00.000Z", "themeId": "grove"}],
            "themeReview": {"generation": 1, "snapshotId": "base", "expiresAt": "2026-12-11T00:00:15.000Z",
                "applied": {"themeId": "warm-paper", "environmentThemeUpdatedAt": "2026-12-11T00:00:00.000Z",
                    "layout": {"composerStyle": "docked"}}},
            "themeReviewGeneration": 1,
            "laterField": [1, 2]
        }
    });
    std::fs::write(
        settings_dir.join("client.json"),
        serde_json::to_vec_pretty(&file).unwrap(),
    )
    .unwrap();
    let store = goat2_host_core::appearance::AppearanceStore::open(dir.path());
    let store = Arc::new(store);
    assert!(store.read_client().theme_review.is_some());
    store.settle_review().unwrap();
    let client = store.read_client();
    assert!(client.theme_review.is_none());
    assert_eq!(client.theme_id.as_deref(), Some("grove"));
    assert!(client.layout.is_none());
    assert!(client.environment_theme.is_none());
    let disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(settings_dir.join("client.json")).unwrap()).unwrap();
    assert_eq!(disk["settings"]["laterField"], serde_json::json!([1, 2]));
}

/// What an MCP client receives: the answer with its envelope.
fn wire_size(value: &serde_json::Value) -> usize {
    json!({"status": "ok", "value": value}).to_string().len()
}

#[tokio::test]
async fn theme_read_teaches_restyling_and_pages_long_css() {
    let (dir, host, engine) = open_test_host().await;
    host.settings_store()
        .update(|s| s.enable_agent_theme_writes = true)
        .unwrap();
    let cwd = dir.path().display().to_string();
    let (_tid, caller) = start_active_caller(&host, &engine, "theme-guide", &cwd).await;

    let read = ok_value(crate::appearance::mcp::theme_read(&host, None).await);
    let guide = &read["guide"];
    assert_eq!(
        guide["colorRoles"].as_array().unwrap().len(),
        goat2_contracts::THEME_COLOR_ROLES.len()
    );
    for hook in goat2_contracts::THEME_CSS_HOOKS {
        assert_eq!(guide["cssHooks"][hook.selector], hook.styles);
    }
    assert!(guide["cssHooks"][".chat-markdown"].is_string());
    assert!(guide["cssHooks"]["[data-mark-rank]"].is_string());
    assert!(guide["cssHooks"]["[data-mark-tone]"].is_string());
    assert_eq!(guide["cssMaxBytes"], 100_000);
    for part in [
        "review",
        "colors",
        "css",
        "marks",
        "backgroundImage",
        "sidebarRowSlots",
    ] {
        assert!(guide[part].as_str().unwrap().len() > 40, "{part}");
    }

    // The largest theme an agent can set: every role in three maps and 100,000 bytes of CSS.
    let colors: serde_json::Map<String, serde_json::Value> = goat2_contracts::THEME_COLOR_ROLES
        .iter()
        .map(|role| {
            let is_ink = role.to_lowercase().contains("foreground") || role.starts_with("text");
            (
                (*role).to_owned(),
                json!(if is_ink {
                    "oklch(0.98 0.001 280.123)"
                } else {
                    "oklch(0.2 0.0123 280.123)"
                }),
            )
        })
        .collect();
    let rule = ".chat-markdown {\n  color: #ffffff; /* \u{d55c} */\n}\n[data-slot=\"input\"] { color: #eeeeee; }\n";
    let css = rule.repeat(100_000 / rule.len());
    let args: AppearanceThemeSetInput = serde_json::from_value(json!({
        "themeId": "big", "appearance": "dark", "colors": colors, "css": css,
        "variants": {"light": colors, "dark": colors},
        "layout": {"sidebarRowSlots": {"top": ["title", "spacer", "time"]}}, "clientRequestId": "big-1"
    }))
    .unwrap();
    let set = ok_value(crate::appearance::mcp::theme_set(&host, &caller, args).await);
    assert!(set.get("sanitizedCss").is_none() && set["theme"].get("css").is_none());
    assert_eq!(
        set["layout"]["sidebarRowSlots"]["top"],
        json!(["title", "spacer", "time"])
    );

    let stored = host
        .appearance_store()
        .read_client()
        .environment_theme
        .unwrap()
        .css
        .unwrap();
    let read = ok_value(crate::appearance::mcp::theme_read(&host, None).await);
    let cap = crate::mcp::outbound::DEFAULT_MCP_RESULT_MAX_BYTES;
    assert!(wire_size(&read) < cap, "{} bytes", wire_size(&read));
    assert!(read["environmentTheme"].get("css").is_none());
    let mut page = read["cssPage"].clone();
    let mut text = String::new();
    loop {
        text.push_str(page["text"].as_str().unwrap());
        assert_eq!(page["totalBytes"], stored.len());
        let Some(next) = page.get("nextOffset").and_then(serde_json::Value::as_u64) else {
            break;
        };
        let read = ok_value(crate::appearance::mcp::theme_read(&host, Some(next as u32)).await);
        let small_cap = crate::mcp::outbound::ANTIGRAVITY_MCP_RESULT_MAX_BYTES;
        assert!(wire_size(&read) < small_cap, "{} bytes", wire_size(&read));
        assert!(read.get("guide").is_none());
        page = read["cssPage"].clone();
    }
    assert_eq!(text, stored);
    for bad in [stored.len() as u32, u32::MAX] {
        assert!(matches!(
            crate::appearance::mcp::theme_read(&host, Some(bad)).await,
            SurfaceResult::Error { .. }
        ));
    }
}

#[tokio::test]
async fn an_agent_cannot_load_a_remote_file_or_hide_the_title() {
    let (dir, host, engine) = open_test_host().await;
    host.settings_store()
        .update(|s| s.enable_agent_theme_writes = true)
        .unwrap();
    let cwd = dir.path().display().to_string();
    let (_tid, caller) = start_active_caller(&host, &engine, "theme-guard", &cwd).await;
    let set = |fields: serde_json::Value| {
        let mut args = json!({"themeId": "guard", "clientRequestId": "guard-1"});
        args.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        crate::appearance::mcp::theme_set(&host, &caller, serde_json::from_value(args).unwrap())
    };
    for (fields, code) in [
        (
            json!({"css": ".a { background: \\75rl(https://e.example/x) }"}),
            "DISALLOWED_RESOURCE_URL",
        ),
        (
            json!({"css": "@\\69mport 'https://e.example/x';"}),
            "DISALLOWED_RESOURCE_URL",
        ),
        (
            json!({"css": format!("/*{}*/", "x".repeat(100_000))}),
            "CSS_TOO_LARGE",
        ),
        (
            json!({"layout": {"sidebarRowSlots": {"hidden": ["title"]}}}),
            "PROTECTED_UI_HIDDEN",
        ),
        (
            json!({"layout": {"sidebarRowSlots": {"top": ["time", "time"]}}}),
            "CSS_PARSE_ERROR",
        ),
    ] {
        let refused = serde_json::to_value(set(fields).await).unwrap();
        assert_eq!(refused["error"]["reason"], code, "{refused}");
    }
    assert!(
        host.appearance_store()
            .read_client()
            .environment_theme
            .is_none()
    );
    let ok = set(json!({"css": ".composer-tiptap { background-image: url(data:image/png;base64,iVBORw0KGgo=); }"})).await;
    assert!(
        ok_value(ok)["sanitizedCss"]
            .as_str()
            .unwrap()
            .contains("data:image/png")
    );
}
