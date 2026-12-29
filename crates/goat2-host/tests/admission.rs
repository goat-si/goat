//! Dynamic run admission (owner decision 2026-11-29, PRD decisions.md): no fixed run cap; new
//! runs wait only while host pressure is critical, and then only behind the one new run critical
//! pressure admits while it starts (G15, v1 EffectOutbox.ts:215-219 @916b5ccc1b2: the slot frees
//! once the engine accepts that run's turn, or its start ends without one); they show why and
//! start when the slot frees or pressure clears; running work is never stopped.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind, ThreadStatus};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::TurnStartResult;
use goat2_host::engine::fake::{FakeEngine, FakeScript, ProbeHold};
use goat2_host::pressure::{KernelPressure, Level, Sample, Sampler, Settings};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

/// A machine whose readings the test sets.
#[derive(Debug, Default)]
struct Scripted(Mutex<Sample>, std::sync::atomic::AtomicUsize);

impl Sampler for Scripted {
    fn sample(&self) -> Sample {
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.0.lock().unwrap().clone()
    }
}

impl Scripted {
    fn set(&self, sample: Sample) {
        *self.0.lock().unwrap() = sample;
    }

    /// Readings taken so far.
    fn reads(&self) -> usize {
        self.1.load(std::sync::atomic::Ordering::SeqCst)
    }
}

fn calm() -> Sample {
    Sample {
        load_per_core: Some(0.2),
        memory_free_ratio: Some(0.5),
        ..Sample::default()
    }
}

