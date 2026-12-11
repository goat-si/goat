use super::*;
use goat2_fleet::probe::DiskVolumeKey;

#[test]
fn saturated_disk_tracking_respects_disabled_hard_policy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(path).unwrap().0);
    let mut opts = HostOptions::new_with_pressure_rollout(
        path.to_owned(),
        1,
        "ui-token".into(),
        path.display().to_string(),
        false,
    );
    opts.disk_reader = Some(Arc::new(|_| Some((1 << 30, 1024 << 30))));
    let host = host_with_options(opts, store, path);
    let now = std::time::SystemTime::now();
    let interval = Duration::from_secs(60);
    for n in 0..16 {
        host.apply_disk_read_at(
            &path.join(format!("v{n}")),
            Some((DiskVolumeKey::Device(n), 1 << 30, 1024 << 30)),
            interval,
            now,
            Some(n + 1),
        );
    }
    let extra = path.join("extra");
    host.apply_disk_read_at(&extra, None, interval, now, Some(17));
    assert!(!host.new_run_pressure_held());
    host.inner
        .pressure
        .disk_sequence_floor
        .store(18, std::sync::atomic::Ordering::Relaxed);
    host.apply_disk_read_at(
        &extra,
        Some((DiskVolumeKey::Device(99), 1 << 30, 1024 << 30)),
        interval,
        now,
        Some(18),
    );
    assert!(!host.new_run_pressure_held());
    host.apply_disk_read_at(
        &extra,
        Some((DiskVolumeKey::Device(99), 1 << 30, 1024 << 30)),
        interval,
        now,
        Some(19),
    );
    assert!(!host.pressure().hard_hold);
    assert!(!host.new_run_pressure_held());
    assert!(host.admits_new_run());
}

#[test]
fn saturated_disk_tracking_holds_and_recovers_when_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let host = host(path);
    let now = std::time::SystemTime::now();
    let interval = Duration::from_secs(30);
    let total = 1024_u64 << 30;
    for n in 0..16 {
        host.apply_disk_read_at(
            &path.join(format!("v{n}")),
            Some((DiskVolumeKey::Device(n), 40 << 30, total)),
            interval,
            now,
            Some(n + 1),
        );
    }
    let extra = path.join("extra");
    host.apply_disk_read_at(&extra, None, interval, now, Some(17));
    assert!(!host.new_run_pressure_held());
    host.inner
        .pressure
        .disk_sequence_floor
        .store(18, std::sync::atomic::Ordering::Relaxed);
    host.apply_disk_read_at(
        &extra,
        Some((DiskVolumeKey::Device(99), 1 << 30, total)),
        interval,
        now,
        Some(18),
    );
    assert!(!host.new_run_pressure_held());
    host.apply_disk_read_at(
        &extra,
        Some((DiskVolumeKey::Device(99), 1 << 30, total)),
        interval,
        now,
        Some(19),
    );
    assert!(host.pressure().hard_hold);
    assert!(host.new_run_pressure_held());
    let mut first = host.inner.sched.acquire(sched::Priority::Human);
    let mut second = host.inner.sched.acquire(sched::Priority::Human);
    assert!(matches!(
        first.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    assert!(matches!(
        second.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    for (seq, seconds) in [(20, 30), (21, 60), (22, 90), (23, 120)] {
        host.apply_disk_read_at(
            &extra,
            Some((DiskVolumeKey::Device(99), 500 << 30, total)),
            interval,
            now + Duration::from_secs(seconds),
            Some(seq),
        );
    }
    assert!(!host.new_run_pressure_held());
    assert!(!host.pressure().hard_hold);
    assert!(first.try_recv().is_ok());
}

#[test]
fn default_policy_does_not_hard_hold_first_critical_sample() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(path).unwrap().0);
    let mut opts = HostOptions::new_with_pressure_rollout(
        path.to_owned(),
        1,
        "ui-token".into(),
        path.display().to_string(),
        false,
    );
    opts.pressure_settings.critical_recover = Duration::from_secs(7);
    let host = host_with_options(opts, store, path);
    assert!(!host.disk_preflight_enabled());
    assert!(!host.adaptive_resource_sampling_enabled());
    assert_eq!(
        host.inner.opts.pressure_settings.critical_recover,
        Duration::from_secs(7)
    );
    let sample = crate::pressure::Sample {
        kernel_memory_pressure: Some(crate::pressure::KernelPressure::Critical),
        ..Default::default()
    };
    host.pressure_reading(&sample);
    assert!(!host.new_run_pressure_held());
    assert!(!host.pressure().hard_hold);
    assert_eq!(host.pressure().level, crate::pressure::Level::Ok);
    let snapshot = host.inner.pressure.monitor.feed_resources(
        &sample,
        Duration::from_secs(300),
        std::time::SystemTime::now() + host.inner.opts.pressure_settings.sustain,
    );
    host.publish_pressure(snapshot);
    assert_eq!(host.pressure().level, crate::pressure::Level::Critical);
    let mut first = host.inner.sched.acquire(sched::Priority::Human);
    let permit = first.try_recv().expect("first critical start is admitted");
    let mut second = host.inner.sched.acquire(sched::Priority::Human);
    assert!(matches!(
        second.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    drop(permit);
}

#[test]
fn injected_disk_reader_does_not_enable_hard_resource_admission() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(path).unwrap().0);
    let mut opts = HostOptions::new_with_pressure_rollout(
        path.to_owned(),
        1,
        "ui-token".into(),
        path.display().to_string(),
        false,
    );
    opts.disk_reader = Some(Arc::new(|_| Some((500 << 30, 1024 << 30))));
    let host = host_with_options(opts, store, path);
    assert!(host.disk_preflight_enabled());
    assert!(!host.adaptive_resource_sampling_enabled());
    host.pressure_reading(&crate::pressure::Sample {
        kernel_memory_pressure: Some(crate::pressure::KernelPressure::Critical),
        ..Default::default()
    });
    assert!(!host.new_run_pressure_held());
    assert_eq!(host.pressure().level, crate::pressure::Level::Ok);
}

#[test]
fn same_level_hard_hold_reaches_admission_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let mut snapshot = crate::pressure::Snapshot::quiet(std::time::SystemTime::now());
    snapshot.level = crate::pressure::Level::Critical;
    host.publish_pressure(snapshot.clone());
    assert!(!host.inner.sched.hard_pressure_held());
    snapshot.hard_hold = true;
    host.publish_pressure(snapshot.clone());
    assert!(host.inner.sched.hard_pressure_held());
    assert!(!host.admits_new_run());
    snapshot.hard_hold = false;
    host.publish_pressure(snapshot);
    assert!(!host.inner.sched.hard_pressure_held());
}

