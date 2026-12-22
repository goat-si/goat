//! Background provider catalog auto-refresh: binary-drift detection, bounded error-recovery
//! backoff, provisional-catalog retry, and steady-state TTL refresh.
//!
//! Keeps newly released models (server-side or after a CLI auto-update) surfacing automatically
//! without manual Refresh clicks, while preventing heavy-bundle drivers (Antigravity) from
//! auto-spawning unless the installed runtime binary actually changed on disk.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_contracts::{CatalogFreshness, ProviderProbeResult, ServerProviderState};
use tokio::sync::watch;

use super::super::catalog_cache::{
    self, PROVISIONAL_TTL_MS, STEADY_TTL_MS, binary_fingerprint, binary_fingerprint_for_path,
};
use super::super::{ProviderInstance, Providers, ProvidersHost};
use super::holds_no_result;
use crate::engine::ProbeOptions;

/// Polling cadence of the background auto-refresh loop (stat-only when nothing is due).
pub const AUTO_REFRESH_TICK: Duration = Duration::from_secs(60);
/// Steady-state TTL for heavy-bundle drivers (non-spawning check unless binary changed).
pub const HEAVY_STEADY_TTL_MS: u64 = 60 * 60 * 1_000;
/// Bounded exponential backoff ladder for transient error / unauthenticated recovery.
const ERROR_BACKOFF_MS: [u64; 4] = [60_000, 120_000, 300_000, STEADY_TTL_MS];
/// Bounded backoff ladder when a Ready provider stays on a provisional (<=1 or fallback) catalog.
const PROVISIONAL_BACKOFF_MS: [u64; 4] = [PROVISIONAL_TTL_MS, 60_000, 120_000, 300_000];
/// Env opt-out for headless test harnesses or operators who disable background polling.
const DISABLE_AUTO_REFRESH_ENV: &str = "GOAT2_DISABLE_PROVIDER_AUTO_REFRESH";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshReason {
    BinaryDrift,
    ErrorRecovery,
    ProvisionalTtl,
    SteadyTtl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshDecision {
    pub refresh_models: bool,
    pub skip_heavy_spawn: bool,
    pub reason: RefreshReason,
}

impl RefreshDecision {
    pub fn probe_options(self) -> ProbeOptions {
        ProbeOptions::default()
            .with_refresh_models(self.refresh_models)
            .with_skip_heavy_spawn(self.skip_heavy_spawn)
    }
}

#[derive(Debug, Clone, Default)]
struct InstanceMeta {
    last_probe_ms: u64,
    /// Path-only binary stat fingerprint (independent of version string so `stat()` matches).
    last_binary_stat_fp: Option<String>,
    consecutive_failures: u32,
    provisional_attempts: u32,
}

/// Pure, clock-injected decision state for provider auto-refresh.
#[derive(Debug, Default)]
pub struct AutoRefreshTracker {
    instances: HashMap<String, InstanceMeta>,
}

fn is_heavy_driver(driver: &str) -> bool {
    driver == crate::engine::acp::ANTIGRAVITY
}

fn is_provisional_ready(probe: &ProviderProbeResult) -> bool {
    probe.status == ServerProviderState::Ready
        && (probe.models.len() <= 1
            || probe.catalog_freshness == Some(CatalogFreshness::CuratedFallback))
}

impl AutoRefreshTracker {
    /// Record an applied probe result for `instance_id` at `now_ms`.
    pub fn record_probe(&mut self, instance_id: &str, probe: &ProviderProbeResult, now_ms: u64) {
        let entry = self.instances.entry(instance_id.to_owned()).or_default();
        entry.last_probe_ms = now_ms;
        // Hash path + size + mtime without the version string so a fast `stat()` check matches
        // the exact same key on subsequent ticks without spawning `<cli> --version`.
        entry.last_binary_stat_fp = binary_fingerprint_for_path(None, probe.binary_path.as_deref())
            .or_else(|| binary_fingerprint(probe));
        if probe.status == ServerProviderState::Ready {
            entry.consecutive_failures = 0;
            if is_provisional_ready(probe) {
                entry.provisional_attempts = entry.provisional_attempts.saturating_add(1);
            } else {
                entry.provisional_attempts = 0;
            }
        } else {
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            entry.provisional_attempts = 0;
        }
    }

    /// Forget tracking state when an instance is removed.
    pub fn remove(&mut self, instance_id: &str) {
        self.instances.remove(instance_id);
    }

    /// Decide whether `instance` needs a background refresh at `now_ms`.
    pub fn evaluate_instance(
        &self,
        instance: &ProviderInstance,
        probe: &ProviderProbeResult,
        current_binary_stat_fp: Option<&str>,
        now_ms: u64,
    ) -> Option<RefreshDecision> {
        if !instance.enabled || !probe.installed || holds_no_result(probe) {
            return None;
        }
        let meta = self.instances.get(&instance.instance_id)?;
        let heavy = is_heavy_driver(&instance.driver);

        // 1. Binary fingerprint changed on disk (CLI auto-updated in background).
        if let (Some(prev), Some(curr)) =
            (meta.last_binary_stat_fp.as_deref(), current_binary_stat_fp)
            && prev != curr
        {
            return Some(RefreshDecision {
                refresh_models: true,
                skip_heavy_spawn: false,
                reason: RefreshReason::BinaryDrift,
            });
        }

        let elapsed = now_ms.saturating_sub(meta.last_probe_ms);

        // 2. Transient error / warning / unauthenticated recovery with bounded backoff.
        if probe.status != ServerProviderState::Ready {
            let idx = (meta.consecutive_failures.saturating_sub(1) as usize)
                .min(ERROR_BACKOFF_MS.len() - 1);
            if elapsed >= ERROR_BACKOFF_MS[idx] {
                return Some(RefreshDecision {
                    refresh_models: !heavy,
                    skip_heavy_spawn: heavy,
                    reason: RefreshReason::ErrorRecovery,
                });
            }
            return None;
        }

        // 3. Provisional catalog while Ready (<=1 model or CuratedFallback).
        if is_provisional_ready(probe) {
            let idx = (meta.provisional_attempts.saturating_sub(1) as usize)
                .min(PROVISIONAL_BACKOFF_MS.len() - 1);
            if elapsed >= PROVISIONAL_BACKOFF_MS[idx] {
                return Some(RefreshDecision {
                    refresh_models: !heavy,
                    skip_heavy_spawn: heavy,
                    reason: RefreshReason::ProvisionalTtl,
                });
            }
            return None;
        }

        // 4. Steady-state TTL expiry for live-capable providers.
        let steady_ttl = if heavy {
            HEAVY_STEADY_TTL_MS
        } else {
            STEADY_TTL_MS
        };
        if elapsed >= steady_ttl {
            return Some(RefreshDecision {
                refresh_models: !heavy,
                skip_heavy_spawn: heavy,
                reason: RefreshReason::SteadyTtl,
            });
        }
        None
    }
}

/// Lifecycle owner for the background auto-refresh loop on [Providers].
pub struct AutoRefreshControl {
    started: AtomicBool,
    stop_tx: watch::Sender<bool>,
    task: Mutex<Option<tokio::task::AbortHandle>>,
    tracker: Mutex<AutoRefreshTracker>,
}

impl Default for AutoRefreshControl {
    fn default() -> Self {
        let (stop_tx, _) = watch::channel(false);
        Self {
            started: AtomicBool::new(false),
            stop_tx,
            task: Mutex::new(None),
            tracker: Mutex::new(AutoRefreshTracker::default()),
        }
    }
}

impl AutoRefreshControl {
    pub(crate) fn record_probe(&self, instance_id: &str, probe: &ProviderProbeResult, now_ms: u64) {
        self.tracker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record_probe(instance_id, probe, now_ms);
    }

    pub(crate) fn remove(&self, instance_id: &str) {
        self.tracker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(instance_id);
    }

    pub(crate) fn stop(&self) {
        let _ = self.stop_tx.send(true);
        if let Some(handle) = self
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
    }

    #[cfg(test)]
    pub(crate) fn is_started(&self) -> bool {
        self.started.load(Ordering::SeqCst)
    }
}

fn auto_refresh_disabled() -> bool {
    std::env::var(DISABLE_AUTO_REFRESH_ENV).is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    })
}

