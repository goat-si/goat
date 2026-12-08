use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    ChildReported, ChildResultStatus, ClientFrame, EngineDriver, EngineRef, InputSource, LogEvent,
    ThreadCursor, ThreadId,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::fake_core::FakeCore;
use super::{TerminalConfig, TerminalService, tui::LAUNCH_SOCKET};
use crate::api::{CommandReply, ThreadLive, WsHost};
use crate::core::actor::{Msg, TUI_HOLDS};
use crate::core::{ChildOutcome, Host, HostOptions};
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
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        match &self.tui {
            Some(factory) => factory.terminal_resume(target, session, engine),
            None => self.engine.terminal_resume(target, session, engine),
        }
    }
}

const INSTANCE: &str = "tui-test-instance";
const PROVIDER_SECRET: &str = "synthetic-provider-secret";
const UI_TOKEN: &str = "synthetic-host-ui-token";
/// A credential in a launch argument (a Codex `-c` override, Claude's `--settings` env).
const ARG_SECRET: &str = "SECRET_PROBE_123";

/// Opens the data dir's store for a restarted host. These tests restart the host inside one
/// runtime (a real restart is a new process). `Host::shutdown()` aborts the previous host's
/// tasks without awaiting them, so its thread actors, the 500 ms card flusher and the memory
/// sampler, each holding a host clone, can still hold its store, and the file lock, until the
/// runtime drops them a few scheduler turns later. Wait for that, bounded, instead of failing
/// with `Locked` (seen once under `cargo test --workspace` load). A holder that outlives the
/// deadline would still fail.
async fn open_store(root: &Path) -> LaneAStore {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match LaneAStore::open(root) {
            Ok((store, _)) => return store,
            Err(crate::store::StoreError::Locked) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(e) => panic!("open store: {e:?}"),
        }
    }
}

async fn host(
    root: &Path,
    socket: &Path,
    driver: &EngineDriver,
    generation: u64,
) -> (Host, FakeEngine) {
    host_with_terminal_dir(root, socket, driver, generation, root).await
}

/// [host] whose terminal service keeps its TUI markers under `terminal_dir`.
async fn host_with_terminal_dir(
    root: &Path,
    socket: &Path,
    driver: &EngineDriver,
    generation: u64,
    terminal_dir: &Path,
) -> (Host, FakeEngine) {
    host_with(root, socket, driver, generation, terminal_dir, None).await
}

