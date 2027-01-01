//! Browser 4.1 P3-11: a `goat_screen_run` cell reports the engine its tabs used, through the
//! host's engine router, on the tool result (`engine`) and on the persisted screen cell row
//! (`engine` + `engineChoice`). A cell without a tab call reports none.

use crate::HostMcp as _;
use std::sync::Arc;

use goat2_contracts::{
    BrowserEngine, EngineConfig, LogEvent, ModelSelection, RunId, RuntimeMode, ThreadKind,
    TurnItemBody,
    screen_relay::{ScreenTabOutcome, ScreenTabRequest},
};
use serde_json::json;
use tempfile::TempDir;

use crate::api::{Caller, McpHost, SurfaceResult};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::screen::relay::{
    TabPort,
    fake::{FakeDesktop, tab},
};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

mod input_origins;

#[tokio::test]
async fn screen_run_reports_the_engine_its_tab_used() {
    let _helper = crate::screen::test_support::ensure_helper();
    let dir = TempDir::new().unwrap();
    let host_dir = dir.path().join("host-data");
    std::fs::create_dir_all(&host_dir).unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(&host_dir).unwrap().0);
    let opts = HostOptions::new(
        host_dir.clone(),
        1,
        "tok".into(),
        dir.path().display().to_string(),
    );
    let host = Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&host_dir).unwrap(),
    )
    .unwrap();
    // No GOAT2_BROWSER_ENGINE in the test environment: the default keeps tabs in GOAT browser.
    assert_eq!(
        host.screen_state().engine_router().selection(),
        &crate::screen::engines::EngineSelection::Default
    );

    let card = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Engine choice test".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
                interaction_mode: None,
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let run_id = RunId::new("run-engine-1");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let thread_key = host.screen_state().tab_port().thread_key(&card.id).unwrap();
    host.screen_state().screen_relay().serve_for_tests();
    let _desktop = FakeDesktop::attach(host.screen_state().screen_relay(), move |req| match req {
        ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab(thread_key.as_str(), "tab-engine-1", 1)),
            value: None,
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::Status { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: goat2_contracts::screen_relay::ScreenRelayValue::new(
                json!({"url": "https://example.com/account", "navPhase": "loaded"}),
            ),
            truncated: false,
            receipt: None,
        }),
        _ => None,
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: card.id.clone(),
        run_id,
        kind: ThreadKind::User,
    };

    let opened = host
        .mcp().screen_run(
            &caller,
            serde_json::from_value(json!({
                "code": "await screen.openTab({ url: 'https://example.com/account?token=abc' }); return 1;"
            }))
            .unwrap(),
            true,
        )
        .await;
    let SurfaceResult::Ok { value, .. } = opened else {
        panic!("expected screen_run ok: {opened:?}");
    };
    assert_eq!(value["status"], json!("completed"), "{value}");
    let engine = &value["engine"];
    assert_eq!(engine["engine"], json!("builtin"), "{value}");
    assert!(
        engine["reason"]
            .as_str()
            .is_some_and(|r| r.contains("GOAT2_BROWSER_ENGINE is not set to auto")),
        "{value}"
    );
    assert_eq!(
        engine["attempts"],
        json!([{"engine": "builtin", "ok": true}]),
        "{value}"
    );
    let device = engine["device"].as_str().unwrap_or_default();
    assert!(!device.is_empty(), "the choice names this machine: {value}");

    let idle = host
        .mcp()
        .screen_run(
            &caller,
            serde_json::from_value(json!({"code": "return 2;"})).unwrap(),
            true,
        )
        .await;
    let SurfaceResult::Ok { value: idle, .. } = idle else {
        panic!("expected screen_run ok: {idle:?}");
    };
    assert!(idle.get("engine").is_none(), "no tab, no engine: {idle}");

    let rows: Vec<_> = host
        .store()
        .read_after(&card.id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::ItemCompleted(done) => match done.item.body {
                TurnItemBody::ScreenCell {
                    engine,
                    engine_choice,
                    ..
                } => Some((engine, engine_choice)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 2, "one row per cell");
    assert_eq!(rows[0].0, Some(BrowserEngine::Builtin));
    let choice = rows[0].1.as_ref().expect("the row carries the choice");
    assert_eq!(choice.engine, BrowserEngine::Builtin);
    assert_eq!(choice.device, device);
    // The persisted row never carries the page address.
    let persisted = serde_json::to_string(choice).unwrap();
    assert!(!persisted.contains("example.com"), "{persisted}");
    assert_eq!(rows[1], (None, None));
    host.shutdown().await;
}