#[test]
fn first_measured_critical_sample_closes_gate_and_reports_reason() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    assert!(host.adaptive_resource_sampling_enabled());
    assert!(host.inner.opts.pressure_settings.hard_admission_enabled);
    host.pressure_reading(&crate::pressure::Sample {
        kernel_memory_pressure: Some(crate::pressure::KernelPressure::Critical),
        ..Default::default()
    });
    assert!(host.new_run_pressure_held());
    assert!(!host.admits_new_run());
    assert!(host.pressure().hard_hold);
    assert!(
        host.pressure()
            .reasons
            .iter()
            .any(|r| r.signal == crate::pressure::Signal::Memory)
    );
}

#[tokio::test(start_paused = true)]
async fn first_resource_sample_wait_publishes_hard_hold_before_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(&path).unwrap().0);
    let mut opts = HostOptions::new_with_pressure_rollout(
        path.clone(),
        1,
        "ui-token".into(),
        path.display().to_string(),
        false,
    );
    opts.pressure_settings.hard_admission_enabled = true;
    opts.disk_reader = Some(Arc::new(|_| Some((500 << 30, 1024 << 30))));
    let host = host_with_options(opts, store, &path);
    let waiting = {
        let host = host.clone();
        tokio::spawn(async move { host.check_start_disk_with_resource_gate(&path, true).await })
    };
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished());
    host.pressure_resources_at_interval(
        &crate::pressure::Sample {
            kernel_memory_pressure: Some(crate::pressure::KernelPressure::Critical),
            ..Default::default()
        },
        Duration::from_secs(30),
    );
    assert!(waiting.await.unwrap());
    assert!(host.new_run_pressure_held());
    assert!(!host.admits_new_run());
}

#[tokio::test(start_paused = true)]
async fn first_resource_sample_wait_times_out_for_retry() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    assert!(
        !host
            .wait_for_first_resource_sample(Duration::from_secs(10))
            .await
    );
    assert!(!host.has_resource_reading());
}

