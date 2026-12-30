//! Regression tests for the 10-second `goat2-host` memory sampler event-loop stall
//! (`crates/goat2-host/src/core/mod.rs` `spawn_memory_sampler` / `sample_memory`).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_contracts::log::EngineItemLocator;
use goat2_contracts::{ProviderCapabilities, TurnItem};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, EngineInput, EngineSession, RequestAnswer,
    SessionSpec, SteerResult, TurnSettings, TurnStartResult,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::pressure::{Sample, Sampler};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

#[path = "support/start_thread.rs"]
mod start_thread;
use start_thread::start_thread;

#[derive(Debug)]
struct QuietMachine;

impl Sampler for QuietMachine {
    fn sample(&self) -> Sample {
        Sample {
            load_per_core: Some(0.2),
            memory_free_ratio: Some(0.5),
            ..Sample::default()
        }
    }
}

/// Wraps `FakeEngine` and runs `on_rss` on each `group_rss_bytes()` call. With `os_backed` its sessions
/// say that their memory comes from the process table, as real Unix sessions do.
#[derive(Clone)]
struct RssEngine {
    inner: FakeEngine,
    os_backed: bool,
    on_rss: Arc<dyn Fn() + Send + Sync>,
}

struct RssSession {
    inner: Box<dyn EngineSession>,
    engine: RssEngine,
}

#[async_trait]
impl EngineFactory for RssEngine {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        let mut handle = self.inner.start(spec).await?;
        handle.session = Box::new(RssSession {
            inner: handle.session,
            engine: self.clone(),
        });
        Ok(handle)
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }
}

#[async_trait]
impl EngineSession for RssSession {
    fn live_capabilities(&self) -> Option<goat2_contracts::ProviderCapabilities> {
        self.inner.live_capabilities()
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.inner.start_turn(inputs, settings).await
    }
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        self.inner.steer(turn_id, inputs).await
    }
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.inner.interrupt(turn_id).await
    }
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        self.inner.answer_request(key, answer).await
    }
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        self.inner.set_config(settings).await
    }
    async fn read_item(&self, locator: &EngineItemLocator) -> Result<TurnItem, EngineError> {
        self.inner.read_item(locator).await
    }
    fn group_rss_bytes(&self) -> Option<u64> {
        (self.engine.on_rss)();
        self.inner.group_rss_bytes()
    }
    fn uses_os_group_rss(&self) -> bool {
        self.engine.os_backed
    }
    fn process_group_id(&self) -> Option<i32> {
        self.inner.process_group_id()
    }
    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
}

/// A started host on this engine. It samples memory every `sample` and stops a session over `limit` bytes.
async fn host(dir: &std::path::Path, engine: RssEngine, limit: u64, sample: Duration) -> Host {
    let (store, _) = LaneAStore::open(dir).unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        memory_limit_bytes: limit,
        memory_sample: sample,
        pressure_sampler: Some(Arc::new(QuietMachine)),
        pressure_interval: Duration::from_secs(3600),
        ..HostOptions::new(dir.to_path_buf(), 1, "ui-token".into(), "/tmp".into())
    };
    let stall = StallRecorder::open(dir).unwrap();
    let host = Host::open(opts, Arc::new(store), Arc::new(engine), stall).unwrap();
    host.start(&[]).await.unwrap();
    host
}