/// Load-only critical pressure retains the legacy single-start lane.
fn load_critical() -> Sample {
    Sample {
        load_per_core: Some(4.0),
        memory_free_ratio: Some(0.5),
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
    setup_with_disk_reader(None, None, Duration::from_secs(30)).await
}

async fn setup_with_disk_reader(
    disk_reader: Option<goat2_host::core::DiskReader>,
    max_runs: Option<usize>,
    idle_stop: Duration,
) -> T {
    setup_with_policy(disk_reader, max_runs, idle_stop, None).await
}

async fn setup_with_policy(
    disk_reader: Option<goat2_host::core::DiskReader>,
    max_runs: Option<usize>,
    idle_stop: Duration,
    hard_admission: Option<bool>,
) -> T {
    let disk_test = disk_reader.is_some();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let machine = Arc::new(Scripted::default());
    machine.set(calm());
    let mut opts = HostOptions {
        disk_reader,
        idle_stop,
        memory_sample: Duration::from_secs(3600),
        max_runs,
        pressure_sampler: Some(machine.clone()),
        // v1's thresholds with the sustain and recovery windows shrunk to test time.
        pressure_settings: Settings {
            sustain: Duration::from_millis(1),
            recover: Duration::from_millis(1),
            critical_recover: Duration::from_millis(1),
            ..Settings::default()
        },
        pressure_interval: Duration::from_millis(20),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
            .with_worktree_runtime(std::sync::Arc::new(
                goat2_host::worktree::WorktreeRuntimeDispatch,
            ))
            .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
    };
    if let Some(enabled) = hard_admission {
        opts.pressure_settings.hard_admission_enabled = enabled;
        if enabled {
            // A hard reading must hold immediately, without waiting for soft sustain.
            opts.pressure_settings.sustain = Duration::from_secs(60);
        }
    }
    if disk_test {
        opts.max_starts = 1;
    }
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

#[tokio::test]
async fn stale_disk_observations_requeue_with_backoff_then_retry() {
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let reader_reads = reads.clone();
    let reader = Arc::new(move |path: &std::path::Path| {
        if path == std::path::Path::new("/tmp") {
            reader_reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        Some((100_000_000_000, 200_000_000_000))
    });
    let t = setup_with_disk_reader(Some(reader), Some(1), Duration::from_secs(30)).await;
    t.host.set_disk_sequence_floor_for_test(u64::MAX - 1);
    let id = start_thread(&t, "stale-disk").await;
    eventually("both bounded cwd reads", || {
        reads.load(std::sync::atomic::Ordering::SeqCst) >= 2
    })
    .await;
    eventually("stale grant released", || t.host.admission().running == 0).await;
    assert!(!running(&t, &id));
    assert!(!t.fake.calls().iter().any(|call| matches!(call,
        goat2_host::engine::fake::FakeCall::Start { thread_id, .. } if thread_id == &id
    )));
    let before = reads.load(std::sync::atomic::Ordering::SeqCst);
    t.host.set_disk_sequence_floor_for_test(0);
    eventually("run retried", || running(&t, &id)).await;
    assert!(reads.load(std::sync::atomic::Ordering::SeqCst) > before);
    t.host.shutdown().await;
}

#[tokio::test]
async fn stale_disk_after_start_slot_requeues_with_backoff_then_retry() {
    let gate = Arc::new((Mutex::new((0usize, false)), std::sync::Condvar::new()));
    let reader_gate = gate.clone();
    let reader = Arc::new(move |path: &std::path::Path| {
        if path == std::path::Path::new("/tmp") {
            let (lock, changed) = &*reader_gate;
            let mut state = lock.lock().unwrap();
            state.0 += 1;
            changed.notify_all();
            while state.0 >= 3 && !state.1 {
                let (next, timeout) = changed
                    .wait_timeout(state, Duration::from_secs(10))
                    .unwrap();
                state = next;
                if timeout.timed_out() {
                    break;
                }
            }
        }
        Some((100_000_000_000, 200_000_000_000))
    });
    let t = setup_with_disk_reader(Some(reader), Some(2), Duration::from_secs(30)).await;
    t.fake.hold_starts(true);
    let first = start_thread(&t, "stale-slot-first").await;
    eventually("first engine holds slot", || t.fake.starts_in_flight() == 1).await;
    let second = start_thread(&t, "stale-slot-second").await;
    eventually("second start admitted", || t.host.admitted_starts() == 2).await;
    assert!(
        t.host
            .start_queued_input(&second, &goat2_contracts::InputId::new("absent"))
            .await
            .is_err()
    );
    t.fake.hold_starts(false);
    eventually("first running", || running(&t, &first)).await;
    eventually("slot recheck held", || gate.0.lock().unwrap().0 == 3).await;
    t.host.set_disk_sequence_floor_for_test(u64::MAX - 1);
    {
        let mut state = gate.0.lock().unwrap();
        state.1 = true;
        gate.1.notify_all();
    }
    eventually("stale slot grant released", || {
        t.host.admission().running == 1
    })
    .await;
    assert!(!t.fake.calls().iter().any(|call| matches!(call,
        goat2_host::engine::fake::FakeCall::Start { thread_id, .. } if thread_id == &second
    )));
    let before = gate.0.lock().unwrap().0;
    t.host.set_disk_sequence_floor_for_test(0);
    eventually("second retries", || running(&t, &second)).await;
    assert!(gate.0.lock().unwrap().0 > before);
    t.host.shutdown().await;
}

#[tokio::test]
async fn overflow_requeues_a_granted_run_and_rechecks_its_cwd() {
    overflow_requeues_run(false, false).await;
}

#[tokio::test]
async fn overflow_requeues_a_warm_run_and_rechecks_its_cwd() {
    overflow_requeues_run(true, false).await;
}

#[tokio::test]
async fn hard_pressure_requeues_a_granted_cold_run() {
    overflow_requeues_run(false, true).await;
}

#[tokio::test]
async fn hard_pressure_requeues_a_granted_warm_run() {
    overflow_requeues_run(true, true).await;
}

async fn overflow_requeues_run(warm: bool, hard: bool) {
    let blocked_read = if warm { 2 } else { 1 };
    let gate = Arc::new((
        Mutex::new((0usize, false, false)),
        std::sync::Condvar::new(),
    ));
    let reader_gate = gate.clone();
    let reader = Arc::new(move |path: &std::path::Path| {
        let (lock, changed) = &*reader_gate;
        let mut state = lock.lock().unwrap();
        if path == std::path::Path::new("/tmp") {
            state.0 += 1;
            changed.notify_all();
            while state.0 >= blocked_read && !state.1 {
                let (next, timeout) = changed
                    .wait_timeout(state, Duration::from_secs(10))
                    .unwrap();
                state = next;
                if timeout.timed_out() {
                    break;
                }
            }
            Some((
                if warm && !hard {
                    20_000_000_000
                } else {
                    100_000_000_000
                },
                200_000_000_000,
            ))
        } else if path == std::path::Path::new("/overflow-critical") && !state.2 {
            Some((1_000_000_000, 200_000_000_000))
        } else if path.to_string_lossy().starts_with("/overflow-fill-") {
            Some((20_000_000_000, 200_000_000_000))
        } else {
            Some((100_000_000_000, 200_000_000_000))
        }
    });
    let t = setup_with_policy(Some(reader), Some(1), Duration::from_secs(30), Some(true)).await;
    let passes = disk_monitor_idle(&t).await;
    let id = start_thread(&t, "overflow-pending").await;
    if warm {
        eventually("first run", || running(&t, &id)).await;
        assert!(t.fake.finish_turn(&id, "done"));
        eventually("first run finished", || !running(&t, &id)).await;
        let send = serde_json::json!({"type":"send_input","reqId":"warm-overflow","clientRequestId":"warm-overflow","threadId":id,"text":"again","mode":"followup"});
        t.host
            .command(serde_json::from_value(send).unwrap())
            .await
            .unwrap();
    }
    eventually("cwd read is held", || {
        gate.0.lock().unwrap().0 == blocked_read
    })
    .await;
    if hard {
        t.machine.set(Sample {
            thermal_critical: Some(true),
            ..calm()
        });
        eventually("hard pressure", || t.host.pressure().hard_hold).await;
    } else {
        for n in 0..if warm { 14 } else { 15 } {
            t.host
                .check_start_disk(std::path::Path::new(&format!("/overflow-fill-{n}")))
                .await;
        }
        t.host
            .check_start_disk(std::path::Path::new("/overflow-critical"))
            .await;
        assert!(t.host.disk_overflow_active());
    }
    {
        let mut state = gate.0.lock().unwrap();
        state.1 = true;
        gate.1.notify_all();
    }
    eventually("previously granted run requeues", || {
        t.host.admission().waiting == 1
    })
    .await;
    assert_eq!(
        t.host.host_status().unwrap().admission.waiting_thread_ids,
        vec![id.clone()],
        "the held run is named even when disk overflow holds admission"
    );
    hold_onset_disk_pass(&t, passes).await;
    let held_reads = gate.0.lock().unwrap().0;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        gate.0.lock().unwrap().0,
        held_reads,
        "reads must not spin while held"
    );
    assert_eq!(
        t.host.disk_monitor_passes_for_test(),
        passes + 1,
        "one disk pass per hold onset"
    );
    assert!(!running(&t, &id));
    assert_eq!(
        t.host
            .store()
            .read_after(&id, 0)
            .unwrap()
            .iter()
            .filter(|line| matches!(line.event, goat2_contracts::LogEvent::RunStarted(_)))
            .count(),
        usize::from(warm)
    );
    assert_eq!(
        t.fake
            .calls()
            .iter()
            .filter(|call| matches!(call,
                goat2_host::engine::fake::FakeCall::Start { thread_id, .. } if thread_id == &id
            ))
            .count(),
        usize::from(warm)
    );
    if hard {
        t.machine.set(Sample {
            thermal_critical: Some(false),
            ..calm()
        });
    } else {
        gate.0.lock().unwrap().2 = true;
        tokio::time::timeout(Duration::from_secs(10), async {
            while t.host.disk_overflow_active() {
                t.host
                    .check_start_disk(std::path::Path::new("/overflow-critical"))
                    .await;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("overflow recovers");
    }
    eventually("run starts after overflow clears", || running(&t, &id)).await;
    assert!(
        gate.0.lock().unwrap().0 > held_reads,
        "cwd was not checked after re-admission"
    );
    t.host.shutdown().await;
}

#[tokio::test]
async fn overflow_requeues_a_cold_start_after_waiting_for_a_start_slot() {
    pressure_requeues_after_start_slot(false).await;
}

/// The disk monitor's first pass, which reads only the data dir, is done: until the hold starts
/// nothing else wakes it inside these tests (its timed pass is a minute or more away).
async fn disk_monitor_idle(t: &T) -> u64 {
    eventually("disk monitor's first pass", || {
        t.host.disk_monitor_passes_for_test() >= 1
    })
    .await;
    t.host.disk_monitor_passes_for_test()
}

/// A hold onset wakes the disk monitor for one pass over every tracked volume, the run's cwd
/// included. That pass may join the held cwd read or, on a loaded machine, read the cwd again
/// after the release; either way it finishes before the held run's reads are counted.
async fn hold_onset_disk_pass(t: &T, before: u64) {
    eventually("the hold onset's disk pass", || {
        t.host.disk_monitor_passes_for_test() > before
    })
    .await;
}

#[tokio::test]
async fn hard_pressure_requeues_a_cold_start_after_waiting_for_a_start_slot() {
    pressure_requeues_after_start_slot(true).await;
}

async fn pressure_requeues_after_start_slot(hard: bool) {
    let gate = Arc::new((
        Mutex::new((0usize, false, false)),
        std::sync::Condvar::new(),
    ));
    let reader_gate = gate.clone();
    let reader = Arc::new(move |path: &std::path::Path| {
        let (lock, changed) = &*reader_gate;
        let mut state = lock.lock().unwrap();
        if path == std::path::Path::new("/tmp") {
            state.0 += 1;
            changed.notify_all();
            while state.0 >= 3 && !state.1 {
                let (next, timeout) = changed
                    .wait_timeout(state, Duration::from_secs(10))
                    .unwrap();
                state = next;
                if timeout.timed_out() {
                    break;
                }
            }
            Some((100_000_000_000, 200_000_000_000))
        } else if (path == std::path::Path::new("/overflow-critical") && state.2)
            || (!path.to_string_lossy().starts_with("/overflow-fill-")
                && path != std::path::Path::new("/overflow-critical"))
        {
            Some((100_000_000_000, 200_000_000_000))
        } else if path.to_string_lossy().starts_with("/overflow-fill-") {
            Some((20_000_000_000, 200_000_000_000))
        } else {
            Some((1_000_000_000, 200_000_000_000))
        }
    });
    let t = setup_with_policy(Some(reader), Some(2), Duration::from_secs(30), Some(true)).await;
    let passes = disk_monitor_idle(&t).await;
    t.fake.hold_starts(true);
    let first = start_thread(&t, "overflow-slot-first").await;
    eventually("first engine holds slot", || t.fake.starts_in_flight() == 1).await;
    let second = start_thread(&t, "overflow-slot-second").await;
    eventually("second start admitted", || t.host.admitted_starts() == 2).await;
    assert!(
        t.host
            .start_queued_input(&second, &goat2_contracts::InputId::new("absent"))
            .await
            .is_err()
    );
    t.fake.hold_starts(false);
    eventually("first running", || running(&t, &first)).await;
    eventually("slot recheck held", || gate.0.lock().unwrap().0 == 3).await;
    if hard {
        t.machine.set(Sample {
            thermal_critical: Some(true),
            ..calm()
        });
        eventually("hard pressure", || t.host.pressure().hard_hold).await;
    } else {
        for n in 0..15 {
            t.host
                .check_start_disk(std::path::Path::new(&format!("/overflow-fill-{n}")))
                .await;
        }
        t.host
            .check_start_disk(std::path::Path::new("/overflow-critical"))
            .await;
        assert!(t.host.disk_overflow_active());
    }
    {
        let mut state = gate.0.lock().unwrap();
        state.1 = true;
        gate.1.notify_all();
    }
    eventually("slot waiter requeues", || t.host.admission().waiting == 1).await;
    hold_onset_disk_pass(&t, passes).await;
    let held_reads = gate.0.lock().unwrap().0;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        gate.0.lock().unwrap().0,
        held_reads,
        "reads must not spin while held"
    );
    assert_eq!(
        t.host.disk_monitor_passes_for_test(),
        passes + 1,
        "one disk pass per hold onset"
    );
    assert!(
        !t.host
            .store()
            .read_after(&second, 0)
            .unwrap()
            .iter()
            .any(|line| matches!(line.event, goat2_contracts::LogEvent::RunStarted(_)))
    );
    assert!(!t.fake.calls().iter().any(|call| matches!(call,
        goat2_host::engine::fake::FakeCall::Start { thread_id, .. } if thread_id == &second
    )));
    if hard {
        t.machine.set(Sample {
            thermal_critical: Some(false),
            ..calm()
        });
    } else {
        gate.0.lock().unwrap().2 = true;
        tokio::time::timeout(Duration::from_secs(10), async {
            while t.host.disk_overflow_active() {
                t.host
                    .check_start_disk(std::path::Path::new("/overflow-critical"))
                    .await;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("overflow recovers");
    }
    eventually("second starts after recovery", || running(&t, &second)).await;
    assert!(
        gate.0.lock().unwrap().0 > held_reads,
        "cwd was not rechecked"
    );
    t.host.shutdown().await;
}

#[tokio::test]
async fn disk_read_precedes_cold_start_and_stop_cancels_it() {
    let gate = Arc::new((
        Mutex::new((Vec::<std::path::PathBuf>::new(), false)),
        std::sync::Condvar::new(),
    ));
    let reader_gate = gate.clone();
    let t = setup_with_disk_reader(
        Some(Arc::new(move |path| {
            if path != std::path::Path::new("/tmp") {
                return Some((100_000_000_000, 200_000_000_000));
            }
            let (lock, changed) = &*reader_gate;
            let mut state = lock.lock().unwrap();
            state.0.push(path.to_path_buf());
            changed.notify_all();
            while !state.1 {
                let (next, timeout) = changed
                    .wait_timeout(state, Duration::from_secs(10))
                    .unwrap();
                state = next;
                if timeout.timed_out() {
                    break;
                }
            }
            Some((100_000_000_000, 200_000_000_000))
        })),
        Some(1),
        Duration::from_secs(30),
    )
    .await;
    let id = start_thread(&t, "disk-cancel").await;
    eventually("disk read started", || !gate.0.lock().unwrap().0.is_empty()).await;
    assert_eq!(gate.0.lock().unwrap().0[0], std::path::Path::new("/tmp"));
    assert!(!running(&t, &id));
    let stop = serde_json::json!({"type":"stop_thread","reqId":"stop","clientRequestId":"disk-stop","threadId":id});
    tokio::time::timeout(
        Duration::from_secs(3),
        t.host.command(serde_json::from_value(stop).unwrap()),
    )
    .await
    .expect("actor remains responsive")
    .unwrap();
    {
        let mut state = gate.0.lock().unwrap();
        state.1 = true;
        gate.1.notify_all();
    }
    let other = start_thread(&t, "disk-after-cancel").await;
    eventually("another run acquires a permit", || running(&t, &other)).await;
    assert!(!running(&t, &id));
    assert!(!t.fake.calls().iter().any(|call| matches!(call,
        goat2_host::engine::fake::FakeCall::Start { thread_id, .. } if thread_id == &id
    )));
    t.host.shutdown().await;
}

#[tokio::test]
async fn disk_read_precedes_each_warm_run() {
    let gate = Arc::new((Mutex::new((0usize, false)), std::sync::Condvar::new()));
    let reader_gate = gate.clone();
    let t = setup_with_disk_reader(
        Some(Arc::new(move |path| {
            if path == std::path::Path::new("/tmp") {
                let (lock, changed) = &*reader_gate;
                let mut state = lock.lock().unwrap();
                state.0 += 1;
                changed.notify_all();
                while state.0 >= 2 && !state.1 {
                    let (next, timeout) = changed
                        .wait_timeout(state, Duration::from_secs(10))
                        .unwrap();
                    state = next;
                    if timeout.timed_out() {
                        break;
                    }
                }
            }
            Some((100_000_000_000, 200_000_000_000))
        })),
        Some(1),
        Duration::from_secs(30),
    )
    .await;
    let id = start_thread(&t, "disk-warm").await;
    eventually("first run", || running(&t, &id)).await;
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("first run finished", || !running(&t, &id)).await;
    let send = serde_json::json!({"type":"send_input","reqId":"second","clientRequestId":"disk-warm-second","threadId":id,"text":"again","mode":"followup"});
    t.host
        .command(serde_json::from_value(send).unwrap())
        .await
        .unwrap();
    eventually("second disk read", || gate.0.lock().unwrap().0 >= 2).await;
    assert!(!running(&t, &id));
    {
        let mut state = gate.0.lock().unwrap();
        state.1 = true;
        gate.1.notify_all();
    }
    eventually("second run", || running(&t, &id)).await;
    t.host.shutdown().await;
}

#[tokio::test]
async fn disk_read_precedes_resuming_a_cold_session() {
    let gate = Arc::new((Mutex::new((0usize, false)), std::sync::Condvar::new()));
    let reader_gate = gate.clone();
    let reader = Arc::new(move |path: &std::path::Path| {
        if path == std::path::Path::new("/tmp") {
            let (lock, changed) = &*reader_gate;
            let mut state = lock.lock().unwrap();
            state.0 += 1;
            while state.0 >= 2 && !state.1 {
                let (next, timeout) = changed
                    .wait_timeout(state, Duration::from_secs(10))
                    .unwrap();
                state = next;
                if timeout.timed_out() {
                    break;
                }
            }
        }
        Some((100_000_000_000, 200_000_000_000))
    });
    let t = setup_with_disk_reader(Some(reader), Some(1), Duration::from_millis(150)).await;
    let id = start_thread(&t, "disk-cold-resume").await;
    eventually("first run", || running(&t, &id)).await;
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("idle session shut down", || {
        t.fake.calls().iter().any(|call| {
            matches!(call,
                goat2_host::engine::fake::FakeCall::Shutdown { thread_id } if thread_id == &id
            )
        })
    })
    .await;
    assert!(t.host.store().card(&id).unwrap().engine_ref.is_some());
    let send = serde_json::json!({"type":"send_input","reqId":"resume","clientRequestId":"disk-resume","threadId":id,"text":"again","mode":"followup"});
    t.host
        .command(serde_json::from_value(send).unwrap())
        .await
        .unwrap();
    eventually("resume disk read", || gate.0.lock().unwrap().0 >= 2).await;
    assert_eq!(
        t.fake
            .calls()
            .iter()
            .filter(|call| matches!(call,
                goat2_host::engine::fake::FakeCall::Start { thread_id, .. } if thread_id == &id
            ))
            .count(),
        1
    );
    {
        let mut state = gate.0.lock().unwrap();
        state.1 = true;
        gate.1.notify_all();
    }
    eventually("resumed run", || running(&t, &id)).await;
    assert!(t.fake.calls().iter().any(|call| matches!(call,
        goat2_host::engine::fake::FakeCall::Start { thread_id, resume: Some(_), .. } if thread_id == &id
    )));
    t.host.shutdown().await;
}

#[tokio::test]
async fn disk_read_is_rechecked_after_waiting_for_a_start_slot() {
    let gate = Arc::new((Mutex::new((0usize, false)), std::sync::Condvar::new()));
    let reader_gate = gate.clone();
    let reader = Arc::new(move |path: &std::path::Path| {
        if path == std::path::Path::new("/tmp") {
            let (lock, changed) = &*reader_gate;
            let mut state = lock.lock().unwrap();
            state.0 += 1;
            changed.notify_all();
            while state.0 >= 3 && !state.1 {
                let (next, timeout) = changed
                    .wait_timeout(state, Duration::from_secs(10))
                    .unwrap();
                state = next;
                if timeout.timed_out() {
                    break;
                }
            }
        }
        Some((100_000_000_000, 200_000_000_000))
    });
    let t = setup_with_disk_reader(Some(reader), Some(2), Duration::from_secs(30)).await;
    t.fake.hold_starts(true);
    let first = start_thread(&t, "disk-slot-first").await;
    eventually("first engine holds start slot", || {
        t.fake.starts_in_flight() == 1
    })
    .await;
    let second = start_thread(&t, "disk-slot-second").await;
    eventually("second start admitted", || t.host.admitted_starts() == 2).await;
    // The rejected request is an actor mailbox barrier after the second start was admitted.
    assert!(
        t.host
            .start_queued_input(&second, &goat2_contracts::InputId::new("absent"))
            .await
            .is_err()
    );
    t.fake.hold_starts(false);
    eventually("first engine starts", || running(&t, &first)).await;
    eventually("disk read after slot wait", || {
        gate.0.lock().unwrap().0 >= 3
    })
    .await;
    let stop = serde_json::json!({"type":"stop_thread","reqId":"slot-stop","clientRequestId":"slot-stop","threadId":second});
    tokio::time::timeout(
        Duration::from_secs(3),
        t.host.command(serde_json::from_value(stop).unwrap()),
    )
    .await
    .expect("stop while slot read waits")
    .unwrap();
    {
        let mut state = gate.0.lock().unwrap();
        state.1 = true;
        gate.1.notify_all();
    }
    assert!(t.fake.finish_turn(&first, "done"));
    let third = start_thread(&t, "disk-slot-third").await;
    eventually("another engine starts", || running(&t, &third)).await;
    assert!(!t.fake.calls().iter().any(|call| matches!(call,
        goat2_host::engine::fake::FakeCall::Start { thread_id, .. } if thread_id == &second
    )));
    t.host.shutdown().await;
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn start_thread(t: &T, key: &str) -> ThreadId {
    t.host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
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
            workspace_strategy: None,
            project_id: None,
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

/// G15: the one new run critical pressure admits, kept starting: the returned hold leaves its
/// start_turn (and every later one) unanswered until it is released, so the run keeps the
/// critical slot.
async fn starting_slot_holder(t: &T) -> (ThreadId, ProbeHold) {
    let hold = t.fake.hold_all_turn_starts();
    let slot = start_thread(t, "critical-slot").await;
    eventually("the one new run is starting", || {
        t.fake.turn_starts_held_by_all() == 1
    })
    .await;
    (slot, hold)
}

async fn critical(t: &T) {
    t.machine.set(load_critical());
    eventually("critical", || t.host.pressure().level == Level::Critical).await;
}

#[tokio::test]
async fn default_critical_memory_uses_the_legacy_single_start_lane() {
    let t = setup().await;
    t.machine.set(Sample {
        memory_free_ratio: Some(0.01),
        ..calm()
    });
    eventually("critical memory", || {
        t.host.pressure().level == Level::Critical
    })
    .await;
    assert!(!t.host.pressure().hard_hold, "hard admission is opt-in");
    let (first, hold) = starting_slot_holder(&t).await;
    let second = start_thread(&t, "memory-waiter").await;
    eventually("second waits behind the first start", || {
        t.host.admission().held_by_pressure == vec![second.clone()]
    })
    .await;
    assert!(!running(&t, &second));
    hold.release();
    eventually("first starts", || running(&t, &first)).await;
    eventually("second starts", || running(&t, &second)).await;
}

#[tokio::test]
async fn hard_resources_hold_the_first_run_until_a_healthy_reading() {
    let cases = [
        (
            "memory",
            Sample {
                memory_free_ratio: Some(0.01),
                ..calm()
            },
            calm(),
        ),
        (
            "commit",
            Sample {
                commit_ratio: Some(0.99),
                ..calm()
            },
            Sample {
                commit_ratio: Some(0.1),
                ..calm()
            },
        ),
        (
            "disk",
            Sample {
                disk_available_bytes: Some(1),
                disk_total_bytes: Some(100_000_000_000),
                ..calm()
            },
            Sample {
                disk_available_bytes: Some(90_000_000_000),
                disk_total_bytes: Some(100_000_000_000),
                ..calm()
            },
        ),
        (
            "thermal",
            Sample {
                thermal_critical: Some(true),
                ..calm()
            },
            Sample {
                thermal_critical: Some(false),
                ..calm()
            },
        ),
    ];
    assert_eq!(
        Settings::default().critical_recover,
        Duration::from_secs(90)
    );
    for (name, critical, healthy) in cases {
        let t = setup_with_policy(None, None, Duration::from_secs(30), Some(true)).await;
        t.machine.set(critical);
        eventually("hard pressure", || t.host.pressure().hard_hold).await;
        let held = start_thread(&t, name).await;
        eventually("first run held", || {
            t.host.admission().held_by_pressure == vec![held.clone()]
        })
        .await;
        assert_eq!(status(&t, &held), ThreadStatus::Queued, "{name}");
        assert!(!running(&t, &held), "{name}");
        let status = t.host.host_status().expect("host status");
        assert_eq!(
            status.admission.waiting_thread_ids,
            vec![held.clone()],
            "{name}"
        );
        assert!(
            status.pressure.reasons.iter().any(|reason| {
                reason.message.contains(name)
                    && reason
                        .message
                        .contains("observed healthy for 0.001 seconds")
            }),
            "{name}: {:?}",
            status.pressure.reasons
        );
        t.machine.set(healthy);
        eventually("run starts on recovery", || running(&t, &held)).await;
        assert!(t.host.admission().held_by_pressure.is_empty(), "{name}");
        assert_eq!(
            t.host
                .store()
                .read_after(&held, 0)
                .unwrap()
                .iter()
                .filter(|line| matches!(line.event, goat2_contracts::LogEvent::RunStarted(_)))
                .count(),
            1,
            "{name} starts exactly once"
        );
    }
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
async fn critical_pressure_admits_one_starting_run_and_holds_the_rest_with_a_reason_until_it_clears()
 {
    let t = setup().await;
    let busy = start_thread(&t, "already-running").await;
    eventually("the first run", || running(&t, &busy)).await;

    t.machine.set(load_critical());
    eventually("critical", || t.host.pressure().level == Level::Critical).await;
    let snapshot = t.host.pressure();
    assert_eq!(
        snapshot.busy_message(),
        format!(
            "{}: load 4 per core (threshold 3)",
            goat2_host_kit::pressure::Snapshot::host_busy_label()
        )
    );

    // G15: one new run is admitted while critical; work already running does not count. Its
    // turn is not accepted yet, so it keeps the slot.
    let (slot, hold) = starting_slot_holder(&t).await;
    let held = start_thread(&t, "held").await;
    eventually("held by pressure", || {
        t.host.admission().held_by_pressure == vec![held.clone()]
    })
    .await;
    assert!(!t.host.admits_new_run(), "the critical slot is taken");
    assert_eq!(
        status(&t, &held),
        ThreadStatus::Queued,
        "it reads as waiting"
    );
    // Running work is never stopped, and the end of a run that does not hold the critical slot
    // does not let a new one in.
    assert!(running(&t, &busy));
    assert!(t.fake.finish_turn(&busy, "done"));
    eventually("the first run ended", || t.host.admission().running == 1).await;
    assert_eq!(t.host.admission().held_by_pressure, vec![held.clone()]);

    // Pressure clears while the slot holder is still starting: the held run is admitted too.
    t.machine.set(calm());
    eventually("the held run is admitted", || {
        t.fake.turn_starts_held_by_all() == 2
    })
    .await;
    assert_eq!(t.host.pressure().level, Level::Ok);
    assert!(t.host.admission().held_by_pressure.is_empty());
    hold.release();
    eventually("both run", || running(&t, &slot) && running(&t, &held)).await;
}

/// A start still waiting for the engine when the host turns critical holds the critical slot
/// until its turn is accepted (v1 EffectExecutionFences.ts:109-113 @916b5ccc1b2 counts every
/// executing start under the reduced capacity, whenever it was claimed).
#[tokio::test]
async fn a_start_in_flight_when_the_host_turns_critical_holds_the_slot_until_accepted() {
    let t = setup().await;
    let hold = t.fake.hold_all_turn_starts();
    let early = start_thread(&t, "early").await;
    eventually("the early run is starting", || {
        t.fake.turn_starts_held_by_all() == 1
    })
    .await;
    critical(&t).await;
    let next = start_thread(&t, "next").await;
    eventually("held by pressure", || {
        t.host.admission().held_by_pressure == vec![next.clone()]
    })
    .await;
    assert_eq!(
        t.fake.turn_starts_held_by_all(),
        1,
        "only the early start is out"
    );
    hold.release();
    eventually("both run", || running(&t, &early) && running(&t, &next)).await;
    assert_eq!(t.host.pressure().level, Level::Critical);
}

/// G15 follow-up (owner decision 2026-11-30, v1 parity): a start that ends without an accepted
/// turn (declined, refused, no answer, or stopped while its engine starts) gives the critical
/// slot back at once, and the waiting run starts while the host is still critical.
#[tokio::test]
async fn a_start_that_ends_before_its_turn_is_accepted_frees_the_critical_slot() {
    let answers = [
        TurnStartResult::Declined {
            reason: "declined".into(),
        },
        TurnStartResult::RefusedUnowned {
            reason: "refused".into(),
        },
        TurnStartResult::Unknown {
            reason: "no answer".into(),
        },
    ];
    for answer in answers {
        let what = format!("{answer:?}");
        let t = setup().await;
        critical(&t).await;
        let (first, hold) = starting_slot_holder(&t).await;
        t.fake.push_turn_result(&first, answer);
        let second = start_thread(&t, "second").await;
        eventually("held by pressure", || {
            t.host.admission().held_by_pressure == vec![second.clone()]
        })
        .await;
        hold.release();
        eventually(&format!("the waiting run starts after {what}"), || {
            running(&t, &second)
        })
        .await;
        assert!(!running(&t, &first), "{what}: the first turn never ran");
        assert_eq!(t.host.pressure().level, Level::Critical, "{what}");
        assert!(t.host.admission().held_by_pressure.is_empty(), "{what}");
    }

    // Stopped while its engine process starts (before any turn was asked for).
    let t = setup().await;
    critical(&t).await;
    t.fake.hold_starts(true);
    let first = start_thread(&t, "first").await;
    eventually("the first engine is starting", || {
        t.fake.starts_in_flight() == 1
    })
    .await;
    let second = start_thread(&t, "second").await;
    eventually("held by pressure", || {
        t.host.admission().held_by_pressure == vec![second.clone()]
    })
    .await;
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "stop-first".into(),
            thread_id: first.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("the waiting run is admitted", || {
        t.fake.starts_in_flight() == 2
    })
    .await;
    assert!(t.host.admission().held_by_pressure.is_empty());
    t.fake.hold_starts(false);
    eventually("the waiting run starts", || running(&t, &second)).await;
    assert!(!running(&t, &first), "the stopped start never ran");
    assert_eq!(t.host.pressure().level, Level::Critical);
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

/// A Mac's memory is judged by its kernel's pressure level (lane goat2_fleet_macos_memory_pressure):
/// with 1% of its pages free while the kernel says normal it is only caching and keeps admitting;
/// the kernel's critical level holds new runs like any critical reading.
#[tokio::test]
async fn a_mac_that_is_only_caching_admits_and_its_kernels_critical_level_holds() {
    let t = setup_with_policy(None, None, Duration::from_secs(30), Some(true)).await;
    t.machine.set(Sample {
        load_per_core: Some(0.21),
        memory_free_ratio: Some(0.01),
        kernel_memory_pressure: Some(KernelPressure::Normal),
        swap_bytes_per_sec: Some(0.0),
        macos: true,
        ..Sample::default()
    });
    eventually("the caching reading is read", || {
        t.host.pressure().load_per_core == Some(0.21)
    })
    .await;
    // Readings are taken and fed one after another, 20 ms apart: once three more were taken, at
    // least two more were fed, well past the 1 ms sustain, so a level this reading could raise
    // has risen by now.
    let seen = t.machine.reads();
    eventually("three more readings", || t.machine.reads() >= seen + 3).await;
    let caching = start_thread(&t, "caching").await;
    eventually("it runs", || running(&t, &caching)).await;
    assert_eq!(t.host.pressure().level, Level::Ok);
    assert!(t.host.admits_new_run());

    t.machine.set(Sample {
        load_per_core: Some(0.2),
        memory_free_ratio: Some(0.1),
        kernel_memory_pressure: Some(KernelPressure::Critical),
        swap_bytes_per_sec: Some(0.0),
        macos: true,
        ..Sample::default()
    });
    eventually("critical", || t.host.pressure().level == Level::Critical).await;
    assert!(
        t.host
            .pressure()
            .busy_message()
            .contains("macOS memory pressure critical")
    );
    let held = start_thread(&t, "held").await;
    eventually("first run held by pressure", || {
        t.host.admission().held_by_pressure == vec![held.clone()]
    })
    .await;
    assert_eq!(status(&t, &held), ThreadStatus::Queued);
    assert!(!running(&t, &held));
    t.machine.set(Sample {
        macos: true,
        ..calm()
    });
    let seen = t.machine.reads();
    eventually("unknown readings arrive", || t.machine.reads() >= seen + 3).await;
    assert_eq!(t.host.admission().held_by_pressure, vec![held.clone()]);
    assert!(!running(&t, &held));
    t.machine.set(Sample {
        kernel_memory_pressure: Some(KernelPressure::Normal),
        macos: true,
        ..calm()
    });
    eventually("the held run starts on recovery", || running(&t, &held)).await;
    assert!(t.host.admission().held_by_pressure.is_empty());
}

#[tokio::test]
async fn the_host_status_value_names_held_threads_and_serializes_as_lane_cs_frame() {
    let t = setup().await;
    let mut watch = t.host.watch_host_status();
    let calm_value = t.host.host_status().unwrap();
    assert_eq!(
        calm_value.pressure.level,
        goat2_contracts::HostPressureLevel::Ok
    );
    assert_eq!(calm_value.admission.max_runs, None);

    t.machine.set(load_critical());
    eventually("critical", || t.host.pressure().level == Level::Critical).await;
    let (_slot, _hold) = starting_slot_holder(&t).await;
    let held = start_thread(&t, "held").await;
    eventually("held by pressure", || {
        t.host.host_status().unwrap().admission.waiting_thread_ids == vec![held.clone()]
    })
    .await;
    assert!(
        watch.has_changed().unwrap(),
        "readings and admission wake the feed"
    );
    watch.borrow_and_update();
    let value = t.host.host_status().unwrap();
    assert_eq!(
        value.pressure.level,
        goat2_contracts::HostPressureLevel::Critical
    );
    assert_eq!(
        value.pressure.reasons[0].message,
        "load 4 per core (threshold 3)"
    );
    assert_eq!(value.admission.waiting, 1);
    let frame = serde_json::to_value(goat2_contracts::HostFrame::HostStatus {
        vault_fence: None,
        contracts_version: goat2_contracts::HOST_CONTRACTS_VERSION,
        remote_thread_commands: false,
        remote_secret_answers: false,
        decision_free_text: false,
        push: false,
        launch_pages: false,
        cross_machine_launch_pages: false,
        descendant_pages: false,
        fleet_thread_pages: false,
        archived_pages: false,
        zero_idle_bootstrap: false,
        remote_assets: false,
        remote_artifacts: false,
        artifact_library: false,
        remote_artifact_library: false,
        artifact_shares: false,
        artifact_ai: false,
        thread_groups: false,
        external_jobs: false,
        codex_hooks: false,
        board_ws: false,
        board_ws_v2: false,
        mobile_routine_crud: false,
        board_resolve: false,
        remote_skills: false,
        remote_projects: false,
        checkpoint_revert_markers: false,
        remote_preview: false,
        fleet_usage: false,
        sub_id: "s".into(),
        provider_routes: Vec::new(),
        pressure: value.pressure,
        disk: value.disk,
        admission: value.admission,
        folders_not_responding: value.folders_not_responding,
        phones: None,
        workspace_files_thread_scope: false,
        remote_panels: false,
        remote_mark_read: false,
        mark_read_many: false,
        read_attended: false,
        remote_delete_archive: false,
        multi_folder_threads: false,
        remote_side_chat_fork: false,
        checkpoint_restore_plan: false,
        remote_more_thread_commands: false,
        remote_thread_workspace: false,
        remote_remove_worktree: false,
        remote_worktree_scripts: false,
        remote_conversation_branching: false,
        storage_cleanup_background: false,
        remote_merge_and_receipts: false,
        soft_delete_receipts: None,
        remote_settings: false,
        remote_provider_setup: false,
        remote_provider_flows: false,
        secret_intake: false,
        machine_check: false,
        secret_providers: false,
        project_servers: false,
        remote_storage: false,
        remote_skills_mcp: false,
        remote_mcp_edit: false,
        remote_source_control: false,
        remote_computer_use: false,
        remote_devices: false,
        remote_memory: false,
        remote_board: false,
        execution_machine_defaults: false,
        remote_bots: false,
        remote_routines: false,
        remote_secrets: false,
        remote_fleet_routing: false,
        remote_usage_ledger: false,
        keybindings: false,
        appearance_sync: false,
        appearance_review: false,
        theme_studio: false,
        storage_measure: false,
        storage_compact: false,
        keep_awake_while_agents_work: false,
        artifacts: false,
        lan_connections: None,
        pool_owner: None,
        pool_main: None,
        pool_brain: None,
        computer_use_apps: false,
        desktop_apps: false,
        computer_use_permissions: false,
        computer_use_permission_guide: false,
        screen_relay: false,
        screen_relay_cap_update: false,
        screen_relay_ready: false,
        screen_relay_owner_metadata: false,
        screen_relay_refusal_diagnostic: false,
        git_text_generation: false,
        forge: false,
        vcs_live_status: false,
        thread_pr_tracking: false,
        git_pull: false,
        secrets: false,
        slack_channel: false,
        bot_channels: false,
        sidecars: false,
        remote_thread_context: false,
        remote_vault: false,
        bot_stall_alerts: false,
        bot_stall_stop: false,
        bot_work_ledger: false,
        ssh_connect: false,
        bot_proposals: false,
        code_join: false,
        machine_invite: false,
        code_joins: Vec::new(),
        account_join_approvals: Vec::new(),
        phone_account_admits_push: false,
        phone_account_admits: Vec::new(),
        phone_sign_key_binds_push: false,
        phone_sign_key_binds: Vec::new(),
        tailnet_peers: false,
        bot_tools: false,
        bot_skills_denylist: false,
        bot_turn_economy: false,
        bot_cache_keepwarm: false,
        machine_identity: false,
        thread_find: false,
        multi_account_settings: false,
        cloud_agents: false,
        conversation_branching: false,
        dev_import: None,
        pull_request_methods: Vec::new(),
        bot_model_policy: false,
        bot_chat_tabs: false,
        quoted_reply: false,
        remote_bot_revision: None,
    })
    .expect("passes the contract's checks");
    assert_eq!(frame["type"], "host_status");
    assert_eq!(frame["pressure"]["reasons"][0]["signal"], "load");
    assert_eq!(frame["admission"]["waitingThreadIds"][0], held.as_str());
    assert!(frame["admission"]["maxRuns"].is_null());
}

#[tokio::test]
async fn a_thread_stopped_while_held_by_pressure_no_longer_reads_as_waiting() {
    let t = setup().await;
    t.machine.set(load_critical());
    eventually("critical", || t.host.pressure().level == Level::Critical).await;
    let (_slot, _hold) = starting_slot_holder(&t).await;
    let held = start_thread(&t, "held").await;
    eventually("held by pressure", || {
        t.host.admission().held_by_pressure == vec![held.clone()]
    })
    .await;
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "stop-held".into(),
            thread_id: held.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("withdrawn", || {
        t.host.admission().held_by_pressure.is_empty()
    })
    .await;
    assert_eq!(t.host.admission().waiting, 0);
    // Clearing the pressure starts nothing for the stopped thread.
    t.machine.set(calm());
    eventually("ok", || t.host.pressure().level == Level::Ok).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!running(&t, &held));
}

#[tokio::test]
async fn a_slow_engine_start_is_not_host_pressure() {
    // Admission review P1: an actor handler that awaits a slow start_turn is recorded as a slow
    // handler, not a runtime stall; with the real sampler it must not make the host critical.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let stall = StallRecorder::open(&path).unwrap();
    let sampler = goat2_host::pressure::SystemSampler::new(path.clone(), Some(stall.clone()));
    sampler.sample();
    stall.record("actor", 16_000, serde_json::json!({"msg": "started"}));
    let sample = sampler.sample();
    assert_eq!(sample.event_loop_delay_ms, Some(0), "{sample:?}");
    let mut state = goat2_host::pressure::State::new(std::time::SystemTime::now());
    state.step(
        &Sample {
            event_loop_delay_ms: sample.event_loop_delay_ms,
            ..Sample::default()
        },
        &Settings::default(),
        std::time::SystemTime::now(),
    );
    assert_eq!(state.level, Level::Ok);
}

/// Admission3 review: stopping a thread held by pressure wakes the admission feed
/// at once. Only the monitor's first reading is automatic (interval 1 h); later readings are fed
/// by hand, so the only thing that can wake the feed after the subscription is the stop.
#[tokio::test]
async fn a_stop_while_held_wakes_the_admission_feed_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let machine = Arc::new(Scripted::default());
    machine.set(load_critical());
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        memory_sample: Duration::from_secs(3600),
        max_runs: None,
        pressure_sampler: Some(machine.clone()),
        pressure_settings: Settings {
            sustain: Duration::from_millis(1),
            recover: Duration::from_millis(1),
            critical_recover: Duration::from_millis(1),
            ..Settings::default()
        },
        pressure_interval: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
            .with_worktree_runtime(std::sync::Arc::new(
                goat2_host::worktree::WorktreeRuntimeDispatch,
            ))
            .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let t = T {
        host,
        fake,
        machine,
        _dir: dir,
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    for _ in 0..3 {
        t.host.pressure_reading(&load_critical());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    eventually("critical", || t.host.pressure().level == Level::Critical).await;
    let (_slot, _hold) = starting_slot_holder(&t).await;
    let held = start_thread(&t, "held").await;
    eventually("held by pressure", || {
        t.host.admission().held_by_pressure == vec![held.clone()]
    })
    .await;
    let mut feed = t.host.watch_admission();
    feed.borrow_and_update();
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "stop-held".into(),
            thread_id: held.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), feed.changed())
        .await
        .expect("the stop wakes the admission feed")
        .unwrap();
    assert!(t.host.admission().held_by_pressure.is_empty());
    assert_eq!(t.host.admission().waiting, 0);
}