impl Providers {
    /// Start the background provider catalog auto-refresh loop at most once (called from
    /// `Host::start()` alongside the other host loops, before any test records `tracked_tasks()`,
    /// so manual-refresh-first and `initial_refresh` paths both stay covered).
    pub fn start_auto_refresh(&self, host: &dyn ProvidersHost) {
        if auto_refresh_disabled() {
            return;
        }
        self.start_auto_refresh_with_interval(host, AUTO_REFRESH_TICK);
    }

    pub(crate) fn start_auto_refresh_with_interval(
        &self,
        host: &dyn ProvidersHost,
        interval_dur: Duration,
    ) {
        if self
            .auto_refresh
            .started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let mut stop_rx = self.auto_refresh.stop_tx.subscribe();
        if *stop_rx.borrow() {
            return;
        }
        let owned_host = host.clone_host();
        let task = tokio::spawn(async move {
            let mut interval =
                tokio::time::interval_at(tokio::time::Instant::now() + interval_dur, interval_dur);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    changed = stop_rx.changed() => {
                        if changed.is_err() || *stop_rx.borrow() {
                            break;
                        }
                    }
                    _ = interval.tick() => {
                        if *stop_rx.borrow() {
                            break;
                        }
                        owned_host.providers().run_auto_refresh_tick(&*owned_host, &stop_rx).await;
                    }
                }
            }
        });
        host.track(&task);
        let mut slot = self
            .auto_refresh
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *self.auto_refresh.stop_tx.borrow() {
            task.abort();
        } else {
            *slot = Some(task.abort_handle());
        }
    }

    /// Stop the background auto-refresh loop immediately and release its host handle.
    pub fn stop_auto_refresh(&self) {
        self.auto_refresh.stop();
    }

    /// Execute one auto-refresh evaluation cycle (fast disk stat + targeted re-probes for due
    /// instances only).
    pub(crate) async fn run_auto_refresh_tick(
        &self,
        host: &dyn ProvidersHost,
        stop_rx: &watch::Receiver<bool>,
    ) {
        let candidates: Vec<(ProviderInstance, ProviderProbeResult)> = {
            let state = self.state.lock().expect("providers");
            if !state.ready {
                return;
            }
            state
                .instances
                .iter()
                .filter(|i| self.listed(i) && i.enabled)
                .filter_map(|i| {
                    let probe = state.probes.get(&i.instance_id)?.clone();
                    Some((i.clone(), probe))
                })
                .collect()
        };
        if candidates.is_empty() {
            return;
        }

        let paths: Vec<Option<String>> = candidates
            .iter()
            .map(|(_, p)| p.binary_path.clone())
            .collect();
        let fingerprints = tokio::task::spawn_blocking(move || {
            paths
                .into_iter()
                .map(|p| binary_fingerprint_for_path(None, p.as_deref()))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();

        let now_ms = catalog_cache::now_unix_ms();
        let due: Vec<(String, RefreshDecision)> = {
            let tracker = self
                .auto_refresh
                .tracker
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            candidates
                .iter()
                .enumerate()
                .filter_map(|(idx, (instance, probe))| {
                    let fp = fingerprints.get(idx).and_then(|v| v.as_deref());
                    let decision = tracker.evaluate_instance(instance, probe, fp, now_ms)?;
                    Some((instance.instance_id.clone(), decision))
                })
                .collect()
        };

        for (instance_id, decision) in due {
            if *stop_rx.borrow() {
                break;
            }
            tracing::info!(
                target: "goat2_host_engines::providers",
                instance = %instance_id,
                reason = ?decision.reason,
                refresh_models = decision.refresh_models,
                skip_heavy_spawn = decision.skip_heavy_spawn,
                "auto-refreshing provider catalog"
            );
            let _ = self
                .refresh_with_options(host, Some(&instance_id), decision.probe_options())
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel};

    fn probe_with(
        status: ServerProviderState,
        models: &[&str],
        freshness: Option<CatalogFreshness>,
        binary_path: Option<&str>,
    ) -> ProviderProbeResult {
        ProviderProbeResult {
            installed: true,
            version: Some("1.0.0".into()),
            installed_version: None,
            cli: None,
            binary_path: binary_path.map(str::to_owned),
            status,
            auth: ServerProviderAuth::with_status(if status == ServerProviderState::Ready {
                ServerProviderAuthStatus::Authenticated
            } else {
                ServerProviderAuthStatus::Unauthenticated
            }),
            models: models
                .iter()
                .map(|slug| ServerProviderModel {
                    slug: (*slug).into(),
                    name: (*slug).into(),
                    short_name: None,
                    sub_provider: None,
                    aliases: None,
                    badge: None,
                    is_custom: false,
                    is_default: None,
                    is_legacy: None,
                    supports_text_generation: None,
                    capabilities: None,
                })
                .collect(),
            slash_commands: None,
            skills: None,
            checked_at: "2026-12-22T00:00:00Z".into(),
            message: None,
            catalog_freshness: freshness,
            catalog_fetched_at: None,
        }
    }

    #[test]
    fn binary_drift_triggers_immediate_refresh_even_before_ttl() {
        let mut tracker = AutoRefreshTracker::default();
        let inst = ProviderInstance::default_slot("claudeAgent");
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("claude");
        std::fs::write(&bin, b"v1").unwrap();
        let bin_str = bin.to_string_lossy().into_owned();
        let probe = probe_with(
            ServerProviderState::Ready,
            &["claude-opus-5-5", "claude-sonnet-5-5"],
            Some(CatalogFreshness::Live),
            Some(&bin_str),
        );
        let fp_v1 = binary_fingerprint_for_path(None, Some(&bin_str));
        tracker.record_probe("claudeAgent", &probe, 1_000);
        assert_eq!(
            tracker.evaluate_instance(&inst, &probe, fp_v1.as_deref(), 2_000),
            None
        );

        std::fs::write(&bin, b"v2-newer-binary").unwrap();
        let fp_v2 = binary_fingerprint_for_path(None, Some(&bin_str));
        assert_ne!(fp_v1, fp_v2);
        assert_eq!(
            tracker.evaluate_instance(&inst, &probe, fp_v2.as_deref(), 2_000),
            Some(RefreshDecision {
                refresh_models: true,
                skip_heavy_spawn: false,
                reason: RefreshReason::BinaryDrift,
            })
        );
    }

    #[test]
    fn error_recovery_backs_off_and_resets_on_ready() {
        let mut tracker = AutoRefreshTracker::default();
        let inst = ProviderInstance::default_slot("claudeAgent");
        let err_probe = probe_with(ServerProviderState::Error, &[], None, None);

        tracker.record_probe("claudeAgent", &err_probe, 0);
        assert_eq!(
            tracker.evaluate_instance(&inst, &err_probe, None, 59_999),
            None
        );
        assert_eq!(
            tracker.evaluate_instance(&inst, &err_probe, None, 60_000),
            Some(RefreshDecision {
                refresh_models: true,
                skip_heavy_spawn: false,
                reason: RefreshReason::ErrorRecovery,
            })
        );

        // Second consecutive failure backs off to 120s.
        tracker.record_probe("claudeAgent", &err_probe, 60_000);
        assert_eq!(
            tracker.evaluate_instance(&inst, &err_probe, None, 179_999),
            None
        );
        assert!(
            tracker
                .evaluate_instance(&inst, &err_probe, None, 180_000)
                .is_some()
        );

        // Ready resets failure counter and applies 15m steady TTL.
        let ready_probe = probe_with(
            ServerProviderState::Ready,
            &["claude-opus-5-6", "claude-sonnet-5-6"],
            Some(CatalogFreshness::Live),
            None,
        );
        tracker.record_probe("claudeAgent", &ready_probe, 200_000);
        assert_eq!(
            tracker.evaluate_instance(&inst, &ready_probe, None, 200_000 + STEADY_TTL_MS - 1),
            None
        );
        assert_eq!(
            tracker.evaluate_instance(&inst, &ready_probe, None, 200_000 + STEADY_TTL_MS),
            Some(RefreshDecision {
                refresh_models: true,
                skip_heavy_spawn: false,
                reason: RefreshReason::SteadyTtl,
            })
        );
    }

    #[test]
    fn antigravity_never_spawns_bundle_on_periodic_or_error_refresh_unless_binary_drifts() {
        let mut tracker = AutoRefreshTracker::default();
        let inst = ProviderInstance::default_slot("antigravity");
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("agy");
        std::fs::write(&bin, b"agy-v1").unwrap();
        let bin_str = bin.to_string_lossy().into_owned();
        let fp_v1 = binary_fingerprint_for_path(None, Some(&bin_str));

        let err_probe = probe_with(ServerProviderState::Error, &[], None, Some(&bin_str));
        tracker.record_probe("antigravity", &err_probe, 0);
        assert_eq!(
            tracker.evaluate_instance(&inst, &err_probe, fp_v1.as_deref(), 60_000),
            Some(RefreshDecision {
                refresh_models: false,
                skip_heavy_spawn: true,
                reason: RefreshReason::ErrorRecovery,
            })
        );

        let ready_probe = probe_with(
            ServerProviderState::Ready,
            &["gemini-4-neon", "gemini-4-hydrogen"],
            Some(CatalogFreshness::Live),
            Some(&bin_str),
        );
        tracker.record_probe("antigravity", &ready_probe, 100_000);
        assert_eq!(
            tracker.evaluate_instance(
                &inst,
                &ready_probe,
                fp_v1.as_deref(),
                100_000 + STEADY_TTL_MS
            ),
            None
        );
        assert_eq!(
            tracker.evaluate_instance(
                &inst,
                &ready_probe,
                fp_v1.as_deref(),
                100_000 + HEAVY_STEADY_TTL_MS
            ),
            Some(RefreshDecision {
                refresh_models: false,
                skip_heavy_spawn: true,
                reason: RefreshReason::SteadyTtl,
            })
        );

        // When `agy` binary changes on disk, refresh_models=true & skip_heavy_spawn=false.
        std::fs::write(&bin, b"agy-v2-updated").unwrap();
        let fp_v2 = binary_fingerprint_for_path(None, Some(&bin_str));
        assert_eq!(
            tracker.evaluate_instance(&inst, &ready_probe, fp_v2.as_deref(), 105_000),
            Some(RefreshDecision {
                refresh_models: true,
                skip_heavy_spawn: false,
                reason: RefreshReason::BinaryDrift,
            })
        );
    }

    #[test]
    fn provisional_catalog_retries_at_30s_and_skips_disabled_instances() {
        let mut tracker = AutoRefreshTracker::default();
        let mut inst = ProviderInstance::default_slot("pi");
        let provisional = probe_with(
            ServerProviderState::Ready,
            &["default"],
            Some(CatalogFreshness::CuratedFallback),
            None,
        );
        tracker.record_probe("pi", &provisional, 10_000);
        assert_eq!(
            tracker.evaluate_instance(&inst, &provisional, None, 10_000 + PROVISIONAL_TTL_MS - 1),
            None
        );
        assert_eq!(
            tracker.evaluate_instance(&inst, &provisional, None, 10_000 + PROVISIONAL_TTL_MS),
            Some(RefreshDecision {
                refresh_models: true,
                skip_heavy_spawn: false,
                reason: RefreshReason::ProvisionalTtl,
            })
        );

        inst.enabled = false;
        assert_eq!(
            tracker.evaluate_instance(&inst, &provisional, None, 10_000 + STEADY_TTL_MS),
            None
        );
    }

    #[tokio::test]
    async fn start_auto_refresh_is_idempotent_and_stop_releases_host_arc() {
        use std::sync::{Arc, Weak};

        struct StubHost {
            providers: Providers,
            store: Arc<dyn goat2_host_store::ThreadStore>,
            tracked: Mutex<Vec<tokio::task::AbortHandle>>,
        }

        #[async_trait::async_trait]
        impl ProvidersHost for StubHost {
            fn track(&self, task: &tokio::task::JoinHandle<()>) {
                self.tracked.lock().unwrap().push(task.abort_handle());
            }
            fn publish_refreshed(&self, _id: &goat2_contracts::ThreadId) -> bool {
                false
            }
            fn signin_links(&self) -> Vec<crate::SigninLink> {
                Vec::new()
            }
            fn store(&self) -> &Arc<dyn goat2_host_store::ThreadStore> {
                &self.store
            }
            fn providers(&self) -> &Providers {
                &self.providers
            }
            fn sandbox_gate_reason(&self) -> Option<String> {
                None
            }
            fn plan_mode_enabled(&self) -> bool {
                false
            }
            async fn host_skills(
                &self,
                _driver: &str,
                _cwd: Option<&str>,
            ) -> Vec<goat2_contracts::ServerProviderSkill> {
                Vec::new()
            }
            fn clone_host(&self) -> Arc<dyn ProvidersHost> {
                panic!("use wrapper Arc in test")
            }
        }

        struct ArcHost(Arc<StubHost>);

        #[async_trait::async_trait]
        impl ProvidersHost for ArcHost {
            fn track(&self, task: &tokio::task::JoinHandle<()>) {
                self.0.track(task);
            }
            fn publish_refreshed(&self, id: &goat2_contracts::ThreadId) -> bool {
                self.0.publish_refreshed(id)
            }
            fn signin_links(&self) -> Vec<crate::SigninLink> {
                self.0.signin_links()
            }
            fn store(&self) -> &Arc<dyn goat2_host_store::ThreadStore> {
                self.0.store()
            }
            fn providers(&self) -> &Providers {
                self.0.providers()
            }
            fn sandbox_gate_reason(&self) -> Option<String> {
                self.0.sandbox_gate_reason()
            }
            fn plan_mode_enabled(&self) -> bool {
                self.0.plan_mode_enabled()
            }
            async fn host_skills(
                &self,
                driver: &str,
                cwd: Option<&str>,
            ) -> Vec<goat2_contracts::ServerProviderSkill> {
                self.0.host_skills(driver, cwd).await
            }
            fn clone_host(&self) -> Arc<dyn ProvidersHost> {
                Arc::new(ArcHost(Arc::clone(&self.0)))
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = goat2_host_store::LaneAStore::open(dir.path()).unwrap();
        let store: Arc<dyn goat2_host_store::ThreadStore> = Arc::new(store);
        let stub = Arc::new(StubHost {
            providers: Providers::open(dir.path(), std::collections::BTreeMap::new()),
            store,
            tracked: Mutex::new(Vec::new()),
        });
        let weak: Weak<StubHost> = Arc::downgrade(&stub);
        let host = ArcHost(Arc::clone(&stub));

        // Simulate manual full refresh claiming the initial probe BEFORE auto-refresh checks.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        host.providers()
            .refresh_for_command(&host, None, ProbeOptions::default(), deadline, deadline)
            .await
            .unwrap();
        assert!(!host.providers().auto_refresh.is_started());

        // Starting auto-refresh twice spawns exactly one tracked background loop.
        host.providers()
            .start_auto_refresh_with_interval(&host, Duration::from_secs(3600));
        host.providers()
            .start_auto_refresh_with_interval(&host, Duration::from_secs(3600));
        assert!(host.providers().auto_refresh.is_started());
        assert_eq!(
            stub.tracked.lock().unwrap().len(),
            2,
            "one refresh task + one idempotent auto-refresh loop"
        );

        // Stopping auto-refresh aborts the loop and releases its strong Arc<StubHost>.
        host.providers().stop_auto_refresh();
        drop(host);
        drop(stub);
        for _ in 0..50 {
            if weak.upgrade().is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            weak.upgrade().is_none(),
            "stop_auto_refresh must drop the loop's strong host reference"
        );
    }
}