#[tokio::test(start_paused = true)]
async fn hard_latch_wakes_idle_disk_monitor_and_keeps_fast_cadence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(&path).unwrap().0);
    let mut opts = HostOptions::new_with_pressure_rollout(
        path.clone(),
        1,
        "ui-token".into(),
        path.display().to_string(),
        false,
    );
    opts.pressure_settings.hard_admission_enabled = true;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    opts.disk_reader = Some(Arc::new(move |_| {
        let _ = tx.send(());
        Some((500 << 30, 1024 << 30))
    }));
    let host = host_with_options(opts, store, &path);
    let mut updates = host.watch_pressure();
    host.spawn_disk_monitor(tokio::time::Instant::now());
    rx.recv().await.unwrap();
    updates.changed().await.unwrap();
    host.pressure_reading(&crate::pressure::Sample {
        kernel_memory_pressure: Some(crate::pressure::KernelPressure::Critical),
        ..Default::default()
    });
    updates.changed().await.unwrap();
    let latched_at = tokio::time::Instant::now();
    rx.recv().await.unwrap();
    // discipline-allow: test-wall-clock moved unchanged from core/mod.rs
    assert!(tokio::time::Instant::now().duration_since(latched_at) <= Duration::from_secs(1));
    updates.changed().await.unwrap();
    let sampled_at = tokio::time::Instant::now();
    rx.recv().await.unwrap();
    // discipline-allow: test-wall-clock moved unchanged from core/mod.rs
    assert!(tokio::time::Instant::now().duration_since(sampled_at) <= Duration::from_secs(30));
}

/// An overflow onset asks the idle disk monitor for a refresh twice: once for the new overflow
/// volume and once for the hard hold it publishes. Both requests come before the monitor runs,
/// so one pass serves them; a second, identical pass would re-read every volume (CI flake
/// `overflow_requeues_a_warm_run_and_rechecks_its_cwd`, ci:full 48738045388).
#[tokio::test(start_paused = true)]
async fn overflow_onset_wakes_the_idle_disk_monitor_for_one_pass() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_owned();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(&home).unwrap().0);
    let mut opts = HostOptions::new_with_pressure_rollout(
        home.clone(),
        1,
        "ui-token".into(),
        home.display().to_string(),
        false,
    );
    opts.pressure_settings.hard_admission_enabled = true;
    let total = 200_u64 << 30;
    let critical = home.join("critical");
    let watched = home.join("fill-0");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (reader_home, reader_critical) = (home.clone(), critical.clone());
    opts.disk_reader = Some(Arc::new(move |path: &std::path::Path| {
        let _ = tx.send(path.to_owned());
        Some(if path == reader_home {
            (100 << 30, total)
        } else if path == reader_critical {
            (1 << 30, total)
        } else {
            (20 << 30, total)
        })
    }));
    let host = host_with_options(opts, store, &home);
    host.spawn_disk_monitor(tokio::time::Instant::now());
    assert_eq!(rx.recv().await.unwrap(), home, "the monitor's first pass");
    // The paused clock moves only once every task is idle: the monitor is parked.
    // discipline-allow: test-fixed-sleep paused clock, it returns only when every task is idle
    tokio::time::sleep(Duration::from_secs(1)).await;
    let interval = Duration::from_secs(60);
    let read = |path: &std::path::Path, free: u64| {
        host.apply_disk_read_at(
            path,
            Some((DiskVolumeKey::Path(path.to_owned()), free, total)),
            interval,
            std::time::SystemTime::now(),
            None,
        )
    };
    for n in 0..15 {
        assert!(read(&home.join(format!("fill-{n}")), 20 << 30));
    }
    assert_eq!(host.inner.pressure.disk_volumes.lock().unwrap().len(), 16);
    assert!(!host.disk_overflow_active());
    assert!(read(&critical, 1 << 30));
    assert!(host.disk_overflow_active());
    assert!(host.pressure().hard_hold);
    // Well inside the 30 s cadence of a hard hold: only the onset pass may run.
    // discipline-allow: test-fixed-sleep paused clock, it returns only when every task is idle
    tokio::time::sleep(Duration::from_secs(10)).await;
    let mut passes = 0;
    while let Ok(path) = rx.try_recv() {
        passes += usize::from(path == watched);
    }
    assert_eq!(passes, 1, "one overflow onset reads each volume once");
}