/// [host_with_terminal_dir] whose engine's terminal resume is `tui` when given, else the
/// driver's real factory (Codex, Claude, Muse) or none.
async fn host_with(
    root: &Path,
    socket: &Path,
    driver: &EngineDriver,
    generation: u64,
    terminal_dir: &Path,
    tui: Option<Arc<dyn EngineFactory>>,
) -> (Host, FakeEngine) {
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    fake.set_driver(driver.clone());
    let tui: Option<Arc<dyn EngineFactory>> = tui.or_else(|| match driver {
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
        EngineDriver::Muse => goat2_engine_sdk::HelperFactory::new(
            EngineDriver::Muse,
            goat2_engine_sdk::HelperLaunch::new("node", "/opt/test/engine-helper.js"),
        )
        .map(|factory| Arc::new(factory) as Arc<dyn EngineFactory>),
        _ => None,
    });
    let factory: Arc<dyn EngineFactory> = Arc::new(TestFactory {
        engine: fake.clone(),
        tui,
    });
    let store = open_store(root).await;
    let opts = HostOptions {
        collect_window: Duration::from_secs(3600),
        // Set before open: Host::open_with_factories hands out Weak<Inner> (memory labels), so
        // Arc::get_mut on host.inner fails afterwards.
        terminal_config: Some(TerminalConfig {
            data_dir: terminal_dir.to_owned(),
            socket: socket.to_owned(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        }),
        ..HostOptions::new(
            root.to_owned(),
            generation,
            UI_TOKEN.into(),
            root.display().to_string(),
        )
    };
    let host = Host::open_with_factories(
        opts,
        Arc::new(store),
        [(driver.driver_kind().to_owned(), factory)].into(),
        StallRecorder::open(root).unwrap(),
    )
    .unwrap();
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

/// The resumed CLI's arguments after its program, for the data root and native session id.
type ExpectedArgs = fn(&Path, &str) -> Vec<String>;

async fn exercise_handoff(
    driver: EngineDriver,
    bin: &str,
    launch_args: &str,
    expected: ExpectedArgs,
    resume_flag: &str,
    home_key: &str,
) {
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let (host1, fake) = host(root, &core.socket, &driver, 1).await;
    let shared = root.join("shared");
    let private = root.join("private");
    let config = match driver {
        EngineDriver::Codex => {
            json!({"binaryPath":bin, "homePath":shared, "shadowHomePath":private, "launchArgs":launch_args})
        }
        _ => json!({"binaryPath":bin, "homePath":private, "launchArgs":launch_args}),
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
    // Clients see the program and the resume arguments only.
    assert_eq!(opened.argv, [bin, resume_flag, &native]);
    let listed: Vec<_> = host1
        .inner
        .files
        .terminals()
        .list(id.as_str())
        .await
        .unwrap()
        .into_iter()
        .map(super::ws::summary)
        .collect();
    assert_eq!(listed, std::slice::from_ref(&opened));
    for shown in [
        serde_json::to_string(&opened).unwrap(),
        serde_json::to_string(&listed).unwrap(),
    ] {
        assert!(!shown.contains(ARG_SECRET), "{shown}");
    }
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
    // The CLI's arguments reach it through the relay; hc gets the launcher and the program.
    let relayed: Vec<String> = run
        .args
        .iter()
        .map(|arg| arg.to_str().unwrap().to_owned())
        .collect();
    assert_eq!(relayed, expected(root, &native));
    assert!(relayed.iter().any(|arg| arg.contains(ARG_SECRET)));
    let hc_argv = run.params["argv"].as_array().unwrap();
    assert_eq!(hc_argv.len(), 3, "{hc_argv:?}");
    assert_eq!(hc_argv[1], super::tui::LAUNCH_FLAG);
    assert_eq!(hc_argv[2], bin);
    assert_eq!(
        run.params["labels"],
        json!({"goat2.data":root, "goat2.thread":id, "goat2.role":"tui",
            "goat2.tui_args":json!([resume_flag, native]).to_string()})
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
    assert!(!raw.contains(PROVIDER_SECRET) && !raw.contains(UI_TOKEN) && !raw.contains(ARG_SECRET));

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
        // app-server only: --listen and its value; config: -c and --enable.
        "-c model_reasoning_effort=high -c experimental_bearer_token=SECRET_PROBE_123 --listen stdio:// --enable web_search",
        |root, native| {
            let source = root.join("private/.tmp/bundled-marketplaces/openai-bundled");
            vec![
                "-c".into(),
                format!(
                    "marketplaces.openai-bundled.source=\"{}\"",
                    source.display()
                ),
                "-c".into(),
                "model_reasoning_effort=high".into(),
                "-c".into(),
                "experimental_bearer_token=SECRET_PROBE_123".into(),
                "--enable".into(),
                "web_search".into(),
                // The thread's runtime mode (full access), as the app-server gets it per turn.
                "-c".into(),
                "approval_policy={granular={mcp_elicitations=true,request_permissions=false,rules=false,sandbox_approval=false,skill_approval=false}}".into(),
                "-c".into(),
                "approvals_reviewer=\"user\"".into(),
                "-c".into(),
                "sandbox_mode=\"danger-full-access\"".into(),
                "resume".into(),
                native.into(),
            ]
        },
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
        // stream-json only: --output-format and --verbose; config: --mcp-config and the prompt.
        r#"--output-format text --mcp-config /opt/test/mcp.json --settings '{"env":{"ANTHROPIC_AUTH_TOKEN":"SECRET_PROBE_123"}}' --append-system-prompt 'Be brief.' --verbose"#,
        |root, native| {
            [
                "--model",
                "test-model",
                "--permission-mode",
                "bypassPermissions",
                "--allow-dangerously-skip-permissions",
                "--add-dir",
                &root.display().to_string(),
                "--mcp-config",
                "/opt/test/mcp.json",
                "--settings",
                r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"SECRET_PROBE_123"},"showThinkingSummaries":true}"#,
                "--append-system-prompt",
                "Be brief.",
                "--resume",
                native,
            ]
            .map(str::to_owned)
            .to_vec()
        },
        "--resume",
        "CLAUDE_CONFIG_DIR",
    )
    .await;
}

/// An engine outside Codex and Claude hands off when its factory has a terminal resume: the
/// host asks the factory and does not keep its own list of engines (Muse, `muse resume <id>`).
#[tokio::test]
async fn an_sdk_engine_with_a_terminal_resume_hands_off_through_its_factory() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let driver = EngineDriver::Muse;
    let (host, fake) = host(root, &core.socket, &driver, 1).await;
    let bin = "/opt/test/muse";
    let id = create(
        &host,
        &driver,
        json!({"binaryPath":bin, "launchArgs":"--base-url https://m.test"}),
    )
    .await;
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
    let native = host.store().card(&id).unwrap().engine_ref.unwrap().id;
    let opened = open_tui(&host, &id, "open", 90)
        .await
        .unwrap()
        .terminal
        .unwrap();
    assert_eq!(opened.argv, [bin, "resume", &native]);
    let runs = core.tui_runs();
    assert_eq!(runs.len(), 1);
    let relayed: Vec<String> = runs[0]
        .args
        .iter()
        .map(|arg| arg.to_str().unwrap().to_owned())
        .collect();
    // The thread runs with full access, as the helper's `muse serve` would.
    assert_eq!(
        relayed,
        [
            "--base-url",
            "https://m.test",
            "--trust-workspace",
            "--disable-sandbox",
            "--permission-profile",
            ":unrestricted",
            "resume",
            &native
        ]
    );
    assert_eq!(
        runs[0].env.get(OsStr::new("TUI_PROVIDER_KEY")).unwrap(),
        PROVIDER_SECRET
    );
    assert_eq!(
        runs[0].env.get(OsStr::new("MUSE_NO_AUTO_UPDATE")).unwrap(),
        "1"
    );
    for name in ["GOAT2_HOST_TOKEN", "GOAT_THREAD_ID"] {
        assert!(!runs[0].env.contains_key(OsStr::new(name)), "{name}");
    }
    assert!(
        fake.calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == &id))
    );
    host.shutdown().await;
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
async fn pi_opens_its_terminal_ui_only_on_full_access_and_says_why_otherwise() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let driver = EngineDriver::Pi;
    let pi: Arc<dyn EngineFactory> =
        Arc::new(goat2_engine_sdk::PiFactory::for_driver(EngineDriver::Pi).unwrap());
    let (host, fake) = host_with(root, &core.socket, &driver, 1, root, Some(pi)).await;
    let bin = "/opt/test/pi";
    create(&host, &driver, json!({"binaryPath":bin})).await;
    let mut threads = Vec::new();
    for mode in ["approval-required", "full-access"] {
        let id = command(
            &host,
            json!({"type":"start_thread", "kind":"user", "title":"pi tui", "runtimeMode":mode,
                "modelSelection":{"instanceId":INSTANCE, "model":"test-model"}}),
            &format!("thread-{mode}"),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap();
        let (mut events, _) = host.watch_thread(&id);
        send(&host, &id, "followup", &format!("first-{mode}"))
            .await
            .unwrap();
        line(&mut events, |event| {
            matches!(event, LogEvent::RunAccepted(_))
        })
        .await;
        assert!(fake.finish_turn(&id, "done"));
        line(&mut events, |event| {
            matches!(event, LogEvent::RunFinished(_))
        })
        .await;
        threads.push(id);
    }
    let refused = open_tui(&host, &threads[0], "supervised", 90)
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert_eq!(
        refused.message,
        "Pi's terminal UI cannot enforce this thread's approvals; switch the thread to full \
         access to open it in the terminal."
    );
    assert!(core.tui_runs().is_empty());
    assert!(
        !fake.calls().iter().any(
            |call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == &threads[0])
        )
    );
    let native = host
        .store()
        .card(&threads[1])
        .unwrap()
        .engine_ref
        .unwrap()
        .id;
    let opened = open_tui(&host, &threads[1], "full", 90)
        .await
        .unwrap()
        .terminal
        .unwrap();
    assert_eq!(opened.argv, [bin, "--session", &native]);
    assert_eq!(core.tui_runs().len(), 1);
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
    assert_eq!(side_tui.argv.first().unwrap(), "/opt/test/codex");
    assert_eq!(
        side_tui.argv[side_tui.argv.len() - 2..],
        ["resume", &side_native]
    );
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

