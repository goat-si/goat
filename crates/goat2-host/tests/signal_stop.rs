//! SIGTERM is an explicit stop decided under the lifecycle lock (lane R-L, final reviews cdfd3e8de3
//! and a3d3d2f7ab): while the shutdown it starts is under way, a detach is refused with 409, never
//! answered 200 by a host that then exits. Its own test binary: the test signals itself.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_detach_while_a_sigterm_shutdown_is_under_way_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let port = running.ready.port;
    let thread = running
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            kind: ThreadKind::User,
            title: Some("held".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while fake.active_turn(&thread).is_none() {
        assert!(Instant::now() < deadline, "the engine never ran");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Its engine does not stop: the shutdown stays under way for its budget.
    fake.hang_shutdown(&thread);

    // As goat2-host's main: the signal handlers, then shutdown once a stop is heard.
    let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel();
    goat2_host::lifecycle::stop_on_signals(running.lifecycle.clone(), stop_tx);
    let shutdown = tokio::spawn(async move {
        let why = stop_rx.recv().await;
        running.shutdown().await;
        why
    });
    // SAFETY: signals this test process; the handler above is installed.
    unsafe {
        libc::kill(libc::getpid(), libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while !fake
        .calls()
        .iter()
        .any(|c| matches!(c, FakeCall::Shutdown { thread_id } if thread_id == &thread))
    {
        assert!(Instant::now() < deadline, "shutdown never began");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let response = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}/lifecycle/detach"))
        .bearer_auth("ui-secret")
        .send()
        .await
        .expect("the host answers while its shutdown is under way");
    assert_eq!(
        response.status().as_u16(),
        409,
        "a detach after SIGTERM is refused"
    );
    assert_eq!(shutdown.await.unwrap(), Some("terminate"));
}