#[tokio::test(flavor = "current_thread")]
async fn memory_sampler_does_not_stall_tokio_event_loop() {
    let runtime_thread = std::thread::current().id();
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    // The first sample says which thread it runs on, then blocks until it is released.
    let gate = std::sync::Mutex::new(Some((entered_tx, release_rx)));
    let engine = RssEngine {
        inner: fake.clone(),
        os_backed: false,
        on_rss: Arc::new(move || {
            let first = gate.lock().unwrap().take();
            if let Some((entered, release)) = first {
                let _ = entered.send(std::thread::current().id());
                let _ = release.recv_timeout(Duration::from_secs(5));
            }
        }),
    };
    let host = host(dir.path(), engine, 1_000_000_000, Duration::from_millis(30)).await;

    // Start one live session so the periodic memory sampler actually calls group_rss_bytes().
    let created = host
        .command(start_thread("c1", serde_json::json!({
            "title": "stall-probe", "modelSelection": {"instanceId": "codex", "model": "gpt-5.4"},
            "text": "go"
        })))
        .await
        .unwrap();
    let tid = created.thread_id.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fake.active_turn(&tid).is_none() {
        assert!(Instant::now() < deadline, "session did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Wait for the sampler to enter `group_rss_bytes()` and block on `release_rx`.
    // On the old unfixed code this would block the `current_thread` runtime and never yield here.
    let sampler_thread = tokio::time::timeout(Duration::from_secs(5), entered_rx)
        .await
        .expect("timed out waiting for memory sampler to run")
        .expect("sampler dropped without reporting thread id");
    assert_ne!(
        sampler_thread, runtime_thread,
        "memory sampler ran on the Tokio async runtime thread instead of spawn_blocking"
    );

    // While `group_rss_bytes()` is still blocked on the blocking pool, prove the single-threaded
    // Tokio runtime continues driving async timers with zero deadlock or stall.
    let mut async_ticks = 0;
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(5)).await;
        async_ticks += 1;
    }
    assert_eq!(async_ticks, 3);

    // Release the blocked sample and shut down cleanly.
    let _ = release_tx.send(());
    host.shutdown().await;
}

#[tokio::test]
async fn sample_memory_batches_os_sessions_into_single_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let fallback_rss_calls = Arc::new(AtomicUsize::new(0));
    let calls = fallback_rss_calls.clone();
    let engine = RssEngine {
        inner: fake.clone(),
        os_backed: true,
        on_rss: Arc::new(move || {
            calls.fetch_add(1, Ordering::SeqCst);
        }),
    };
    let host = host(dir.path(), engine, 1_000, Duration::from_secs(3600)).await;

    // With 0 live sessions, snapshot_os must not be invoked at all.
    let idle_snapshots = Arc::new(AtomicUsize::new(0));
    host.sample_memory_with_snapshot(|| {
        idle_snapshots.fetch_add(1, Ordering::SeqCst);
        Some(std::collections::HashMap::new())
    });
    assert_eq!(idle_snapshots.load(Ordering::SeqCst), 0);

    // Start 3 concurrent OS-backed sessions with distinct pgids.
    let mut tids = Vec::new();
    for i in 1..=3 {
        let created = host
            .command(start_thread(
                &format!("c-{i}"),
                serde_json::json!({
                    "title": format!("os-{i}"),
                    "modelSelection": {"instanceId": "codex", "model": "gpt-5.4"}, "text": "go"
                }),
            ))
            .await
            .unwrap();
        let tid = created.thread_id.unwrap();
        fake.set_pgid(&tid, 40_000 + i);
        tids.push(tid);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while tids.iter().any(|tid| fake.active_turn(tid).is_none()) {
        assert!(Instant::now() < deadline, "sessions did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // One single snapshot resolves all 3 sessions; pgid 40_002 exceeds 1_000 bytes.
    let snapshots = Arc::new(AtomicUsize::new(0));
    host.sample_memory_with_snapshot(|| {
        snapshots.fetch_add(1, Ordering::SeqCst);
        Some(std::collections::HashMap::from([
            (40_001, 200),
            (40_002, 5_000),
            (40_003, 300),
        ]))
    });

    assert_eq!(
        snapshots.load(Ordering::SeqCst),
        1,
        "expected O(1) snapshot"
    );
    assert_eq!(
        fallback_rss_calls.load(Ordering::SeqCst),
        0,
        "OS-backed sessions must not call per-session group_rss_bytes()"
    );
    let kill_deadline = Instant::now() + Duration::from_secs(5);
    while host.store().card(&tids[1]).unwrap().status != goat2_contracts::ThreadStatus::Failed {
        assert!(
            Instant::now() < kill_deadline,
            "over-limit thread not killed"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(fake.active_turn(&tids[0]).is_some());
    assert!(fake.active_turn(&tids[2]).is_some());
    host.shutdown().await;
}