async fn start_child(host: &Host, parent: &ThreadId, key: &str) -> ThreadId {
    command(
        host,
        json!({"type":"start_thread", "kind":"worker", "parent":parent, "title":"child task",
        "modelSelection":{"instanceId":INSTANCE, "model":"test-model"}}),
        key,
    )
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

/// Run once and finish, so the thread has an engine session to hand off.
async fn first_run(host: &Host, fake: &FakeEngine, id: &ThreadId) {
    let (mut events, _) = host.watch_thread(id);
    send(host, id, "followup", "first").await.unwrap();
    line(&mut events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    assert!(fake.finish_turn(id, "done"));
    line(&mut events, |event| {
        matches!(event, LogEvent::RunFinished(_))
    })
    .await;
}

/// Until the core answered one more terminal.list than before (the actor's hold check).
async fn listed_after(lists: &mut tokio::sync::watch::Receiver<usize>, before: usize) {
    tokio::time::timeout(Duration::from_secs(5), lists.wait_for(|n| *n > before))
        .await
        .expect("hold check")
        .unwrap();
}

/// The person quits the TUI: hc finishes the terminal and tells its subscribers.
fn quit_tui(core: &FakeCore, terminal: &str) {
    core.finish(terminal, "exited", Some(0));
    core.event_with(
        "finished",
        terminal,
        json!({"reason":"exited", "exit_code":0}),
    );
}

/// P3-T: a send refused because the terminal UI holds the session applied nothing, so the UI's
/// Resend (same clientRequestId and arguments) after the terminal exits is accepted, once. The id
/// stays bound to its arguments, and the accepted reply is cached as before.
#[tokio::test]
async fn a_send_refused_by_the_tui_hold_is_accepted_when_resent_after_the_terminal_exits() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let driver = EngineDriver::Codex;
    let (host, fake) = host(root, &core.socket, &driver, 1).await;
    let id = create(
        &host,
        &driver,
        json!({"binaryPath":"/opt/test/codex", "homePath":root.join("home")}),
    )
    .await;
    first_run(&host, &fake, &id).await;
    let tui = open_tui(&host, &id, "open", 90)
        .await
        .unwrap()
        .terminal
        .unwrap();

    let refused = send(&host, &id, "followup", "resend").await.unwrap_err();
    assert_eq!(
        (refused.reason.as_str(), refused.message.as_str()),
        ("not_allowed", TUI_HOLDS)
    );
    assert_eq!(
        send(&host, &id, "steer", "resend")
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );

    quit_tui(&core, &tui.terminal_id);
    let (mut events, _) = host.watch_thread(&id);
    let accepted = send(&host, &id, "followup", "resend").await.unwrap();
    assert_eq!(accepted.deduped, None);
    assert!(accepted.input_id.is_some());
    line(&mut events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    let again = send(&host, &id, "followup", "resend").await.unwrap();
    assert_eq!(again.deduped, Some(true));
    assert_eq!(again.input_id, accepted.input_id);
    let recorded = host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter(|line| {
            matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id == "resend")
        })
        .count();
    assert_eq!(recorded, 1);
    host.shutdown().await;
}

#[tokio::test]
async fn merge_back_refused_by_tui_hold_can_retry_same_key() {
    use goat2_contracts::{
        FollowUpMode, ForkedFrom, RunFinished, RunOutcome, RunStarted, ThreadCreated, ThreadKind,
    };
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let driver = EngineDriver::Codex;
    let (host, fake) = host(root, &core.socket, &driver, 1).await;
    let target = create(
        &host,
        &driver,
        json!({"binaryPath":"/opt/test/codex", "homePath":root.join("home")}),
    )
    .await;
    first_run(&host, &fake, &target).await;
    let store = host.store();
    let card = store.card(&target).unwrap();
    let source = ThreadId::new("merge-source");
    store
        .create(
            &source,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "fork".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: Some(ForkedFrom {
                    thread_id: target.clone(),
                    epoch: Some(card.epoch),
                    seq: card.applied_seq,
                    run_id: None,
                }),
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
            },
        )
        .unwrap();
    store
        .append(
            &source,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: "merge-run".into(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(RunFinished {
                    run_id: "merge-run".into(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
    let tui = open_tui(&host, &target, "open", 90)
        .await
        .unwrap()
        .terminal
        .unwrap();
    let frame = || json!({"type":"merge_back", "threadId":source, "targetThreadId":target, "runId":"merge-run"});
    assert_eq!(
        command(&host, frame(), "merge-retry")
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    quit_tui(&core, &tui.terminal_id);
    let accepted = command(&host, frame(), "merge-retry").await.unwrap();
    let replay = command(&host, frame(), "merge-retry").await.unwrap();
    assert_eq!(accepted.input_id, replay.input_id);
    assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
        &line.event, LogEvent::InputAccepted(input) if input.client_request_id == "merge-retry"
    )).count(), 1);
    host.shutdown().await;
}

/// P3-T review P2: start_thread creates the thread, and a worker's `child.started` in its
/// parent's log, before it sends the first message. The new thread checks the terminal UI hold
/// first; when the terminal core cannot tell (here the stat of the TUI marker fails: its
/// `threads` folder is a file), that passing refusal comes back after the thread exists. It is
/// replayed for the clientRequestId: a repeat starts no second thread, writes no second
/// `child.started` and takes no second child slot.
#[tokio::test]
async fn a_start_whose_first_send_is_refused_is_replayed_without_a_second_thread() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let driver = EngineDriver::Codex;
    let terminal_dir = root.join("terminal-data");
    std::fs::create_dir_all(&terminal_dir).unwrap();
    std::fs::write(terminal_dir.join("threads"), b"not a folder").unwrap();
    let (host, _fake) = host_with_terminal_dir(root, &core.socket, &driver, 1, &terminal_dir).await;
    let parent = create(
        &host,
        &driver,
        json!({"binaryPath":"/opt/test/codex", "homePath":root.join("home")}),
    )
    .await;
    let start = json!({"type":"start_thread", "kind":"worker", "title":"child", "parent":parent,
        "modelSelection":{"instanceId":INSTANCE, "model":"test-model"}, "text":"task"});

    let refused = command(&host, start.clone(), "child").await.unwrap_err();
    assert_eq!(refused.reason, "not_available");
    assert!(
        refused.message.starts_with("Could not verify"),
        "{refused:?}"
    );
    assert_eq!(command(&host, start, "child").await.unwrap_err(), refused);

    let children = host
        .store()
        .cards()
        .iter()
        .filter(|card| card.parent.as_ref().is_some_and(|p| p.thread_id == parent))
        .count();
    assert_eq!(children, 1);
    let started = host
        .store()
        .read_after(&parent, 0)
        .unwrap()
        .into_iter()
        .filter(|line| matches!(line.event, LogEvent::ChildStarted(_)))
        .count();
    assert_eq!(started, 1);
    host.shutdown().await;
}

/// Lane E P2: a child's report queued while the terminal UI holds the parent starts the parent's
/// run when the UI exits, without another send.
#[tokio::test]
async fn a_child_report_queued_while_the_tui_holds_the_parent_runs_when_it_exits() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let driver = EngineDriver::Codex;
    let (host, fake) = host(root, &core.socket, &driver, 1).await;
    let parent = create(
        &host,
        &driver,
        json!({"binaryPath":"/opt/test/codex", "homePath":root.join("home")}),
    )
    .await;
    let child = start_child(&host, &parent, "child").await;
    first_run(&host, &fake, &parent).await;
    let tui = open_tui(&host, &parent, "open", 90)
        .await
        .unwrap()
        .terminal
        .unwrap();
    let starts = || {
        fake.calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Start { .. }))
            .count()
    };
    assert_eq!(starts(), 1);

    let (mut events, _) = host.watch_thread(&parent);
    let mut lists = core.lists();
    let before = *lists.borrow_and_update();
    let epoch = host.store().card(&child).unwrap().epoch;
    assert!(host.send(
        &parent,
        Msg::ChildResult {
            outcome: ChildOutcome {
                child_thread_id: child.clone(),
                child_run_id: None,
                status: ChildResultStatus::Completed,
                summary: "child done".into(),
                cursor: ThreadCursor { epoch, seq: 1 },
            },
            delivered_in_wait: false,
        },
    ));
    line(&mut events, |event| {
        matches!(event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("child:"))
    })
    .await;
    // The scheduler asked hc and found the session still open in the terminal.
    listed_after(&mut lists, before).await;
    assert_eq!(host.store().fold(&parent).unwrap().queued_inputs.len(), 1);
    assert_eq!(starts(), 1);

    quit_tui(&core, &tui.terminal_id);
    line(&mut events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    assert_eq!(starts(), 2);
    host.shutdown().await;
}

