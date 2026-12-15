//! The dream and transactional dream schedulers.

use super::*;

/// Schedule settings for the background dreaming task.
#[derive(Debug, Clone, PartialEq)]
pub struct DreamScheduleConfig {
    pub interval: Duration,
    pub min_cooldown: Duration,
    pub dream_config: DreamConfig,
}

impl Default for DreamScheduleConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30 * 60),
            min_cooldown: Duration::from_secs(60),
            dream_config: DreamConfig::default(),
        }
    }
}

/// Handle controlling a spawned background dreaming scheduler.
#[derive(Clone)]
pub struct DreamSchedulerHandle {
    trigger: Arc<Notify>,
    shutdown_tx: watch::Sender<bool>,
    engine: Arc<MemoryDreamEngine>,
}

impl DreamSchedulerHandle {
    /// Requests an immediate dreaming cycle (subject to cooldown and single-flight guards).
    pub fn trigger_now(&self) {
        self.trigger.notify_one();
    }

    /// Returns the most recent report produced by the engine.
    pub fn last_report(&self) -> Option<MemoryDreamReport> {
        self.engine.last_report()
    }

    /// Signals the background scheduler loop to exit cleanly.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

/// Spawns a weak-referenced background dreaming scheduler driven by periodic ticks,
/// manual triggers, and a clean shutdown watch channel.
pub fn spawn_dream_scheduler(
    service: Arc<MemoryService>,
    engine: Arc<MemoryDreamEngine>,
    source: Arc<dyn DreamTurnSource>,
    schedule: DreamScheduleConfig,
) -> DreamSchedulerHandle {
    let trigger = Arc::new(Notify::new());
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

    let weak_service = Arc::downgrade(&service);
    let weak_engine = Arc::downgrade(&engine);
    let trigger_bg = trigger.clone();

    let use_schedule_cfg = schedule.dream_config != DreamConfig::default();
    let interval = schedule.interval.max(Duration::from_millis(10));
    let min_cooldown = schedule.min_cooldown;
    let schedule_cfg = schedule.dream_config;

    tokio::spawn(async move {
        let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_run: Option<tokio::time::Instant> = None;

        loop {
            let triggered_manually = tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        return;
                    }
                    continue;
                }
                _ = ticker.tick() => false,
                _ = trigger_bg.notified() => true,
            };

            if *shutdown_rx.borrow() {
                return;
            }

            if let Some(prev) = last_run
                && prev.elapsed() < min_cooldown
            {
                if !triggered_manually {
                    continue;
                }
                let wait = min_cooldown.saturating_sub(prev.elapsed());
                tokio::select! {
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            return;
                        }
                    }
                    _ = tokio::time::sleep(wait) => {}
                }
                if *shutdown_rx.borrow() {
                    return;
                }
            }

            let (Some(svc), Some(eng)) = (weak_service.upgrade(), weak_engine.upgrade()) else {
                return;
            };

            let source_bg = Arc::clone(&source);
            let threads = match tokio::task::spawn_blocking(move || source_bg.collect_threads())
                .await
            {
                Ok(t) => t,
                Err(err) => {
                    tracing::warn!(target: "goat2_host_memory::memory::dream", %err, "dream turn source collection task failed");
                    let failed_ts = format_rfc3339(Utc::now());
                    eng.store_last_report(failed_report(
                        format!("dream-{}", Uuid::new_v4().simple()),
                        &failed_ts,
                    ));
                    last_run = Some(tokio::time::Instant::now());
                    continue;
                }
            };
            let cfg = if use_schedule_cfg {
                &schedule_cfg
            } else {
                eng.config()
            };
            match eng
                .run_cycle_with_config(&svc, &threads, Utc::now(), cfg)
                .await
            {
                Ok(report) => {
                    tracing::debug!(
                        target: "goat2_host_memory::memory::dream",
                        run_id = %report.run_id,
                        status = ?report.status,
                        facts_written = report.facts_written,
                        "dream scheduler cycle finished"
                    );
                }
                Err(err) => {
                    tracing::warn!(target: "goat2_host_memory::memory::dream", %err, "dream scheduler cycle failed");
                    let failed_ts = format_rfc3339(Utc::now());
                    eng.store_last_report(failed_report(
                        format!("dream-{}", Uuid::new_v4().simple()),
                        &failed_ts,
                    ));
                }
            }
            last_run = Some(tokio::time::Instant::now());
        }
    });

    DreamSchedulerHandle {
        trigger,
        shutdown_tx,
        engine,
    }
}

