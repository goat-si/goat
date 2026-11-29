//! Dynamic run admission (owner decision 2026-11-29, PRD decisions.md): no fixed run cap; new
//! runs wait only while host pressure is critical, show why, and start when it clears; running
//! work is never stopped.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind, ThreadStatus};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::pressure::{Level, Sample, Sampler, Settings};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

/// A machine whose readings the test sets.
#[derive(Debug, Default)]
struct Scripted(Mutex<Sample>);

impl Sampler for Scripted {
    fn sample(&self) -> Sample {
        self.0.lock().unwrap().clone()
    }
}

impl Scripted {
    fn set(&self, sample: Sample) {
        *self.0.lock().unwrap() = sample;
    }
}

fn calm() -> Sample {
    Sample {
        load_per_core: Some(0.2),
        memory_free_ratio: Some(0.5),
        ..Sample::default()
    }
}

/// v1's critical memory reading (5% free or less).
fn memory_critical() -> Sample {
    Sample {
        load_per_core: Some(0.2),
        memory_free_ratio: Some(0.01),
        ..Sample::default()
    }
}

struct T {
    host: Host,
    fake: FakeEngine,
    machine: Arc<Scripted>,
    _dir: tempfile::TempDir,
}

async fn setup() -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let machine = Arc::new(Scripted::default());
    machine.set(calm());
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        memory_sample: Duration::from_secs(3600),
        max_runs: None,
        pressure_sampler: Some(machine.clone()),
        // v1's thresholds with the sustain and recovery windows shrunk to test time.
        pressure_settings: Settings {
            sustain: Duration::from_millis(1),
            recover: Duration::from_millis(1),
            ..Settings::default()
        },
        pressure_interval: Duration::from_millis(20),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T {
        host,
        fake,
        machine,
        _dir: dir,
    }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn start_thread(t: &T, key: &str) -> ThreadId {
    t.host
        .command(ClientFrame::StartThread {
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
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
        })
        .await
        .unwrap()
        .thread_id
        .unwrap()
}

fn running(t: &T, id: &ThreadId) -> bool {
    t.fake.active_turn(id).is_some()
}

fn status(t: &T, id: &ThreadId) -> ThreadStatus {
    t.host.store().card(id).unwrap().status
}

#[tokio::test]
async fn runs_start_beyond_the_old_cap_of_four_while_pressure_is_ok() {
    let t = setup().await;
    let mut ids = Vec::new();
    for i in 0..7 {
        ids.push(start_thread(&t, &format!("calm-{i}")).await);
    }
    eventually("all seven run", || ids.iter().all(|id| running(&t, id))).await;
    let admission = t.host.admission();
    assert_eq!(admission.running, 7);
    assert_eq!(admission.max_runs, None);
    assert!(admission.held_by_pressure.is_empty());
}

#[tokio::test]
async fn critical_pressure_holds_new_runs_with_a_reason_and_they_start_when_it_clears() {
    let t = setup().await;
    let busy = start_thread(&t, "already-running").await;
    eventually("the first run", || running(&t, &busy)).await;

    t.machine.set(memory_critical());
    eventually("critical", || t.host.pressure().level == Level::Critical).await;
    let snapshot = t.host.pressure();
    assert_eq!(
        snapshot.busy_message(),
        "This Mac is busy: memory 1% free (threshold 5%)"
    );

    let held = start_thread(&t, "held").await;
    eventually("held by pressure", || {
        t.host.admission().held_by_pressure == vec![held.clone()]
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!running(&t, &held), "no new run while critical");
    assert_eq!(
        status(&t, &held),
        ThreadStatus::Queued,
        "it reads as waiting"
    );
    // Running work is never stopped, and a run that ends does not let a new one in.
    assert!(running(&t, &busy));
    assert!(t.fake.finish_turn(&busy, "done"));
    eventually("the first run ended", || !running(&t, &busy)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!running(&t, &held));

    t.machine.set(calm());
    eventually("the held run starts", || running(&t, &held)).await;
    assert_eq!(t.host.pressure().level, Level::Ok);
    assert!(t.host.admission().held_by_pressure.is_empty());
}

#[tokio::test]
async fn elevated_pressure_still_admits_new_runs() {
    let t = setup().await;
    t.machine.set(Sample {
        load_per_core: Some(2.0),
        memory_free_ratio: Some(0.5),
        ..Sample::default()
    });
    eventually("elevated", || t.host.pressure().level == Level::Elevated).await;
    let id = start_thread(&t, "elevated").await;
    eventually("it runs", || running(&t, &id)).await;
}