/// Lane E P3: a child result for a wait lost with the previous host is woken at restart even
/// while the terminal UI holds the parent (queued, never refused), and runs when the UI exits.
#[tokio::test]
async fn a_lost_wait_result_found_at_restart_queues_while_the_tui_holds_the_parent() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path();
    let core = FakeCore::start(vec![]).await;
    let driver = EngineDriver::Codex;
    let (host1, _) = host(root, &core.socket, &driver, 1).await;
    let parent = create(
        &host1,
        &driver,
        json!({"binaryPath":"/opt/test/codex", "homePath":root.join("home")}),
    )
    .await;
    let child = start_child(&host1, &parent, "child").await;
    let (mut events, _) = host1.watch_thread(&parent);
    send(&host1, &parent, "followup", "first").await.unwrap();
    line(&mut events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    // The run waited on its child, which reported into the wait; the run then ended without
    // completing, so the result never reached the engine.
    let epoch = host1.store().card(&child).unwrap().epoch;
    host1
        .append(
            &parent,
            vec![LogEvent::ChildReported(ChildReported {
                child_thread_id: child.clone(),
                child_run_id: None,
                status: ChildResultStatus::Completed,
                summary: "child done".into(),
                child_cursor: ThreadCursor { epoch, seq: 1 },
            })],
        )
        .unwrap();
    command(
        &host1,
        json!({"type":"stop_thread", "threadId":parent}),
        "stop",
    )
    .await
    .unwrap();
    line(&mut events, |event| {
        matches!(event, LogEvent::RunFinished(_))
    })
    .await;
    let tui = open_tui(&host1, &parent, "open", 90)
        .await
        .unwrap()
        .terminal
        .unwrap();
    host1.shutdown().await;
    drop(host1);

    let mut lists = core.lists();
    let before = *lists.borrow_and_update();
    let (host2, fake) = host(root, &core.socket, &driver, 2).await;
    let queued = host2.store().fold(&parent).unwrap().queued_inputs;
    assert_eq!(queued.len(), 1, "the lost result is queued, not refused");
    assert!(
        matches!(&queued[0].source, InputSource::Child { .. }),
        "{:?}",
        queued[0].source
    );
    let (mut events, _) = host2.watch_thread(&parent);
    listed_after(&mut lists, before).await;
    quit_tui(&core, &tui.terminal_id);
    line(&mut events, |event| {
        matches!(event, LogEvent::RunAccepted(_))
    })
    .await;
    assert!(
        fake.calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Start { .. }))
    );
    host2.shutdown().await;
}