fn host(path: &std::path::Path) -> Host {
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(path).unwrap().0);
    let opts = HostOptions::new_with_pressure_rollout(
        path.to_owned(),
        1,
        "ui-token".into(),
        path.display().to_string(),
        true,
    );
    Host::open(
        opts,
        store,
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(path).unwrap(),
    )
    .unwrap()
}

fn host_with_options(
    opts: HostOptions,
    store: Arc<dyn crate::store::ThreadStore>,
    path: &std::path::Path,
) -> Host {
    Host::open(
        opts,
        store,
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(path).unwrap(),
    )
    .unwrap()
}

fn feed(
    host: &Host,
    path: &std::path::Path,
    value: Option<(DiskVolumeKey, u64, u64)>,
    interval: Duration,
) {
    host.apply_disk_read_at(path, value, interval, std::time::SystemTime::now(), None);
}

#[test]
fn disk_updates_keep_resource_cache_and_share_volume_identity() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let home = dir.path().join("home");
    let alias = dir.path().join("alias");
    feed(
        &host,
        &home,
        Some((DiskVolumeKey::Device(1), 12, 100)),
        interval,
    );
    let sample = crate::pressure::Sample {
        cpu_utilization: Some(0.25),
        memory_available_bytes: Some(75),
        memory_total_bytes: Some(100),
        ..Default::default()
    };
    host.pressure_resources_at_interval(&sample, interval);
    feed(
        &host,
        &alias,
        Some((DiskVolumeKey::Device(1), 10, 100)),
        interval,
    );
    let reading = host.latest_fleet_reading().unwrap();
    assert_eq!(reading.cpu_utilization, Some(0.25));
    assert_eq!(reading.memory_available_bytes, Some(75));
    assert_eq!(reading.disk_available_bytes, Some(10));
    assert_eq!(host.inner.pressure.disk_volumes.lock().unwrap().len(), 1);
    feed(&host, &home, None, interval);
    assert_eq!(
        host.latest_fleet_reading().unwrap().disk_available_bytes,
        Some(10)
    );
}
#[test]
fn a_new_critical_volume_displaces_healthy_tracked_volume() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let total = 1024_u64 << 30;
    for n in 0..16 {
        let path = if n == 0 {
            dir.path().to_owned()
        } else {
            dir.path().join(format!("v{n}"))
        };
        feed(
            &host,
            &path,
            Some((DiskVolumeKey::Device(n), 500 << 30, total)),
            interval,
        );
    }
    let critical = dir.path().join("critical");
    feed(
        &host,
        &critical,
        Some((DiskVolumeKey::Device(99), 1 << 30, total)),
        interval,
    );
    let volumes = host.inner.pressure.disk_volumes.lock().unwrap();
    assert_eq!(volumes.len(), 16);
    assert!(volumes.contains_key(&DiskVolumeKey::Device(0)));
    assert!(volumes.contains_key(&DiskVolumeKey::Device(99)));
    drop(volumes);
    assert_eq!(
        host.latest_fleet_reading().unwrap().disk_available_bytes,
        Some(1 << 30)
    );
}
#[test]
fn another_worse_volume_cannot_clear_held_critical_pressure() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let start = std::time::SystemTime::now();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    for seconds in [0, 60, 120, 180, 240] {
        host.apply_disk_read_at(
            &first,
            Some((DiskVolumeKey::Device(1), 2 << 30, 1024 << 30)),
            interval,
            start + Duration::from_secs(seconds),
            None,
        );
    }
    assert_eq!(host.pressure().disk_level, crate::pressure::Level::Critical);
    host.apply_disk_read_at(
        &second,
        Some((DiskVolumeKey::Device(2), 1 << 30, 1024 << 30)),
        interval,
        start + Duration::from_secs(241),
        None,
    );
    assert_eq!(host.pressure().disk_level, crate::pressure::Level::Critical);
    host.apply_disk_read_at(
        &first,
        None,
        interval,
        start + Duration::from_secs(242),
        None,
    );
    assert_eq!(host.pressure().disk_level, crate::pressure::Level::Critical);
}
#[test]
fn coalesced_and_stale_results_do_not_feed_evidence_twice() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let path = dir.path().join("volume");
    let interval = Duration::from_secs(60);
    let start = std::time::SystemTime::now();
    let critical = Some((DiskVolumeKey::Device(1), 1 << 30, 1024 << 30));
    let healthy = Some((DiskVolumeKey::Device(1), 500 << 30, 1024 << 30));
    host.apply_disk_read_at(&path, critical, interval, start, Some(10));
    host.apply_disk_read_at(
        &path,
        healthy.clone(),
        interval,
        start + Duration::from_secs(60),
        Some(11),
    );
    host.apply_disk_read_at(
        &path,
        healthy.clone(),
        interval,
        start + Duration::from_secs(240),
        Some(11),
    );
    host.apply_disk_read_at(
        &path,
        healthy.clone(),
        interval,
        start + Duration::from_secs(241),
        Some(9),
    );
    assert!(host.new_run_pressure_held());
    host.apply_disk_read_at(
        &path,
        healthy.clone(),
        interval,
        start + Duration::from_secs(241),
        Some(12),
    );
    assert!(
        host.new_run_pressure_held(),
        "gap restarts recovery evidence"
    );
    for (seq, seconds) in [(13, 301), (14, 361)] {
        host.apply_disk_read_at(
            &path,
            healthy.clone(),
            interval,
            start + Duration::from_secs(seconds),
            Some(seq),
        );
    }
    assert!(!host.new_run_pressure_held());
}
#[test]
fn full_elevated_table_does_not_discard_critical_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let start = std::time::SystemTime::now();
    let total = 1024_u64 << 30;
    for seconds in [0, 60, 120, 180, 240] {
        for n in 0..16 {
            let path = dir.path().join(format!("v{n}"));
            host.apply_disk_read_at(
                &path,
                Some((DiskVolumeKey::Device(n), 40 << 30, total)),
                interval,
                start + Duration::from_secs(seconds),
                None,
            );
        }
    }
    assert_eq!(host.pressure().disk_level, crate::pressure::Level::Elevated);
    let maintenance = host.inner.sched.hold_new_runs();
    let critical = dir.path().join("critical");
    for seconds in [250, 310, 370, 430, 490] {
        host.apply_disk_read_at(
            &critical,
            Some((DiskVolumeKey::Device(99), 1 << 30, total)),
            interval,
            start + Duration::from_secs(seconds),
            None,
        );
    }
    assert_eq!(host.pressure().disk_level, crate::pressure::Level::Critical);
    assert!(host.disk_overflow_active());
    assert!(host.new_run_pressure_held());
    assert!(host.pressure().hard_hold);
    assert!(!host.admits_new_run());
    assert_eq!(
        host.inner.pressure.monitor.snapshot().disk_level,
        crate::pressure::Level::Critical
    );
    let other = dir.path().join("another-critical");
    host.apply_disk_read_at(
        &other,
        Some((DiskVolumeKey::Device(100), 1 << 30, total)),
        interval,
        start + Duration::from_secs(500),
        None,
    );
    assert!(host.disk_overflow_active());
    assert_eq!(host.inner.pressure.disk_volumes.lock().unwrap().len(), 16);
    let alias = dir.path().join("same-device");
    host.apply_disk_read_at(
        &alias,
        Some((DiskVolumeKey::Device(99), 1 << 30, total)),
        interval,
        start + Duration::from_secs(505),
        None,
    );
    assert_eq!(
        host.inner
            .pressure
            .disk_overflow
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .path,
        critical
    );
    assert!(
        host.pressure()
            .reasons
            .iter()
            .any(|r| r.message.contains("tracking is full"))
    );
    host.apply_disk_read_at(
        &critical,
        Some((DiskVolumeKey::Device(101), 500 << 30, total)),
        interval,
        start + Duration::from_secs(508),
        None,
    );
    assert!(host.disk_overflow_active());
    host.apply_disk_read_at(
        &critical,
        None,
        interval,
        start + Duration::from_secs(510),
        None,
    );
    assert!(host.disk_overflow_active());
    for seconds in [520, 580, 640, 700, 760, 820, 880] {
        host.apply_disk_read_at(
            &critical,
            Some((DiskVolumeKey::Device(99), 500 << 30, total)),
            interval,
            start + Duration::from_secs(seconds),
            None,
        );
    }
    assert!(!host.disk_overflow_active());
    assert!(!host.new_run_pressure_held());
    assert!(
        !host.admits_new_run(),
        "maintenance hold survives overflow recovery"
    );
    drop(maintenance);
    assert_eq!(host.inner.pressure.disk_volumes.lock().unwrap().len(), 16);
    assert_eq!(
        host.inner.pressure.monitor.snapshot().disk_level,
        crate::pressure::Level::Elevated
    );
    host.apply_disk_read_at(
        &other,
        Some((DiskVolumeKey::Device(100), 1 << 30, total)),
        interval,
        start + Duration::from_secs(900),
        None,
    );
    assert!(host.disk_overflow_active());
    assert!(!host.admits_new_run());
}
#[tokio::test]
async fn overflow_reads_share_the_bounded_service_and_recover() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let start = std::time::SystemTime::now();
    let total = 1024_u64 << 30;
    for seconds in [0, 60, 120, 180] {
        for n in 0..16 {
            let path = dir.path().join(format!("v{n}"));
            host.apply_disk_read_at(
                &path,
                Some((DiskVolumeKey::Device(n), 40 << 30, total)),
                interval,
                start + Duration::from_secs(seconds),
                None,
            );
        }
    }
    let healthy = Arc::new(AtomicBool::new(false));
    let probe_healthy = healthy.clone();
    let reader = disk_reader::DiskService::new(Some(Arc::new(move |_| {
        Some((
            if probe_healthy.load(Ordering::SeqCst) {
                500 << 30
            } else {
                1 << 30
            },
            total,
        ))
    })));
    let path = dir.path().join("overflow");
    let mut first_read = None;
    for seconds in [200, 260, 320, 380, 440] {
        let (sequence, value) = reader.read(&path).await;
        if first_read.is_none() {
            first_read = Some((sequence, value.clone()));
        }
        host.apply_disk_read_at(
            &path,
            value,
            interval,
            start + Duration::from_secs(seconds),
            Some(sequence),
        );
    }
    assert!(host.disk_overflow_active());
    assert_eq!(
        host.inner.pressure.monitor.snapshot().disk_level,
        crate::pressure::Level::Critical
    );
    healthy.store(true, Ordering::SeqCst);
    for seconds in [500, 560, 620, 680, 740, 800] {
        let (sequence, value) = reader.read(&path).await;
        host.apply_disk_read_at(
            &path,
            value,
            interval,
            start + Duration::from_secs(seconds),
            Some(sequence),
        );
    }
    assert!(!host.disk_overflow_active());
    let (old_sequence, old_value) = first_read.unwrap();
    host.apply_disk_read_at(
        &path,
        old_value,
        interval,
        start + Duration::from_secs(801),
        Some(old_sequence),
    );
    assert!(!host.disk_overflow_active());
    assert_eq!(host.inner.pressure.disk_volumes.lock().unwrap().len(), 16);
    let other = dir.path().join("other");
    host.apply_disk_read_at(
        &other,
        Some((DiskVolumeKey::Path(other.clone()), 1 << 30, total)),
        interval,
        start + Duration::from_secs(802),
        Some(old_sequence + 1),
    );
    assert!(
        host.disk_overflow_active(),
        "unrelated in-flight critical reading must not be discarded"
    );
}
#[test]
fn full_table_does_not_hold_for_unknown_elevated_or_stale_reading() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let now = std::time::SystemTime::now();
    let total = 1024_u64 << 30;
    for n in 0..16 {
        let path = dir.path().join(format!("v{n}"));
        host.apply_disk_read_at(
            &path,
            Some((DiskVolumeKey::Device(n), 40 << 30, total)),
            interval,
            now,
            None,
        );
    }
    let path = dir.path().join("unknown");
    host.apply_disk_read_at(&path, None, interval, now, None);
    assert!(!host.disk_overflow_active());
    host.apply_disk_read_at(
        &path,
        Some((DiskVolumeKey::Device(100), 40 << 30, total)),
        interval,
        now,
        None,
    );
    assert!(!host.disk_overflow_active());
    host.apply_disk_read_at(
        &path,
        Some((DiskVolumeKey::Device(100), 500 << 30, total)),
        interval,
        now,
        None,
    );
    assert!(!host.disk_overflow_active());
    host.inner
        .pressure
        .disk_sequence_floor
        .store(5, std::sync::atomic::Ordering::Relaxed);
    host.apply_disk_read_at(
        &path,
        Some((DiskVolumeKey::Device(100), 1 << 30, total)),
        interval,
        now,
        Some(5),
    );
    assert!(!host.disk_overflow_active());
    assert_ne!(host.pressure().level, crate::pressure::Level::Critical);
}
#[tokio::test]
async fn stale_floor_retries_and_never_admits_an_unchecked_critical_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_owned();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(&home).unwrap().0);
    let mut opts = HostOptions::new(
        home.clone(),
        1,
        "ui-token".into(),
        home.display().to_string(),
    );
    opts.pressure_settings.hard_admission_enabled = true;
    let reader_home = home.clone();
    opts.disk_reader = Some(Arc::new(move |path| {
        Some((
            if path == reader_home {
                500 << 30
            } else {
                1 << 30
            },
            1024 << 30,
        ))
    }));
    let host = Host::open(
        opts,
        store,
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(&home).unwrap(),
    )
    .unwrap();
    let now = std::time::SystemTime::now();
    let interval = Duration::from_secs(60);
    for n in 0..16 {
        let path = home.join(format!("v{n}"));
        host.apply_disk_read_at(
            &path,
            Some((DiskVolumeKey::Device(n), 40 << 30, 1024 << 30)),
            interval,
            now,
            None,
        );
    }
    let target = home.join("target");
    host.set_disk_sequence_floor_for_test(u64::MAX - 1);
    assert!(!host.check_start_disk(&target).await);
    assert!(!host.disk_overflow_active());
    host.set_disk_sequence_floor_for_test(0);
    assert!(host.check_start_disk(&target).await);
    assert!(host.disk_overflow_active());
}
#[tokio::test]
async fn critical_cwd_is_applied_while_home_read_is_hung() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_owned();
    let target = home.join("critical");
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(crate::store::LaneAStore::open(&home).unwrap().0);
    let mut opts = HostOptions::new(
        home.clone(),
        1,
        "ui-token".into(),
        home.display().to_string(),
    );
    opts.pressure_settings.hard_admission_enabled = true;
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release = Mutex::new(release_rx);
    let reader_home = home.clone();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let ready = Mutex::new(Some(ready_tx));
    opts.disk_reader = Some(Arc::new(move |path| {
        if path == reader_home {
            release.lock().unwrap().recv().unwrap();
            Some((500 << 30, 1024 << 30))
        } else {
            if let Some(tx) = ready.lock().unwrap().take() {
                let _ = tx.send(());
            }
            Some((1 << 30, 1024 << 30))
        }
    }));
    let host = host_with_options(opts, store, &home);
    let now = std::time::SystemTime::now();
    let interval = Duration::from_secs(60);
    for n in 0..16 {
        let path = home.join(format!("v{n}"));
        host.apply_disk_read_at(
            &path,
            Some((DiskVolumeKey::Device(n), 40 << 30, 1024 << 30)),
            interval,
            now,
            None,
        );
    }
    let worker = {
        let host = host.clone();
        let target = target.clone();
        tokio::spawn(async move { host.check_start_disk(&target).await })
    };
    if !matches!(
        tokio::time::timeout(Duration::from_secs(10), ready_rx).await,
        Ok(Ok(()))
    ) {
        let _ = release_tx.send(());
        let _ = worker.await;
        panic!("critical reader did not start");
    }
    let observed = tokio::time::timeout(Duration::from_secs(2), async {
        while !host.disk_overflow_active() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_ok();
    release_tx.send(()).unwrap();
    let _ = worker.await.unwrap();
    assert!(
        observed,
        "critical cwd result must not wait for the hung home read"
    );
}
#[test]
fn failed_alias_read_cannot_supersede_valid_critical_reading() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let now = std::time::SystemTime::now();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    let total = 1024_u64 << 30;
    let key = DiskVolumeKey::Device(42);
    assert!(host.apply_disk_read_at(
        &a,
        Some((key.clone(), 500 << 30, total)),
        interval,
        now,
        Some(1)
    ));
    assert!(host.apply_disk_read_at(
        &b,
        Some((key.clone(), 500 << 30, total)),
        interval,
        now,
        Some(2)
    ));
    assert!(host.apply_disk_read_at(&b, None, interval, now, Some(4)));
    assert!(host.apply_disk_read_at(
        &a,
        Some((key.clone(), 1 << 30, total)),
        interval,
        now,
        Some(3)
    ));
    assert_eq!(
        host.latest_fleet_reading().unwrap().disk_available_bytes,
        Some(1 << 30)
    );
    assert!(host.apply_disk_read_at(
        &b,
        Some((key.clone(), 500 << 30, total)),
        interval,
        now,
        Some(5)
    ));
    assert!(host.apply_disk_read_at(&a, Some((key, 1 << 30, total)), interval, now, Some(3)));
    assert_eq!(
        host.latest_fleet_reading().unwrap().disk_available_bytes,
        Some(500 << 30)
    );
}
#[test]
fn unknown_alias_resets_recovery_without_discarding_late_valid_samples() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let now = std::time::SystemTime::now();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    let key = DiskVolumeKey::Device(42);
    let sample = |free| Some((key.clone(), free, 1024 << 30));
    host.apply_disk_read_at(&b, sample(1 << 30), interval, now, Some(1));
    host.apply_disk_read_at(
        &a,
        sample(500 << 30),
        interval,
        now + Duration::from_secs(30),
        Some(2),
    );
    host.apply_disk_read_at(&b, None, interval, now + Duration::from_secs(60), Some(4));
    host.apply_disk_read_at(
        &a,
        sample(500 << 30),
        interval,
        now + Duration::from_secs(61),
        Some(3),
    );
    host.apply_disk_read_at(
        &a,
        sample(500 << 30),
        interval,
        now + Duration::from_secs(121),
        Some(5),
    );
    assert!(
        host.new_run_pressure_held(),
        "missing alias reading resets recovery"
    );
    host.apply_disk_read_at(
        &a,
        sample(500 << 30),
        interval,
        now + Duration::from_secs(151),
        Some(6),
    );
    assert!(!host.new_run_pressure_held());
}

