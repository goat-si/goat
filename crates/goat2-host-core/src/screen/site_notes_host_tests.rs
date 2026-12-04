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
use crate::screen::site_notes::SiteNoteAuthor;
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
        .write(
            "https://host-wired.example",
            "host-persisted guidance",
            SiteNoteAuthor::Person,
        )
        .unwrap();
    assert!(
        host.inner.screen.site_notes().is_some(),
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

    let thread_key = host.inner.tab_port.thread_key(&card.id).unwrap();
    let _desktop = FakeDesktop::attach(&host.inner.screen_relay, move |req| match req {
        ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab(thread_key.as_str(), "tab-host-1", 1)),
            value: None,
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
        .screen_run(
            &caller,
            serde_json::from_value(json!({
                "code": "const t = await screen.openTab({ url: 'https://host-wired.example/home' }); return t.note ?? null;"
            }))
            .unwrap(),
            true,
        )
        .await;
    let SurfaceResult::Ok { value, .. } = res else {
        panic!("expected screen_run ok: {res:?}");
    };
    assert!(
        value["value"]
            .as_str()
            .is_some_and(|s| s.contains("host-persisted guidance")),
        "tab.note must receive host site_notes entry: {value}"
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
        Some("host-persisted guidance".to_owned())
    );
    host2.shutdown().await;
    drop(host2);

    // If site_notes.sqlite cannot be opened (e.g. directory at DB path), Host::open falls back to in-memory.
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
    host3
        .site_notes()
        .write(
            "https://fallback.example",
            "in-memory fallback note",
            SiteNoteAuthor::Person,
        )
        .unwrap();
    assert_eq!(
        host3
            .site_notes()
            .note_for("https://fallback.example")
            .map(|n| n.text),
        Some("in-memory fallback note".to_owned())
    );
    host3.shutdown().await;
}