pub(super) fn cancelled_transactional_result(
    run_id: String,
    ts_str: &str,
    dream_epoch: u64,
) -> TransactionalDreamResult {
    TransactionalDreamResult {
        report: skipped_report(run_id, ts_str),
        dream_epoch,
        entries_consumed: 0,
        pruned_episodic_shards: 0,
        pending_l1_approval: None,
        pending_l1_approvals: Vec::new(),
        file_changes: Vec::new(),
        cancelled: true,
        note: Some("cancelled".to_owned()),
        executed_tier: DreamExecutionTier::Tier0Deterministic,
        executed_mode: "deterministic".to_owned(),
        resolved_model: None,
        fallback_reason: None,
        agent_turns: None,
        duration_ms: None,
        usage_summary: None,
        agentic_telemetry: None,
    }
}

/// Spawns the hourly background Home-leader transactional dreaming scheduler.
/// Uses weak references to [`MemoryService`] and [`MemoryDreamEngine`] so it terminates on drop.
pub fn spawn_transactional_dream_scheduler(
    service: Arc<MemoryService>,
    engine: Arc<MemoryDreamEngine>,
    check_interval: Duration,
) -> DreamSchedulerHandle {
    let trigger = Arc::new(Notify::new());
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let weak_service = Arc::downgrade(&service);
    let weak_engine = Arc::downgrade(&engine);
    let trigger_bg = trigger.clone();
    let auto_check = Arc::clone(&engine.auto_check);
    let interval = check_interval.max(Duration::from_secs(1));

    tokio::spawn(async move {
        let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            let manual = tokio::select! {
                _ = auto_check.notified() => false,
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        return;
                    }
                    continue;
                }
                _ = ticker.tick() => false,
                _ = trigger_bg.notified() => true,
            };
            if *shutdown_rx.borrow() {
                return;
            }
            let (Some(svc), Some(eng)) = (weak_service.upgrade(), weak_engine.upgrade()) else {
                return;
            };
            if !manual && !svc.is_dream_enabled() {
                continue;
            }
            let dream_model = svc.dream_model_config();
            let opts = TransactionalDreamOptions {
                dry_run: false,
                force: manual,
                require_l1_approval: svc.dream_require_l1_approval(),
                episodic_retention: svc.episodic_retention(),
                model_policy: Some(DreamModelPolicy::from_contract(&dream_model)),
                pinned_options: dream_model.selection.and_then(|s| s.options),
                ..TransactionalDreamOptions::default()
            };
            match svc.run_transactional_dream_now(opts).await {
                Ok(res) => {
                    tracing::debug!(
                        target: "goat2_host_memory::memory::dream",
                        run_id = %res.report.run_id,
                        status = ?res.report.status,
                        entries = res.entries_consumed,
                        facts_written = res.report.facts_written,
                        "transactional dream scheduler cycle finished"
                    );
                }
                Err(err) => {
                    tracing::warn!(target: "goat2_host_memory::memory::dream", %err, "transactional dream scheduler cycle failed");
                    let failed_ts = format_rfc3339(Utc::now());
                    eng.store_last_report(failed_report(
                        format!("dream-{}", Uuid::new_v4().simple()),
                        &failed_ts,
                    ));
                    svc.mark_status_dirty();
                }
            }
        }
    });

    DreamSchedulerHandle {
        trigger,
        shutdown_tx,
        engine,
    }
}
