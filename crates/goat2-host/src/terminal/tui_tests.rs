use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ClientFrame, EngineDriver, EngineRef, LogEvent, ThreadId};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::fake_core::FakeCore;
use super::{TerminalConfig, TerminalService, tui::LAUNCH_SOCKET};
use crate::api::{CommandReply, ThreadLive, WsHost};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::engine::{
    EngineError, EngineFactory, EngineHandle, ProviderTarget, SessionSpec, TerminalLaunch,
};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

struct TestFactory {
    engine: FakeEngine,
    tui: Option<Arc<dyn EngineFactory>>,
}

#[async_trait]
impl EngineFactory for TestFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.engine.start(spec).await
    }

    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        self.engine.capabilities()
    }

    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
    ) -> Result<TerminalLaunch, EngineError> {
        match &self.tui {
            Some(factory) => factory.terminal_resume(target, session),
            None => self.engine.terminal_resume(target, session),
        }
    }
}

const INSTANCE: &str = "tui-test-instance";
const PROVIDER_SECRET: &str = "synthetic-provider-secret";
const UI_TOKEN: &str = "synthetic-host-ui-token";

async fn host(
    root: &Path,
    socket: &Path,
    driver: &EngineDriver,
    generation: u64,
) -> (Host, FakeEngine) {
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    fake.set_driver(driver.clone());
    let tui: Option<Arc<dyn EngineFactory>> = match driver {
        EngineDriver::Codex => {
            use goat2_engine_codex::engine::{CodexEngineFactory, CodexEngineOptions};
            Some(Arc::new(CodexEngineFactory::new(CodexEngineOptions {
                env_set: vec![("GOAT2_HOST_TOKEN".into(), UI_TOKEN.into())],
                ..Default::default()
            })))
        }
        EngineDriver::ClaudeAgent => {
            use goat2_engine_claude::engine::ClaudeEngineFactory;
            let mut factory = ClaudeEngineFactory::default();
            factory
                .options
                .launch
                .env
                .push(("GOAT2_HOST_TOKEN".into(), UI_TOKEN.into()));
            Some(Arc::new(factory))
        }
        _ => None,
    };
    let factory: Arc<dyn EngineFactory> = Arc::new(TestFactory {
        engine: fake.clone(),
        tui,
    });
    let (store, _) = LaneAStore::open(root).unwrap();
    let opts = HostOptions {
        collect_window: Duration::from_secs(3600),
        ..HostOptions::new(
            root.to_owned(),
            generation,
            UI_TOKEN.into(),
            root.display().to_string(),
        )
    };
    let mut host = Host::open_with_factories(
        opts,
        Arc::new(store),
        [(driver.driver_kind().to_owned(), factory)].into(),
        StallRecorder::open(root).unwrap(),
    )
    .unwrap();
    Arc::get_mut(&mut host.inner).unwrap().terminals =
        Arc::new(TerminalService::new(TerminalConfig {
            data_dir: root.to_owned(),
            socket: socket.to_owned(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        }));
    host.start(&[]).await.unwrap();
    (host, fake)
}

async fn command(host: &Host, mut value: Value, key: &str) -> CommandReply {
    value["clientRequestId"] = key.into();
    value["reqId"] = format!("request-{key}").into();
    host.command(serde_json::from_value::<ClientFrame>(value).unwrap())
        .await
}

async fn create(host: &Host, driver: &EngineDriver, config: Value) -> ThreadId {
    command(host, json!({"type":"set_provider_instance", "instanceId":INSTANCE, "driver":driver.driver_kind(),
        "enabled":true, "config":config, "environment":[{"name":"TUI_PROVIDER_KEY","value":PROVIDER_SECRET},
            {"name":"GOAT_THREAD_ID","value":"remove-goat-identity"},
            {"name":"CODEX_THREAD_ID","value":"remove-codex-identity"}]}), "provider").await.unwrap();
    command(
        host,
        json!({"type":"start_thread", "kind":"user", "title":"tui test",
        "modelSelection":{"instanceId":INSTANCE, "model":"test-model"}}),
        "thread",
    )
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

async fn line(events: &mut broadcast::Receiver<ThreadLive>, matches: impl Fn(&LogEvent) -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ThreadLive::Line(line) = events.recv().await.unwrap()
                && matches(&line.event)
            {
                return;
            }
        }
    })
    .await
    .expect("thread event");
}

async fn send(host: &Host, thread: &ThreadId, mode: &str, key: &str) -> CommandReply {
    command(
        host,
        json!({"type":"send_input", "threadId":thread, "text":"hello", "mode":mode}),
        key,
    )
    .await
}

