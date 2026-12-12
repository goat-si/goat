//! Disk and resource pressure: start disk checks, disk reads, overflow and pressure readings: [Host] methods moved out of `core/mod.rs` unchanged (PART_HOT W3 slice 8).

use super::*;

/// Disk and resource pressure state, held once as `Inner.pressure` (PART_HOT W4 A1). The fields and their
/// locks are private to this module; the rest of core goes through the [Host] methods below or the
/// accessors on this struct.
pub(super) struct PressureState {
    monitor: Arc<crate::pressure::Monitor>,
    pressure_now: tokio::sync::watch::Sender<crate::pressure::Snapshot>,
    /// The last machine reading and this machine's name and id, for the fleet feed (lane R-E).
    fleet_reading: Mutex<Option<goat2_fleet::Reading>>,
    disk_reader: disk_reader::DiskService,
    disk_volumes: Mutex<HashMap<goat2_fleet::probe::DiskVolumeKey, (PathBuf, u64, u64)>>,
    disk_aliases: Mutex<HashMap<PathBuf, goat2_fleet::probe::DiskVolumeKey>>,
    disk_versions: Mutex<HashMap<goat2_fleet::probe::DiskVolumeKey, u64>>,
    disk_retired: Mutex<HashMap<goat2_fleet::probe::DiskVolumeKey, u64>>,
    disk_overflow: Mutex<Option<DiskOverflow>>,
    disk_refresh: tokio::sync::Notify,
    /// Disk monitor passes finished so far (tests wait for the pass a refresh request starts).
    disk_passes: std::sync::atomic::AtomicU64,
    pressure_refresh: Arc<tokio::sync::Notify>,
    disk_sequence_floor: std::sync::atomic::AtomicU64,
    resource_sampled: std::sync::atomic::AtomicBool,
    pressure_feed: Mutex<()>,
    pub(super) live_sweep: goat2_host_kit::armed_timer::ArmedTimer, // idle ring sweep (Perf-R8)
}

impl PressureState {
    pub(super) fn new(opts: &HostOptions) -> Self {
        Self {
            monitor: Arc::new(crate::pressure::Monitor::new(
                opts.pressure_settings.clone(),
                std::time::SystemTime::now(),
            )),
            pressure_now: tokio::sync::watch::channel(crate::pressure::Snapshot::quiet(
                std::time::SystemTime::now(),
            ))
            .0,
            fleet_reading: Mutex::new(None),
            disk_volumes: Mutex::new(HashMap::new()),
            disk_aliases: Mutex::new(HashMap::new()),
            disk_versions: Mutex::new(HashMap::new()),
            disk_retired: Mutex::new(HashMap::new()),
            disk_overflow: Mutex::new(None),
            disk_refresh: tokio::sync::Notify::new(),
            disk_passes: std::sync::atomic::AtomicU64::new(0),
            pressure_refresh: Arc::new(tokio::sync::Notify::new()),
            disk_sequence_floor: std::sync::atomic::AtomicU64::new(0),
            resource_sampled: std::sync::atomic::AtomicBool::new(false),
            pressure_feed: Mutex::new(()),
            live_sweep: Default::default(),
            disk_reader: disk_reader::DiskService::new(opts.disk_reader.clone()),
        }
    }

    /// The pressure monitor fed by the readings below.
    pub(super) fn monitor(&self) -> &crate::pressure::Monitor {
        &self.monitor
    }

    /// Wakes the resource sampler early (OS pressure events, a new hard hold).
    pub(super) fn refresh_events(&self) -> Arc<tokio::sync::Notify> {
        self.pressure_refresh.clone()
    }
}

struct DiskOverflow {
    key: goat2_fleet::probe::DiskVolumeKey,
    path: PathBuf,
    aliases: Vec<PathBuf>,
    since: std::time::SystemTime,
    sequence: Option<u64>,
    _hold: Option<sched::AdmissionHold>,
}

impl Host {
    /// Whether starts use the adaptive, bounded disk probe.
    pub fn disk_preflight_enabled(&self) -> bool {
        self.inner.opts.disk_reader.is_some() || self.adaptive_resource_sampling_enabled()
    }

    pub(super) fn adaptive_resource_sampling_enabled(&self) -> bool {
        self.inner.opts.adaptive_pressure_sampling
            && self.inner.opts.pressure_interval == crate::pressure::SAMPLE_INTERVAL
            && self.inner.opts.pressure_sampler.is_none()
    }