#[test]
fn unknown_overflow_read_does_not_supersede_later_arriving_valid_sample() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let now = std::time::SystemTime::now();
    let total = 1024_u64 << 30;
    for n in 0..16 {
        let path = dir.path().join(format!("v{n}"));
        host.apply_disk_read_at(
            &path,
            Some((DiskVolumeKey::Device(n), 40 << 30, total)),
            interval,
            now,
            None,
        );
    }
    let path = dir.path().join("overflow");
    let key = DiskVolumeKey::Device(99);
    host.apply_disk_read_at(
        &path,
        Some((key.clone(), 2 << 30, total)),
        interval,
        now,
        Some(1),
    );
    host.apply_disk_read_at(&path, None, interval, now, Some(3));
    host.apply_disk_read_at(&path, Some((key, 1 << 30, total)), interval, now, Some(2));
    let overflow = host.inner.pressure.disk_overflow.lock().unwrap();
    assert_eq!(overflow.as_ref().unwrap().sequence, Some(2));
    assert_eq!(
        host.inner.pressure.monitor.snapshot().disk_available_bytes,
        Some(1 << 30)
    );
}
#[test]
fn unknown_known_overflow_alias_resets_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let interval = Duration::from_secs(60);
    let now = std::time::SystemTime::now();
    let total = 1024_u64 << 30;
    for n in 0..16 {
        let path = dir.path().join(format!("v{n}"));
        host.apply_disk_read_at(
            &path,
            Some((DiskVolumeKey::Device(n), 40 << 30, total)),
            interval,
            now,
            None,
        );
    }
    let a = dir.path().join("overflow-a");
    let b = dir.path().join("overflow-b");
    let sample = |free| Some((DiskVolumeKey::Device(99), free, total));
    host.apply_disk_read_at(&a, sample(1 << 30), interval, now, Some(1));
    host.apply_disk_read_at(
        &b,
        sample(500 << 30),
        interval,
        now + Duration::from_secs(30),
        Some(2),
    );
    host.apply_disk_read_at(&b, None, interval, now + Duration::from_secs(60), Some(4));
    host.apply_disk_read_at(
        &a,
        sample(500 << 30),
        interval,
        now + Duration::from_secs(61),
        Some(3),
    );
    host.apply_disk_read_at(
        &a,
        sample(500 << 30),
        interval,
        now + Duration::from_secs(121),
        Some(5),
    );
    assert!(
        host.disk_overflow_active(),
        "missing alias reading resets recovery"
    );
    host.apply_disk_read_at(
        &a,
        sample(500 << 30),
        interval,
        now + Duration::from_secs(151),
        Some(6),
    );
    assert!(!host.disk_overflow_active());
}