async fn open_tui(host: &Host, thread: &ThreadId, key: &str, cols: u16) -> CommandReply {
    open_tui_grid(host, thread, key, cols, 27).await
}

async fn open_tui_grid(
    host: &Host,
    thread: &ThreadId,
    key: &str,
    cols: u16,
    rows: u16,
) -> CommandReply {
    command(
        host,
        json!({"type":"terminal_open_tui", "threadId":thread, "cols":cols, "rows":rows}),
        key,
    )
    .await
}

async fn exercise_handoff(driver: EngineDriver, bin: &str, resume: &str, home_key: &str) {
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let (host1, fake) = host(root, &core.socket, &driver, 1).await;
    let shared = root.join("shared");
    let private = root.join("private");
    let config = match driver {
        EngineDriver::Codex => {
            json!({"binaryPath":bin, "homePath":shared, "shadowHomePath":private})
        }
        _ => json!({"binaryPath":bin, "homePath":private}),
    };
    let id = create(&host1, &driver, config).await;
    let (mut events, _) = host1.watch_thread(&id);

    for (key, cols, rows) in [
        ("bad-grid", 0, 27),
        ("no-rows", 90, 0),
        ("wide-grid", 1001, 27),
        ("tall-grid", 90, 501),
    ] {
        let refused = open_tui_grid(&host1, &id, key, cols, rows)
            .await
            .unwrap_err();
        assert_eq!(refused.reason, "invalid_request", "{key}");
    }
    assert_eq!(
        open_tui(&host1, &id, "no-session", 90)
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    send(&host1, &id, "followup", "first").await.unwrap();
    line(&mut events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    assert_eq!(
        open_tui(&host1, &id, "running", 90)
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    assert!(core.tui_runs().is_empty());
    assert!(fake.finish_turn(&id, "done"));
    line(&mut events, |event| {
        matches!(event, LogEvent::RunFinished(_))
    })
    .await;

    let native = host1.store().card(&id).unwrap().engine_ref.unwrap().id;
    let opened = open_tui(&host1, &id, "open", 90)
        .await
        .unwrap()
        .terminal
        .unwrap();
    assert_eq!(opened.argv, [bin, resume, &native]);
    assert_eq!(opened.cwd, root.display().to_string());
    assert_eq!((opened.cols, opened.rows), (90, 27));
    assert!(opened.live);
    assert!(
        fake.calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == &id))
    );
    let repeat = open_tui(&host1, &id, "open", 90).await.unwrap();
    assert_eq!(repeat.deduped, Some(true));
    assert_eq!(repeat.terminal.as_ref(), Some(&opened));
    assert_eq!(
        open_tui(&host1, &id, "open", 91).await.unwrap_err().reason,
        "idempotency_conflict"
    );
    assert_eq!(
        open_tui(&host1, &id, "second-open", 90)
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    let runs = core.tui_runs();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(
        run.params["labels"],
        json!({"goat2.data":root, "goat2.thread":id, "goat2.role":"tui"})
    );
    assert_eq!(
        run.env.get(OsStr::new(home_key)).unwrap(),
        private.as_os_str()
    );
    assert_eq!(
        run.env.get(OsStr::new("TUI_PROVIDER_KEY")).unwrap(),
        PROVIDER_SECRET
    );
    for name in [
        "GOAT2_HOST_TOKEN",
        "GOAT_THREAD_ID",
        "CODEX_THREAD_ID",
        "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
    ] {
        assert!(!run.env.contains_key(OsStr::new(name)));
    }
    assert_eq!(run.params["env"].as_object().unwrap().len(), 1);
    let used_socket = run.params["env"][LAUNCH_SOCKET].as_str().unwrap();
    assert!(tokio::net::UnixStream::connect(used_socket).await.is_err());
    let raw = run.params.to_string();
    assert!(!raw.contains(PROVIDER_SECRET) && !raw.contains(UI_TOKEN));

    let refused = send(&host1, &id, "followup", "held").await.unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert_eq!(
        refused.message,
        "This session is open in the terminal. Close it or send from there."
    );
    assert!(host1.store().fold(&id).unwrap().queued_inputs.is_empty());
    host1.shutdown().await;
    drop(host1);

    let (host2, _) = host(root, &root.join("absent.sock"), &driver, 2).await;
    assert_eq!(
        send(&host2, &id, "followup", "core-offline")
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    host2.shutdown().await;
    drop(host2);

    let (host3, fake) = host(root, &core.socket, &driver, 3).await;
    assert_eq!(
        send(&host3, &id, "followup", "still-held")
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    core.finish(&opened.terminal_id, "exited", Some(0));
    let (mut events, _) = host3.watch_thread(&id);
    send(&host3, &id, "followup", "after-tui").await.unwrap();
    line(&mut events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    assert!(
        fake.calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Start { resume: Some(id), .. } if id == &native))
    );
    host3.shutdown().await;
}

#[tokio::test]
async fn codex_tui_hands_off_a_private_instance_and_releases_it_on_exit() {
    exercise_handoff(
        EngineDriver::Codex,
        "/opt/test/codex",
        "resume",
        "CODEX_HOME",
    )
    .await;
}

#[tokio::test]
async fn claude_tui_hands_off_a_private_instance_and_releases_it_on_exit() {
    exercise_handoff(
        EngineDriver::ClaudeAgent,
        "/opt/test/claude",
        "--resume",
        "CLAUDE_CONFIG_DIR",
    )
    .await;
}

#[tokio::test]
async fn handoff_refuses_unsupported_engines_and_inputs_waiting_in_collect() {
    let data = tempfile::tempdir().unwrap();
    let core = FakeCore::start(vec![]).await;
    let driver = EngineDriver::Pi;
    let (host, fake) = host(data.path(), &core.socket, &driver, 1).await;
    let id = create(&host, &driver, json!({})).await;
    let (mut events, _) = host.watch_thread(&id);
    send(&host, &id, "followup", "first").await.unwrap();
    line(&mut events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    assert!(fake.finish_turn(&id, "done"));
    line(&mut events, |event| {
        matches!(event, LogEvent::RunFinished(_))
    })
    .await;
    let unsupported = open_tui(&host, &id, "unsupported", 90).await.unwrap_err();
    assert_eq!(unsupported.reason, "not_available");
    assert_eq!(
        unsupported.message,
        "This engine has no terminal UI to resume"
    );
    send(&host, &id, "collect", "collect").await.unwrap();
    assert_eq!(
        open_tui(&host, &id, "pending", 90)
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    assert!(core.tui_runs().is_empty());
    assert!(
        !fake
            .calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Shutdown { .. }))
    );
    host.shutdown().await;
}

/// A side chat is its own engine session: a parent held by the terminal UI does not block it,
/// and a side chat held by the terminal UI refuses its own runs without blocking the parent.
#[tokio::test]
async fn side_chats_hold_their_own_session_apart_from_the_parent() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let driver = EngineDriver::Codex;
    let (host, fake) = host(root, &core.socket, &driver, 1).await;
    let config = json!({"binaryPath":"/opt/test/codex", "homePath":root.join("home")});
    let main = create(&host, &driver, config).await;
    let (mut main_events, _) = host.watch_thread(&main);
    send(&host, &main, "followup", "main-first").await.unwrap();
    line(&mut main_events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    assert!(fake.finish_turn(&main, "done"));
    line(&mut main_events, |event| {
        matches!(event, LogEvent::RunFinished(_))
    })
    .await;
    let main_tui = open_tui(&host, &main, "main-open", 90)
        .await
        .unwrap()
        .terminal
        .unwrap();
    assert_eq!(
        send(&host, &main, "followup", "main-held")
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );

    let side = command(
        &host,
        json!({"type":"start_thread", "kind":"user", "sideChatOf":main}),
        "side",
    )
    .await
    .unwrap()
    .thread_id
    .unwrap();
    let (mut side_events, _) = host.watch_thread(&side);
    send(&host, &side, "followup", "side-first").await.unwrap();
    line(&mut side_events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    assert!(fake.finish_turn(&side, "done"));
    line(&mut side_events, |event| {
        matches!(event, LogEvent::RunFinished(_))
    })
    .await;
    let side_native = host.store().card(&side).unwrap().engine_ref.unwrap().id;
    let main_native = host.store().card(&main).unwrap().engine_ref.unwrap().id;
    assert_ne!(side_native, main_native);

    core.finish(&main_tui.terminal_id, "exited", Some(0));
    let side_tui = open_tui(&host, &side, "side-open", 90)
        .await
        .unwrap()
        .terminal
        .unwrap();
    assert_eq!(side_tui.argv, ["/opt/test/codex", "resume", &side_native]);
    let refused = send(&host, &side, "followup", "side-held")
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert!(host.store().fold(&side).unwrap().queued_inputs.is_empty());
    send(&host, &main, "followup", "main-after").await.unwrap();
    line(&mut main_events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    host.shutdown().await;
}