    /// True while a confirmed critical volume outside the bounded table is tracked.
    pub fn disk_overflow_active(&self) -> bool {
        self.inner
            .pressure
            .disk_overflow
            .lock()
            .expect("disk overflow")
            .is_some()
    }

    /// Refresh disk pressure within a shared deadline. False means the caller must requeue and
    /// retry: a result was stale without newer evidence, or another critical overflow occupied
    /// the bounded slot. Unavailable readings retain the ordinary unknown policy.
    pub async fn check_start_disk(&self, cwd: &std::path::Path) -> bool {
        if !self.disk_preflight_enabled() {
            return true;
        }
        self.check_start_disk_with_resource_gate(
            cwd,
            self.inner.opts.disk_reader.is_none() && self.inner.opts.pressure_sampler.is_none(),
        )
        .await
    }

    pub(super) async fn check_start_disk_with_resource_gate(
        &self,
        cwd: &std::path::Path,
        require_resource: bool,
    ) -> bool {
        // Production's adaptive sampler starts asynchronously. Do not commit the first run
        // against an empty resource snapshot; the actor retries a timed-out check.
        if require_resource
            && !self
                .wait_for_first_resource_sample(Duration::from_secs(10))
                .await
        {
            return false;
        }
        let home = self.inner.opts.data_dir.clone();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut stale = false;
        for _ in 0..2 {
            let interval = disk_schedule::next_delay(
                *self.inner.sched.watch_active().borrow() > 0,
                self.new_run_pressure_held(),
            );
            let attempt_stale = std::sync::atomic::AtomicBool::new(false);
            let read_home = async {
                let value = self.inner.pressure.disk_reader.read(&home).await;
                if !self.apply_disk_read(&home, value, interval) {
                    attempt_stale.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            };
            let read_cwd = async {
                let value = self.inner.pressure.disk_reader.read(cwd).await;
                if !self.apply_disk_read(cwd, value, interval) {
                    attempt_stale.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            };
            let completed = tokio::time::timeout_at(deadline, async {
                tokio::join!(read_home, read_cwd);
            })
            .await
            .is_ok();
            if attempt_stale.load(std::sync::atomic::Ordering::Relaxed) {
                stale = true;
            } else if completed {
                return true;
            }
            if !completed {
                return !stale;
            }
        }
        false
    }

    pub(super) async fn wait_for_first_resource_sample(&self, timeout: Duration) -> bool {
        let mut changes = self.inner.sched.watch();
        tokio::time::timeout(timeout, async {
            loop {
                if self.has_resource_reading() {
                    return true;
                }
                if changes.changed().await.is_err() {
                    return false;
                }
            }
        })
        .await
        .unwrap_or(false)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_disk_sequence_floor_for_test(&self, floor: u64) {
        self.inner
            .pressure
            .disk_sequence_floor
            .store(floor, std::sync::atomic::Ordering::Relaxed);
    }

    /// Disk monitor passes finished so far.
    #[cfg(any(test, feature = "test-support"))]
    pub fn disk_monitor_passes_for_test(&self) -> u64 {
        self.inner
            .pressure
            .disk_passes
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub(super) fn apply_disk_read(
        &self,
        path: &std::path::Path,
        read: (u64, Option<(goat2_fleet::probe::DiskVolumeKey, u64, u64)>),
        interval: Duration,
    ) -> bool {
        self.apply_disk_read_at(
            path,
            read.1,
            interval,
            std::time::SystemTime::now(),
            Some(read.0),
        )
    }

    pub(super) fn apply_disk_read_at(
        &self,
        path: &std::path::Path,
        value: Option<(goat2_fleet::probe::DiskVolumeKey, u64, u64)>,
        interval: Duration,
        now: std::time::SystemTime,
        sequence: Option<u64>,
    ) -> bool {
        let _serial = self
            .inner
            .pressure
            .pressure_feed
            .lock()
            .expect("pressure feed");
        let mut volumes = self
            .inner
            .pressure
            .disk_volumes
            .lock()
            .expect("disk volumes");
        let mut aliases = self
            .inner
            .pressure
            .disk_aliases
            .lock()
            .expect("disk aliases");
        let mut versions = self
            .inner
            .pressure
            .disk_versions
            .lock()
            .expect("disk versions");
        let result_key = value
            .as_ref()
            .map(|(key, _, _)| key)
            .or_else(|| aliases.get(path))
            .or_else(|| {
                volumes
                    .iter()
                    .find(|(_, (representative, _, _))| representative == path)
                    .map(|(key, _)| key)
            });
        if let Some(sequence) = sequence
            && sequence
                <= self
                    .inner
                    .pressure
                    .disk_sequence_floor
                    .load(std::sync::atomic::Ordering::Relaxed)
        {
            let newer = result_key.is_some_and(|key| {
                versions.get(key).is_some_and(|seen| *seen >= sequence)
                    || self
                        .inner
                        .pressure
                        .disk_retired
                        .lock()
                        .expect("disk retired")
                        .get(key)
                        .is_some_and(|seen| *seen >= sequence)
            });
            return newer;
        }
        if let (Some(sequence), Some(key)) = (sequence, result_key)
            && self
                .inner
                .pressure
                .disk_retired
                .lock()
                .expect("disk retired")
                .get(key)
                .is_some_and(|seen| *seen >= sequence)
        {
            return true;
        }
        if let (Some(sequence), Some(key)) = (sequence, result_key)
            && versions
                .get(key)
                .is_some_and(|previous| *previous >= sequence)
        {
            return true;
        }
        let is_overflow = self
            .inner
            .pressure
            .disk_overflow
            .lock()
            .expect("disk overflow")
            .as_ref()
            .is_some_and(|overflow| {
                overflow.path == path
                    || overflow.aliases.iter().any(|alias| alias == path)
                    || value
                        .as_ref()
                        .is_some_and(|(key, _, _)| &overflow.key == key)
            });
        if is_overflow {
            drop(versions);
            drop(aliases);
            drop(volumes);
            return self.apply_disk_overflow(path, value, interval, now, sequence);
        }
        let valid = value.as_ref().is_some_and(|(_, _, total)| *total > 0);
        let key =
            if let Some((key, free, total)) = value.as_ref().filter(|(_, _, total)| *total > 0) {
                if volumes.len() >= 16 && !volumes.contains_key(key) {
                    let incoming = disk_rank((*free, *total), &self.inner.opts.pressure_settings);
                    let mut candidates: Vec<_> = volumes
                        .iter()
                        .filter(|(_, (p, _, _))| *p != self.inner.opts.data_dir)
                        .filter(|(_, (_, f, t))| {
                            let rank = disk_rank((*f, *t), &self.inner.opts.pressure_settings);
                            rank.0 == crate::pressure::Level::Ok || rank < incoming
                        })
                        .map(|(key, (path, f, t))| {
                            (
                                disk_rank((*f, *t), &self.inner.opts.pressure_settings),
                                key.clone(),
                                path.clone(),
                            )
                        })
                        .collect();
                    candidates.sort_by_key(|(rank, _, _)| *rank);
                    for (_, victim, representative) in candidates {
                        if self
                            .inner
                            .pressure
                            .monitor
                            .forget_disk_volume(&representative)
                        {
                            volumes.remove(&victim);
                            aliases.retain(|_, key| *key != victim);
                            if let Some(old) = versions.remove(&victim) {
                                self.inner
                                    .pressure
                                    .disk_sequence_floor
                                    .fetch_max(old, std::sync::atomic::Ordering::Relaxed);
                            }
                            break;
                        }
                    }
                }
                if volumes.len() < 16 || volumes.contains_key(key) {
                    let entry = volumes
                        .entry(key.clone())
                        .or_insert_with(|| (path.to_owned(), *free, *total));
                    entry.1 = *free;
                    entry.2 = *total;
                    if aliases.len() >= 64
                        && !aliases.contains_key(path)
                        && let Some(old) = aliases
                            .keys()
                            .find(|p| **p != self.inner.opts.data_dir)
                            .cloned()
                    {
                        aliases.remove(&old);
                    }
                    aliases.insert(path.to_owned(), key.clone());
                    Some(key.clone())
                } else {
                    None
                }
            } else {
                aliases.get(path).cloned().or_else(|| {
                    volumes
                        .iter()
                        .find(|(_, (representative, _, _))| representative == path)
                        .map(|(key, _)| key.clone())
                })
            };
        if let (Some(sequence), Some(key)) = (sequence, key.as_ref())
            && valid
            && volumes.contains_key(key)
        {
            versions.insert(key.clone(), sequence);
        }
        let Some((representative, _, _)) = key.as_ref().and_then(|key| volumes.get(key)) else {
            let table_full = volumes.len() >= 16;
            drop(versions);
            drop(aliases);
            drop(volumes);
            if table_full
                && valid
                && value.as_ref().is_some_and(|(_, free, total)| {
                    disk_rank((*free, *total), &self.inner.opts.pressure_settings).0
                        == crate::pressure::Level::Critical
                })
            {
                return self.apply_disk_overflow(path, value, interval, now, sequence);
            }
            return true;
        };
        let sample = crate::pressure::Sample {
            disk_available_bytes: value.as_ref().filter(|_| valid).map(|(_, free, _)| *free),
            disk_total_bytes: value.as_ref().filter(|_| valid).map(|(_, _, total)| *total),
            ..Default::default()
        };
        let snapshot =
            self.inner
                .pressure
                .monitor
                .feed_disk_at(&sample, representative, interval, now);
        let mut cache = self
            .inner
            .pressure
            .fleet_reading
            .lock()
            .expect("fleet reading");
        let reading = cache.get_or_insert_with(Default::default);
        reading.disk_available_bytes = snapshot.disk_available_bytes;
        reading.disk_total_bytes = snapshot.disk_total_bytes;
        drop(cache);
        self.publish_pressure(snapshot);
        true
    }

    // Called under pressure_feed, so overflow updates and publication cannot pass each other.
    pub(super) fn apply_disk_overflow(
        &self,
        path: &std::path::Path,
        value: Option<(goat2_fleet::probe::DiskVolumeKey, u64, u64)>,
        interval: Duration,
        now: std::time::SystemTime,
        sequence: Option<u64>,
    ) -> bool {
        let mut created = false;
        let mut overflow = self
            .inner
            .pressure
            .disk_overflow
            .lock()
            .expect("disk overflow");
        if overflow.is_none() {
            let Some((key, _, total)) = value.as_ref() else {
                return false;
            };
            if *total == 0 {
                return false;
            }
            created = true;
            *overflow = Some(DiskOverflow {
                key: key.clone(),
                path: path.to_owned(),
                aliases: Vec::new(),
                since: now,
                sequence: None,
                _hold: self
                    .inner
                    .opts
                    .pressure_settings
                    .hard_admission_enabled
                    .then(|| self.inner.sched.hold_new_runs()),
            });
        }
        let entry = overflow.as_mut().expect("overflow exists");
        if entry.path != path
            && !entry.aliases.iter().any(|alias| alias == path)
            && !value.as_ref().is_some_and(|(key, _, _)| &entry.key == key)
        {
            return false;
        }
        if entry.path != path
            && value
                .as_ref()
                .is_some_and(|(key, _, total)| &entry.key == key && *total > 0)
            && !entry.aliases.iter().any(|alias| alias == path)
        {
            if entry.aliases.len() == 64 {
                entry.aliases.remove(0);
            }
            entry.aliases.push(path.to_owned());
        }
        if let (Some(sequence), Some(previous)) = (sequence, entry.sequence)
            && sequence <= previous
        {
            return true;
        }
        let valid = value
            .as_ref()
            .is_some_and(|(key, _, total)| &entry.key == key && *total > 0);
        if valid {
            entry.sequence = sequence.or(entry.sequence);
        }
        let sample = crate::pressure::Sample {
            disk_available_bytes: value.as_ref().filter(|_| valid).map(|(_, free, _)| *free),
            disk_total_bytes: value.as_ref().filter(|_| valid).map(|(_, _, total)| *total),
            ..Default::default()
        };
        let mut snapshot =
            self.inner
                .pressure
                .monitor
                .feed_disk_at(&sample, &entry.path, interval, now);
        let cleared = if valid && self.inner.pressure.monitor.forget_disk_volume(&entry.path) {
            if let Some(sequence) = entry.sequence {
                let mut retired = self
                    .inner
                    .pressure
                    .disk_retired
                    .lock()
                    .expect("disk retired");
                if retired.len() >= 64
                    && !retired.contains_key(&entry.key)
                    && let Some((key, oldest)) = retired
                        .iter()
                        .min_by_key(|(_, sequence)| *sequence)
                        .map(|(key, sequence)| (key.clone(), *sequence))
                {
                    retired.remove(&key);
                    self.inner
                        .pressure
                        .disk_sequence_floor
                        .fetch_max(oldest, std::sync::atomic::Ordering::Relaxed);
                }
                retired.insert(entry.key.clone(), sequence);
            }
            let old = overflow.take();
            snapshot = self.inner.pressure.monitor.snapshot();
            old
        } else {
            None
        };
        drop(overflow);
        let mut cache = self
            .inner
            .pressure
            .fleet_reading
            .lock()
            .expect("fleet reading");
        let reading = cache.get_or_insert_with(Default::default);
        reading.disk_available_bytes = snapshot.disk_available_bytes;
        reading.disk_total_bytes = snapshot.disk_total_bytes;
        drop(cache);
        // A new overflow volume needs a disk pass. Ask once: the hard hold this publication
        // turns on may already have asked, and a second request is a second full pass.
        if !self.publish_pressure(snapshot) && created {
            self.inner.pressure.disk_refresh.notify_one();
        }
        // Release queued starts only after publishing the recovered snapshot.
        drop(cleared);
        true
    }

    pub(super) fn spawn_disk_monitor(&self, clock_origin: tokio::time::Instant) {
        let host = self.clone();
        let task = tokio::spawn(async move {
            let mut active = host.inner.sched.watch_active();
            loop {
                // This pass serves every refresh asked before it: drop a stored wake-up, so such
                // requests read each volume once. One asked during the pass runs the next pass.
                futures_util::FutureExt::now_or_never(host.inner.pressure.disk_refresh.notified());
                let mut paths: Vec<_> = host
                    .inner
                    .pressure
                    .disk_volumes
                    .lock()
                    .expect("disk volumes")
                    .values()
                    .map(|(path, _, _)| path.clone())
                    .collect();
                if let Some(path) = host
                    .inner
                    .pressure
                    .disk_overflow
                    .lock()
                    .expect("disk overflow")
                    .as_ref()
                    .map(|entry| entry.path.clone())
                    && !paths.contains(&path)
                {
                    paths.insert(0, path);
                }
                let home = host.inner.opts.data_dir.clone();
                if !paths.contains(&home) {
                    paths.push(home);
                }
                let interval = disk_schedule::next_delay(
                    *active.borrow_and_update() > 0 || host.disk_overflow_active(),
                    host.new_run_pressure_held(),
                );
                use futures_util::StreamExt;
                let mut reads = futures_util::stream::iter(paths)
                    .map(|path| {
                        let host = host.clone();
                        async move {
                            let value = host.inner.pressure.disk_reader.read(&path).await;
                            (path, value)
                        }
                    })
                    .buffer_unordered(4);
                while let Some((path, value)) = reads.next().await {
                    let _ = host.apply_disk_read(&path, value, interval);
                }
                host.inner
                    .pressure
                    .disk_passes
                    .fetch_add(1, std::sync::atomic::Ordering::Release);
                let mut deadline = disk_schedule::next_deadline(
                    clock_origin,
                    tokio::time::Instant::now(),
                    *active.borrow_and_update() > 0 || host.disk_overflow_active(),
                    host.new_run_pressure_held(),
                );
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep_until(deadline) => break,
                        _ = host.inner.pressure.disk_refresh.notified() => break,
                        changed = active.changed() => {
                            if changed.is_err() { return; }
                            if *active.borrow_and_update() > 0 {
                                deadline = deadline.min(tokio::time::Instant::now() + disk_schedule::next_delay(true, host.new_run_pressure_held()));
                            }
                        }
                    }
                }
            }
        });
        self.track(&task);
    }

    /// Provider route health (P1 backlog 2026-12-03): host status subscribers wake when a route's
    /// state changes. Routes are checked after 60 seconds and then every 60 seconds while busy,
    /// or every five minutes after two idle passes; a newly active run wakes the idle monitor.
    pub(super) fn spawn_route_monitor(&self) {
        let host = self.clone();
        let task = tokio::spawn(async move {
            let mut changed = host.inner.providers.watch_routes();
            let active_interval = Duration::from_secs(60);
            let wake = Arc::new(tokio::sync::Notify::new());
            let mut scan = goat2_host_kit::scan_loop::AdaptiveScanLoop::new(
                goat2_host_kit::scan_loop::ScanCadence {
                    active: active_interval,
                    idle: Duration::from_secs(5 * 60),
                    idle_streak: 2,
                },
                wake.clone(),
            )
            .with_first_pass_after(active_interval);
            let mut active = host.inner.sched.watch_active();
            let mut was_active = *active.borrow_and_update() > 0;
            loop {
                tokio::select! {
                    _ = scan.next_pass() => {
                        host.route_monitor_tick().await;
                        scan.record(*active.borrow() > 0);
                    },
                    res = active.changed() => {
                        if res.is_err() { return; }
                        let is_active = *active.borrow_and_update() > 0;
                        if is_active && !was_active { wake.notify_one(); }
                        was_active = is_active;
                    }
                    res = changed.changed() => {
                        if res.is_err() {
                            return;
                        }
                        host.notify_host_status();
                    }
                }
            }
        });
        self.track(&task);
    }

    /// One run of the route monitor: start the initial provider probes when nothing has (a
    /// headless worker after a reboot: no UI or provider.list ever subscribes, and the probes are
    /// what name the routes), then check every known route again.
    pub async fn route_monitor_tick(&self) {
        drop(self.providers_subscribe());
        self.inner.providers.check_routes().await;
    }

    /// Feed one reading to the pressure monitor and admission.
    pub fn pressure_reading(&self, sample: &crate::pressure::Sample) {
        self.pressure_reading_at_interval(sample, self.inner.opts.pressure_interval);
    }

    pub(super) fn pressure_reading_at_interval(
        &self,
        sample: &crate::pressure::Sample,
        interval: Duration,
    ) {
        let _serial = self
            .inner
            .pressure
            .pressure_feed
            .lock()
            .expect("pressure feed");
        *self
            .inner
            .pressure
            .fleet_reading
            .lock()
            .expect("fleet reading") = Some(sample.reading());
        let snapshot =
            self.inner
                .pressure
                .monitor
                .feed(sample, interval, std::time::SystemTime::now());
        self.publish_pressure(snapshot);
        if !self
            .inner
            .pressure
            .resource_sampled
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            self.inner.sched.touch();
        }
    }

    pub(super) fn pressure_resources_at_interval(
        &self,
        sample: &crate::pressure::Sample,
        interval: Duration,
    ) {
        let _serial = self
            .inner
            .pressure
            .pressure_feed
            .lock()
            .expect("pressure feed");
        let mut reading = sample.reading();
        let mut cache = self
            .inner
            .pressure
            .fleet_reading
            .lock()
            .expect("fleet reading");
        if let Some(old) = cache.as_ref() {
            reading.disk_available_bytes = old.disk_available_bytes;
            reading.disk_total_bytes = old.disk_total_bytes;
        }
        *cache = Some(reading);
        drop(cache);
        let snapshot = self.inner.pressure.monitor.feed_resources(
            sample,
            interval,
            std::time::SystemTime::now(),
        );
        self.publish_pressure(snapshot);
        if !self
            .inner
            .pressure
            .resource_sampled
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            self.inner.sched.touch();
        }
    }

