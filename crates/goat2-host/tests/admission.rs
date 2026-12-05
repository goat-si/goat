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
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn start_thread(t: &T, key: &str) -> ThreadId {
    t.host
        .command(ClientFrame::StartThread {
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
    t.machine.set(memory_critical());
    eventually("critical", || t.host.pressure().level == Level::Critical).await;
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

    t.machine.set(memory_critical());
    eventually("critical", || t.host.pressure().level == Level::Critical).await;
    let snapshot = t.host.pressure();
    assert_eq!(
        snapshot.busy_message(),
        "This Mac is busy: memory 1% free (threshold 5%)"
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
    let t = setup().await;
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
    assert_eq!(
        t.host.pressure().busy_message(),
        "This Mac is busy: macOS memory pressure critical"
    );
    let (slot, hold) = starting_slot_holder(&t).await;
    let held = start_thread(&t, "held").await;
    eventually("held by pressure", || {
        t.host.admission().held_by_pressure == vec![held.clone()]
    })
    .await;
    t.machine.set(calm());
    eventually("the held run is admitted", || {
        t.fake.turn_starts_held_by_all() == 2
    })
    .await;
    hold.release();
    eventually("both run", || running(&t, &slot) && running(&t, &held)).await;
}

#[tokio::test]
async fn the_host_status_value_names_held_threads_and_serializes_as_lane_cs_frame() {
    let t = setup().await;
    let mut watch = t
        .host
        .watch_host_status()
        .expect("the host serves host status");
    let calm_value = t.host.host_status().unwrap();
    assert_eq!(
        calm_value.pressure.level,
        goat2_contracts::HostPressureLevel::Ok
    );
    assert_eq!(calm_value.admission.max_runs, None);

    t.machine.set(memory_critical());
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
        "memory 1% free (threshold 5%)"
    );
    assert_eq!(value.admission.waiting, 1);
    let frame = serde_json::to_value(goat2_contracts::HostFrame::HostStatus {
        remote_thread_commands: false,
        remote_secret_answers: false,
        decision_free_text: false,
        push: false,
        remote_assets: false,
        remote_skills: false,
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
        remote_delete_archive: false,
        remote_side_chat_fork: false,
        remote_more_thread_commands: false,
        remote_thread_workspace: false,
        remote_remove_worktree: false,
        remote_merge_and_receipts: false,
        soft_delete_receipts: None,
        remote_settings: false,
        keybindings: false,
        storage_measure: false,
        keep_awake_while_agents_work: false,
        computer_use_apps: false,
        desktop_apps: false,
        computer_use_permissions: false,
        computer_use_permission_guide: false,
        screen_relay: false,
        screen_relay_ready: false,
        git_text_generation: false,
        forge: false,
        vcs_live_status: false,
        thread_pr_tracking: false,
        git_pull: false,
        secrets: false,
        slack_channel: false,
        remote_thread_context: false,
        bot_stall_alerts: false,
        bot_work_ledger: false,
        ssh_connect: false,
        code_join: false,
        code_joins: Vec::new(),
        tailnet_peers: false,
        bot_tools: false,
        machine_identity: false,
        dev_import: None,
        pull_request_methods: Vec::new(),
        bot_model_policy: false,
    })
    .expect("passes the contract's checks");
    assert_eq!(frame["type"], "host_status");
    assert_eq!(frame["pressure"]["reasons"][0]["signal"], "memory");
    assert_eq!(frame["admission"]["waitingThreadIds"][0], held.as_str());
    assert!(frame["admission"]["maxRuns"].is_null());
}

#[tokio::test]
async fn a_thread_stopped_while_held_by_pressure_no_longer_reads_as_waiting() {
    let t = setup().await;
    t.machine.set(memory_critical());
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
    machine.set(memory_critical());
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        memory_sample: Duration::from_secs(3600),
        max_runs: None,
        pressure_sampler: Some(machine.clone()),
        pressure_settings: Settings {
            sustain: Duration::from_millis(1),
            recover: Duration::from_millis(1),
            ..Settings::default()
        },
        pressure_interval: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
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
        t.host.pressure_reading(&memory_critical());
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