/// A host that died mid hand-off leaves its relay directory; the next host start removes this
/// user's stale ones and nothing else.
#[test]
fn stale_relay_directories_are_swept() {
    let root = tempfile::tempdir().unwrap();
    let relay = |name: String| {
        let dir = root.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("s"), b"").unwrap();
        dir
    };
    let stale = relay(format!("g2-tui-{}", uuid::Uuid::new_v4()));
    let foreign = relay("g2-tui-not-a-relay".into());
    let file = root.path().join(format!("g2-tui-{}", uuid::Uuid::new_v4()));
    std::fs::write(&file, b"").unwrap();
    super::tui::sweep_relays_in(root.path(), Duration::from_secs(3600));
    assert!(
        stale.exists(),
        "a relay younger than the limit may still be in use"
    );
    super::tui::sweep_relays_in(root.path(), Duration::ZERO);
    assert!(!stale.exists());
    assert!(foreign.exists() && file.exists());
}

/// Real herdr-core, the real goat2-host launcher and a fake CLI:
/// GOAT2_HC_SMOKE_BIN=/path/to/hc cargo test -p goat2-host --lib terminal::tui_tests::real_hc -- --ignored
/// (after cargo build -p goat2-host). Runs its own isolated core, never the machine's default one.
#[tokio::test]
#[ignore = "needs a herdr-core binary in GOAT2_HC_SMOKE_BIN"]
async fn real_hc_launches_the_resumed_cli_with_the_relayed_environment_and_reports_its_exit() {
    let hc =
        std::path::PathBuf::from(std::env::var("GOAT2_HC_SMOKE_BIN").expect("GOAT2_HC_SMOKE_BIN"));
    // target/debug/deps/<test> -> target/debug/goat2-host
    let launcher = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("goat2-host");
    assert!(
        launcher.is_file(),
        "build goat2-host first: {}",
        launcher.display()
    );
    let root = tempfile::Builder::new()
        .prefix("hct")
        .tempdir_in("/tmp")
        .unwrap();
    let socket = root.path().join("c.sock");
    let state = root.path().join("state");
    let hc_command = |args: &[&str]| {
        std::process::Command::new(&hc)
            .args(args)
            .env("XDG_STATE_HOME", &state)
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("HC_SOCKET", &socket)
            .env("HC_SESSION", "s")
            .output()
            .unwrap()
    };
    let hc_run = |args: &[&str]| {
        let out = hc_command(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    /// Stops the isolated core however the test ends.
    struct StopCore<F: Fn(&[&str]) -> std::process::Output>(F);
    impl<F: Fn(&[&str]) -> std::process::Output> Drop for StopCore<F> {
        fn drop(&mut self) {
            let _ = (self.0)(&["server", "stop"]);
        }
    }
    hc_run(&["server", "start"]);
    let _stop = StopCore(hc_command);
    let data = root.path().join("data");
    std::fs::create_dir_all(data.join("threads/thr_tui")).unwrap();
    let mut terminals = TerminalService::new(TerminalConfig {
        data_dir: data.clone(),
        socket: socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    terminals.set_launcher(launcher);
    // The fake CLI records the arguments it was started with, then waits for a line.
    let argv_file = root.path().join("cli-argv");
    let script = "printf '%s\\n' \"$@\" > \"$G2_TUI_ARGV_FILE\"; printf 'relayed=%s socket=[%s]\\n' \"$G2_TUI_PROBE\" \"$GOAT2_TERMINAL_LAUNCH_SOCKET\"; printf 'cli-ready\\n'; read line; exit 0";
    let settings = format!(r#"{{"env":{{"ANTHROPIC_AUTH_TOKEN":"{ARG_SECRET}"}}}}"#);
    let launch = TerminalLaunch {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            script.into(),
            "fake-cli".into(),
            "-c".into(),
            format!("experimental_bearer_token={ARG_SECRET}").into(),
            "--settings".into(),
            settings.clone().into(),
            "resume".into(),
            "native-1".into(),
        ],
        env: [
            ("G2_TUI_PROBE".into(), "probe-ok".into()),
            ("G2_TUI_ARGV_FILE".into(), argv_file.clone().into()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ]
        .into(),
        display_args: vec!["resume".into(), "native-1".into()],
    };
    let info = terminals
        .open_tui("thr_tui", "/tmp", (80, 24), launch)
        .await
        .unwrap();
    assert_eq!(info.argv, ["/bin/sh", "resume", "native-1"]);
    assert!(terminals.tui_holds("thr_tui").await.unwrap());
    let opened = serde_json::to_string(&super::ws::summary(info.clone())).unwrap();
    let listed: Vec<_> = terminals
        .list("thr_tui")
        .await
        .unwrap()
        .into_iter()
        .map(super::ws::summary)
        .collect();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].argv, info.argv);
    let listed = serde_json::to_string(&listed).unwrap();
    for shown in [&opened, &listed] {
        assert!(!shown.contains(ARG_SECRET), "{shown}");
    }

    let mut finished = terminals.watch_finished();
    let mut sub = terminals
        .subscribe(&info.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    let mut shown = String::from_utf8_lossy(&sub.read.read.data).into_owned();
    while !shown.contains("cli-ready") {
        if let super::TerminalEvent::Output { data, .. } =
            tokio::time::timeout(Duration::from_secs(10), sub.events.recv())
                .await
                .expect("output")
                .unwrap()
        {
            shown.push_str(&String::from_utf8_lossy(&data));
        }
    }
    assert!(shown.contains("relayed=probe-ok socket=[]"), "{shown}");
    // The CLI got every relayed argument, the credential included.
    assert_eq!(
        std::fs::read_to_string(&argv_file).unwrap(),
        format!(
            "-c\nexperimental_bearer_token={ARG_SECRET}\n--settings\n{settings}\nresume\nnative-1\n"
        )
    );
    // hc keeps only the launcher, the program and the spent socket path: neither its answers nor
    // its registry on disk hold the relayed environment or arguments.
    let record = hc_run(&["get", &info.address]);
    assert!(record.contains("goat2.tui_args"), "{record}");
    let mut stored = String::new();
    let mut dirs = vec![state.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                stored.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
    }
    assert!(
        stored.contains("goat2.tui_args"),
        "hc's registry on disk: {stored}"
    );
    for text in [&record, &stored] {
        assert!(
            !text.contains("probe-ok") && !text.contains(ARG_SECRET),
            "{text}"
        );
    }

    terminals.write(&info.address, b"\r").await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), finished.changed())
        .await
        .expect("hc finished event")
        .unwrap();
    assert!(!terminals.tui_holds("thr_tui").await.unwrap());
}
