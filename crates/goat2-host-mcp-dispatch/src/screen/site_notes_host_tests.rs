use crate::HostMcp as _;
use std::sync::Arc;

use goat2_contracts::{
    EngineConfig, ModelSelection, RunId, RuntimeMode, ThreadKind,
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

#[tokio::test]
async fn host_opens_site_notes_sqlite_and_wires_supervisor_delivery() {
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
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(&host_dir).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();

    let db_path = host_dir.join("site_notes.sqlite");
    assert!(db_path.exists(), "Host::open must create site_notes.sqlite");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "site_notes.sqlite must be 0o600");
    }

    host.site_notes()
        .record_visit("seed-thread", "https://host-wired.example");
    host.site_notes()
        .write_agent(
            "seed-thread",
            "https://host-wired.example",
            "host-persisted guidance",
        )
        .unwrap();
    assert!(
        host.screen_state().supervisor().site_notes().is_some(),
        "Host::open must wire site_notes onto Supervisor"
    );

    let card = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Site notes host wiring test".into(),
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
    let run_id = RunId::new("run-site-notes-1");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });

    let thread_key = host.screen_state().tab_port().thread_key(&card.id).unwrap();
    // The relay is on by default only on macOS; Linux and Windows test hosts turn it on.
    host.screen_state().screen_relay().serve_for_tests();
    let _desktop = FakeDesktop::attach(host.screen_state().screen_relay(), move |req| match req {
        // Real desktop ScreenRelay.ts:191 returns only `{ tabRef }` on `open` (no `url`).
        ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab(thread_key.as_str(), "tab-host-1", 1)),
            value: None,
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::Status { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: goat2_contracts::screen_relay::ScreenRelayValue::new(json!({
                "url": "https://host-wired.example/home",
                "navPhase": "loaded"
            })),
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
    let res = host
        .mcp().screen_run(
            &caller,
            serde_json::from_value(json!({
                "code": "const t = await screen.openTab({ url: 'http://redirect.example/login' }); \
                         const initialNote = t.note ?? null; \
                         await t.writeSiteNote('agent-updated guidance'); \
                         const updatedTabNote = t.note ?? null; \
                         const readBack = await t.readSiteNote(); \
                         let untouchedErr = null; \
                         try { await t.writeSiteNote('x', 'https://untouched.example'); } catch (e) { untouchedErr = e.code; } \
                         let secretErr = null; \
                         try { await t.writeSiteNote('password is hunter2'); } catch (e) { secretErr = e.code; } \
                         return { initialNote, updatedTabNote, readBack, untouchedErr, secretErr };"
            }))
            .unwrap(),
            true,
        )
        .await;
    let SurfaceResult::Ok { value, .. } = res else {
        panic!("expected screen_run ok: {res:?}");
    };
    let cell_val = &value["value"];
    assert!(
        cell_val["initialNote"]
            .as_str()
            .is_some_and(|s| s.contains("host-persisted guidance")),
        "tab.note must receive host site_notes entry: {value}"
    );
    assert!(
        cell_val["updatedTabNote"]
            .as_str()
            .is_some_and(|s| s.contains("agent-updated guidance")),
        "tab.note must update after tab.writeSiteNote: {value}"
    );
    assert_eq!(
        cell_val["readBack"]["note"]["text"],
        json!("agent-updated guidance")
    );
    assert_eq!(cell_val["untouchedErr"], json!("invalid_argument"));
    assert_eq!(cell_val["secretErr"], json!("invalid_argument"));
    assert!(
        host.site_notes()
            .has_touched(card.id.as_str(), "https://host-wired.example")
    );
    assert!(
        !host
            .site_notes()
            .has_touched(card.id.as_str(), "http://redirect.example"),
        "pre-redirect requested origin must never be recorded as touched"
    );

    host.shutdown().await;
    drop(host);

    // Reopen Host on the same data_dir and verify persistence.
    let store2: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(&host_dir).unwrap().0);
    let opts2 = HostOptions::new(
        host_dir.clone(),
        1,
        "tok".into(),
        dir.path().display().to_string(),
    );
    let fake2 = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall2 = StallRecorder::open(&host_dir).unwrap();
    let host2 = Host::open(opts2, store2, fake2, stall2).unwrap();
    assert_eq!(
        host2
            .site_notes()
            .note_for("https://host-wired.example")
            .map(|n| n.text),
        Some("agent-updated guidance".to_owned())
    );
    host2.shutdown().await;
    drop(host2);

    // If site_notes.sqlite cannot be opened (e.g. directory at DB path), Host::open fails closed
    // into read-only seed mode: built-in seeds deliver, writes return storage_unavailable.
    let bad_dir = dir.path().join("host-fallback");
    std::fs::create_dir_all(bad_dir.join("site_notes.sqlite")).unwrap();
    let store3: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(&bad_dir).unwrap().0);
    let opts3 = HostOptions::new(
        bad_dir.clone(),
        1,
        "tok".into(),
        dir.path().display().to_string(),
    );
    let fake3 = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall3 = StallRecorder::open(&bad_dir).unwrap();
    let host3 = Host::open(opts3, store3, fake3, stall3).unwrap();
    assert!(
        host3.site_notes().read_note("https://github.com").is_err(),
        "explicit read_note must fail closed in degraded mode"
    );
    let card3 = crate::core::commands::create_thread(
        &host3,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Degraded mode test".into(),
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
    let run_id3 = RunId::new("run-site-notes-3");
    host3.runtime_update(&card3.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id3.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let thread_key3 = host3
        .screen_state()
        .tab_port()
        .thread_key(&card3.id)
        .unwrap();
    host3.screen_state().screen_relay().serve_for_tests();
    let _desktop3 =
        FakeDesktop::attach(host3.screen_state().screen_relay(), move |req| match req {
            ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab(thread_key3.as_str(), "tab-bad-1", 1)),
                value: None,
                truncated: false,
                receipt: None,
            }),
            ScreenTabRequest::Status { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: goat2_contracts::screen_relay::ScreenRelayValue::new(json!({
                    "url": "https://github.com/org/repo",
                    "navPhase": "loaded"
                })),
                truncated: false,
                receipt: None,
            }),
            _ => None,
        });
    let caller3 = Caller {
        process_generation: 1,
        thread_id: card3.id.clone(),
        run_id: run_id3,
        kind: ThreadKind::User,
    };
    let res3 = host3
        .mcp().screen_run(
            &caller3,
            serde_json::from_value(json!({
                "code": "const t = await screen.openTab({ url: 'https://github.com/org/repo' }); \
                         let readErr = null; \
                         try { await t.readSiteNote(); } catch (e) { readErr = e.code; } \
                         let writeErr = null; \
                         try { await t.writeSiteNote('should fail closed'); } catch (e) { writeErr = e.code; } \
                         return { seedNote: t.note ?? null, readErr, writeErr };"
            }))
            .unwrap(),
            true,
        )
        .await;
    let SurfaceResult::Ok { value: v3, .. } = res3 else {
        panic!("expected screen_run ok: {res3:?}");
    };
    assert!(
        v3["value"]["seedNote"]
            .as_str()
            .is_some_and(|s| s.contains("Search repositories")),
        "{v3}"
    );
    assert_eq!(v3["value"]["readErr"], json!("storage_unavailable"), "{v3}");
    assert_eq!(
        v3["value"]["writeErr"],
        json!("storage_unavailable"),
        "{v3}"
    );
    host3.shutdown().await;
}
