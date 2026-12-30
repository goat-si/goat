//! SIGTERM is an explicit stop decided under the lifecycle lock (lane R-L, final reviews cdfd3e8de3
//! and a3d3d2f7ab): while the shutdown it starts is under way, a detach is refused with 409, never
//! answered 200 by a host that then exits. Its own test binary: the test signals itself.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_host::api::WsHost;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};

#[path = "support/fake_config.rs"]
mod fake_config;
#[path = "support/start_thread.rs"]
mod start_thread;
use fake_config::fake_config;
use start_thread::start_thread;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_detach_while_a_sigterm_shutdown_is_under_way_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let cfg = fake_config(dir.path());
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let port = running.ready.port;
    let thread = running
        .host
        .command(start_thread(
            "c1",
            serde_json::json!({"title": "held", "text": "go"}),
        ))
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