    /// Publishes a reading; true when it woke the disk monitor (a hard hold began).
    pub(super) fn publish_pressure(&self, mut snapshot: crate::pressure::Snapshot) -> bool {
        if let Some(overflow) = self
            .inner
            .pressure
            .disk_overflow
            .lock()
            .expect("disk overflow")
            .as_ref()
            && self.inner.opts.pressure_settings.hard_admission_enabled
        {
            if snapshot.level != crate::pressure::Level::Critical {
                snapshot.since = overflow.since;
            }
            snapshot.level = crate::pressure::Level::Critical;
            snapshot.hard_hold = true;
            snapshot.reasons.insert(0, crate::pressure::Reason {
                signal: crate::pressure::Signal::Disk,
                level: crate::pressure::Level::Critical,
                message: "disk volume tracking is full; new runs are held until the additional volume recovers".to_owned(),
            });
        }
        let before = self.inner.pressure.pressure_now.borrow().clone();
        if snapshot.level != before.level || snapshot.hard_hold != before.hard_hold {
            if snapshot.level == crate::pressure::Level::Ok {
                tracing::info!(target: "goat2_host_core::core", level = snapshot.level.as_str(), "host pressure cleared");
            } else {
                tracing::warn!(
                    target: "goat2_host_core::core",
                    level = snapshot.level.as_str(),
                    reason = %snapshot.busy_message(),
                    "host pressure"
                );
            }
            self.inner.stall.note(
                "pressure",
                serde_json::json!({
                    "level": snapshot.level.as_str(),
                    "hard_hold": snapshot.hard_hold,
                    "reasons": snapshot.reasons.iter().map(|r| r.message.clone()).collect::<Vec<_>>(),
                }),
            );
        }
        // The reading first: set_level wakes the status feed, which must not pair the new
        // admission with the old pressure.
        let level = snapshot.level;
        let hard_hold = snapshot.hard_hold;
        self.inner.pressure.pressure_now.send_replace(snapshot);
        self.inner.sched.set_pressure(level, hard_hold);
        let hold_began = hard_hold && !before.hard_hold;
        if hold_began {
            self.inner.pressure.disk_refresh.notify_one();
            self.inner.pressure.pressure_refresh.notify_one();
        }
        self.inner.sched.touch();
        hold_began
    }

    pub fn has_resource_reading(&self) -> bool {
        self.inner
            .pressure
            .resource_sampled
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn latest_fleet_reading(&self) -> Option<goat2_fleet::Reading> {
        self.inner
            .pressure
            .fleet_reading
            .lock()
            .expect("fleet reading")
            .clone()
    }

    /// This machine's pressure as last read (v1 HostPressure / HostDiskPressure).
    pub fn pressure(&self) -> crate::pressure::Snapshot {
        self.inner.pressure.pressure_now.borrow().clone()
    }

    /// Tests: a sustained critical memory reading, as the resource sampler would publish it (it
    /// stays critical through later disk readings).
    #[cfg(test)]
    pub(crate) fn force_critical_pressure_for_tests(&self) {
        let sample = crate::pressure::Sample {
            kernel_memory_pressure: Some(crate::pressure::KernelPressure::Critical),
            ..Default::default()
        };
        // First sighting, then the same reading once it was sustained.
        let now = std::time::SystemTime::now();
        let interval = std::time::Duration::from_secs(300);
        self.inner
            .pressure
            .monitor
            .feed_resources(&sample, interval, now);
        let snapshot = self.inner.pressure.monitor.feed_resources(
            &sample,
            interval,
            now + self.inner.opts.pressure_settings.sustain,
        );
        self.publish_pressure(snapshot);
    }

    /// Whether measured hard pressure or disk overflow holds new runs.
    pub fn new_run_pressure_held(&self) -> bool {
        self.inner.sched.hard_pressure_held()
            || (self.inner.opts.pressure_settings.hard_admission_enabled
                && self.disk_overflow_active())
    }

    /// Wakes on every pressure reading.
    pub fn watch_pressure(&self) -> tokio::sync::watch::Receiver<crate::pressure::Snapshot> {
        self.inner.pressure.pressure_now.subscribe()
    }

    /// Runs at once, runs waiting, and the threads held by pressure (lane C's HostAdmission).
    pub fn admission(&self) -> sched::Admission {
        self.inner.sched.admission()
    }

    /// Would a person's new run get its slot right now? Lane SQ's startsRun asks this before
    /// marking an input as starting the next run (the critical slot taken under pressure, or a
    /// full fixed cap, make it wait instead).
    pub fn admits_new_run(&self) -> bool {
        self.inner.sched.admits_new_run(sched::Priority::Human)
    }

    /// The latest storage cleanup report, now and on every change (C5-37).
    pub fn watch_storage_cleanup(
        &self,
    ) -> tokio::sync::watch::Receiver<
        Option<Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
    > {
        self.inner.forge.storage_cleanup().watch()
    }

    /// Wakes when admission changes or a pressure reading arrives.
    pub fn watch_admission(&self) -> tokio::sync::watch::Receiver<u64> {
        self.inner.sched.watch()
    }

    /// Wake `subscribe_host_status` subscribers after a host-status field changes.
    pub fn notify_host_status(&self) {
        self.inner.sched.touch();
    }
}

#[cfg(test)]
#[path = "disk_integration_tests.rs"]
mod disk_integration_tests;
