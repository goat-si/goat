//! Synchronous, lock-safe UniFFI [`SupervisorHandle`] with atomic wake-once-per-cycle pull-drain.
//!
//! Locking contract:
//! - One internal mutex (`state`) atomically guards supervisor state, subscriber identity, and
//!   outstanding wake ownership `(subscription_id, wake_cycle)`.
//! - NEVER hold `state` while invoking [`SupervisorChangeListener::on_changes_available`] OR while
//!   dropping a foreign `Arc<dyn SupervisorChangeListener>` (so foreign destructors and reentrant
//!   callbacks can never deadlock or interleave between unsubscribe and wake release).
//! - Wake discipline:
//!   - A mutation queues >= 1 event; under one lock it claims `(sub_id, next_cycle)` if a listener
//!     is registered and `active_wake` is `None`, clones the listener `Arc`, releases the lock, and
//!     invokes `on_changes_available` inside `catch_unwind`.
//!   - Subsequent mutations while `active_wake.is_some()` emit zero extra wakes.
//!   - `drain_events` clears `active_wake` once `!batch.has_more`.
//!   - `unsubscribe` atomically removes the listener AND clears its `active_wake` under the same
//!     lock before dropping the old listener unlocked, so any concurrent replacement subscriber
//!     immediately sees pending events.
//!   - A failed or panicking callback re-arms ONLY if `active_wake == Some((sub_id, cycle))`.
//! - Zero panics across FFI boundary; zero `unwrap()` in production code.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::supervisor::{
    ConnectionSupervisor, MachineInterestLevel, SupervisorConfig, fold_machine_interest_levels,
};

use super::convert_events::stats_to_ffi;
use super::types::{
    FfiSupervisorCatalogDiff, FfiSupervisorChangeSignal, FfiSupervisorCommand, FfiSupervisorConfig,
    FfiSupervisorConnectionStatus, FfiSupervisorDirectAddressHint, FfiSupervisorDrainState,
    FfiSupervisorError, FfiSupervisorEventBatch, FfiSupervisorHostInput, FfiSupervisorHostRecord,
    FfiSupervisorHostState, FfiSupervisorLifecyclePhase, FfiSupervisorListenerError,
    FfiSupervisorNetworkConnectivity, FfiSupervisorPeerReachability, FfiSupervisorRouteCandidate,
    FfiSupervisorRoutePreference, FfiSupervisorSocketEventDisposition, FfiSupervisorStats,
};
use super::types_failover::{
    FfiFoldedMachineInterestPlan, FfiHubCandidate, FfiHubFailoverConfig, FfiHubFailoverState,
    FfiHubHealth, FfiMachineInterestInput, FfiMachineInterestLevel,
};
use crate::thread_session_ffi::FfiClientSurface;

/// Foreign consumer woken once per non-empty supervisor event cycle.
#[uniffi::export(with_foreign)]
pub trait SupervisorChangeListener: Send + Sync {
    /// Queued supervisor events are available; call `drain_events` until `has_more` is false.
    fn on_changes_available(
        &self,
        signal: FfiSupervisorChangeSignal,
    ) -> Result<(), FfiSupervisorListenerError>;
}

struct PendingWake {
    subscription_id: u64,
    cycle: u64,
    listener: Arc<dyn SupervisorChangeListener>,
    signal: FfiSupervisorChangeSignal,
}

struct HandleState {
    supervisor: ConnectionSupervisor,
    next_sub_id: u64,
    active_listener: Option<(u64, Arc<dyn SupervisorChangeListener>)>,
    next_wake_cycle: u64,
    active_wake: Option<(u64, u64)>,
}

impl HandleState {
    fn new(supervisor: ConnectionSupervisor) -> Self {
        Self {
            supervisor,
            next_sub_id: 0,
            active_listener: None,
            next_wake_cycle: 0,
            active_wake: None,
        }
    }

    fn claim_wake(&mut self) -> Option<PendingWake> {
        let pending = self.supervisor.pending_events();
        if pending == 0 || self.active_wake.is_some() {
            return None;
        }
        let (sub_id, listener) = self.active_listener.as_ref()?;
        self.next_wake_cycle = self.next_wake_cycle.saturating_add(1);
        let cycle = self.next_wake_cycle;
        self.active_wake = Some((*sub_id, cycle));
        Some(PendingWake {
            subscription_id: *sub_id,
            cycle,
            listener: Arc::clone(listener),
            signal: FfiSupervisorChangeSignal {
                revision: self.supervisor.event_revision(),
                pending_events: pending,
            },
        })
    }

    fn release_wake_if_matching(&mut self, subscription_id: u64, cycle: u64) {
        if self.active_wake == Some((subscription_id, cycle)) {
            self.active_wake = None;
        }
    }
}

/// Thread-safe, synchronous UniFFI handle wrapping [`ConnectionSupervisor`].
#[derive(uniffi::Object)]
pub struct SupervisorHandle {
    state: Mutex<HandleState>,
    listener_failures: AtomicU64,
}

fn lock_state(
    mutex: &Mutex<HandleState>,
) -> Result<MutexGuard<'_, HandleState>, FfiSupervisorError> {
    mutex.lock().map_err(|_| FfiSupervisorError::Poisoned)
}

fn guard_ffi_call<T>(
    f: impl FnOnce() -> Result<T, FfiSupervisorError>,
) -> Result<T, FfiSupervisorError> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(FfiSupervisorError::Internal {
            reason: "panic caught at supervisor FFI boundary".into(),
        })
    })
}

impl SupervisorHandle {
    pub(super) fn read<R>(
        &self,
        f: impl FnOnce(&ConnectionSupervisor) -> R,
    ) -> Result<R, FfiSupervisorError> {
        guard_ffi_call(|| {
            let guard = lock_state(&self.state)?;
            Ok(f(&guard.supervisor))
        })
    }

    pub(super) fn mutate<R>(
        &self,
        f: impl FnOnce(&mut ConnectionSupervisor) -> Result<R, FfiSupervisorError>,
    ) -> Result<R, FfiSupervisorError> {
        guard_ffi_call(|| {
            let (out, wake) = {
                let mut guard = lock_state(&self.state)?;
                let out = f(&mut guard.supervisor)?;
                let wake = guard.claim_wake();
                (out, wake)
            };
            if let Some(pending) = wake {
                self.deliver_wake(pending)?;
            }
            Ok(out)
        })
    }

    /// One lifecycle step: `is_current`, the mode of the process links and `apply` under one lock. A newer step that began
    /// after the check waits for this lock and so lands last. `is_current` must take no lock.
    pub(crate) fn publish_lifecycle(
        &self,
        phase: FfiSupervisorLifecyclePhase,
        is_current: impl FnOnce() -> bool,
        apply: impl FnOnce(&mut ConnectionSupervisor),
    ) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            if is_current() {
                super::link_recovery::follow_lifecycle(phase);
                apply(sup);
            }
            Ok(())
        })
    }

    /// Invoke a claimed wake outside all locks; re-arms ONLY the exact `(sub_id, cycle)` on failure.
    fn deliver_wake(&self, pending: PendingWake) -> Result<(), FfiSupervisorError> {
        let PendingWake {
            subscription_id,
            cycle,
            listener,
            signal,
        } = pending;
        let ok = matches!(
            catch_unwind(AssertUnwindSafe(|| listener.on_changes_available(signal))),
            Ok(Ok(()))
        );
        // Drop foreign listener completely outside the state lock.
        drop(listener);
        if !ok {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
            lock_state(&self.state)?.release_wake_if_matching(subscription_id, cycle);
        }
        Ok(())
    }
}

#[uniffi::export]
impl SupervisorHandle {
    /// Create a supervisor handle using default configuration.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(HandleState::new(ConnectionSupervisor::with_default_config())),
            listener_failures: AtomicU64::new(0),
        })
    }

    /// Create a supervisor handle with custom validated configuration.
    #[uniffi::constructor]
    pub fn with_config(config: FfiSupervisorConfig) -> Result<Arc<Self>, FfiSupervisorError> {
        guard_ffi_call(|| {
            let core_cfg: SupervisorConfig = config.into();
            let supervisor = ConnectionSupervisor::new(core_cfg)?;
            Ok(Arc::new(Self {
                state: Mutex::new(HandleState::new(supervisor)),
                listener_failures: AtomicU64::new(0),
            }))
        })
    }

    /// Subscribe the single pull-drain wake listener. Atomically claims any pending wake.
    pub fn subscribe(
        &self,
        listener: Arc<dyn SupervisorChangeListener>,
    ) -> Result<u64, FfiSupervisorError> {
        guard_ffi_call(|| {
            let (id, wake) = {
                let mut guard = lock_state(&self.state)?;
                if guard.active_listener.is_some() {
                    return Err(FfiSupervisorError::ListenerAlreadySubscribed);
                }
                guard.next_sub_id = guard.next_sub_id.saturating_add(1);
                let id = guard.next_sub_id;
                guard.active_listener = Some((id, listener));
                let wake = guard.claim_wake();
                (id, wake)
            };
            if let Some(pending) = wake {
                self.deliver_wake(pending)?;
            }
            Ok(id)
        })
    }

    /// Atomically remove the active listener and release its wake ownership before dropping it unlocked.
    pub fn unsubscribe(&self, subscription_id: u64) -> Result<bool, FfiSupervisorError> {
        guard_ffi_call(|| {
            let removed = {
                let mut guard = lock_state(&self.state)?;
                if guard
                    .active_listener
                    .as_ref()
                    .is_some_and(|(id, _)| *id == subscription_id)
                {
                    let prev = guard.active_listener.take();
                    if guard
                        .active_wake
                        .is_some_and(|(sub_id, _)| sub_id == subscription_id)
                    {
                        guard.active_wake = None;
                    }
                    prev
                } else {
                    None
                }
            };
            let was_present = removed.is_some();
            // Drop foreign listener completely outside the state lock.
            drop(removed);
            Ok(was_present)
        })
    }

    /// Drain queued supervisor events up to `max_bytes` (`0` uses `DEFAULT_DRAIN_BATCH_BYTES` = 64 KiB).
    ///
    /// Re-arms the wake callback once the queue empties (`!has_more`), enforcing 1 wake per cycle.
    pub fn drain_events(
        &self,
        max_bytes: u64,
    ) -> Result<FfiSupervisorEventBatch, FfiSupervisorError> {
        guard_ffi_call(|| {
            let budget = if max_bytes == 0 {
                DEFAULT_DRAIN_BATCH_BYTES
            } else {
                max_bytes
            };
            let mut guard = lock_state(&self.state)?;
            let batch = guard.supervisor.drain_events(budget);
            if !batch.has_more {
                guard.active_wake = None;
            }
            Ok(batch.into())
        })
    }

    /// Take pending declarative transport/subscription commands emitted by state transitions.
    pub fn take_commands(&self) -> Result<Vec<FfiSupervisorCommand>, FfiSupervisorError> {
        guard_ffi_call(|| {
            let mut guard = lock_state(&self.state)?;
            Ok(guard
                .supervisor
                .take_commands()
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn apply_catalog_snapshot(
        &self,
        hosts: Vec<FfiSupervisorHostInput>,
    ) -> Result<FfiSupervisorCatalogDiff, FfiSupervisorError> {
        self.mutate(|sup| {
            let inputs = hosts.into_iter().map(Into::into).collect();
            Ok(sup.apply_catalog_snapshot(inputs)?.into())
        })
    }

    pub fn upsert_host(
        &self,
        host: FfiSupervisorHostInput,
    ) -> Result<Option<FfiSupervisorHostRecord>, FfiSupervisorError> {
        self.mutate(|sup| Ok(sup.upsert_host(host.into())?.map(Into::into)))
    }

    pub fn remove_host(&self, environment_id: String) -> Result<bool, FfiSupervisorError> {
        self.mutate(|sup| Ok(sup.remove_host(&environment_id)))
    }

    pub fn set_home_host(&self, environment_id: Option<String>) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.set_home_host(environment_id);
            Ok(())
        })
    }

    pub fn focus_host(
        &self,
        environment_id: Option<String>,
        now_ms: u64,
    ) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.focus_host(environment_id, now_ms);
            Ok(())
        })
    }

    pub fn set_lifecycle_phase(
        &self,
        phase: FfiSupervisorLifecyclePhase,
        now_ms: u64,
    ) -> Result<(), FfiSupervisorError> {
        self.publish_lifecycle(
            phase,
            || true,
            |sup| sup.set_lifecycle_phase(phase.into(), now_ms),
        )
    }

    pub fn on_network_path_changed(&self, now_ms: u64) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.on_network_path_changed(now_ms);
            Ok(())
        })
    }

    pub fn on_background_quiesce(&self, now_ms: u64) -> Result<(), FfiSupervisorError> {
        self.publish_lifecycle(
            FfiSupervisorLifecyclePhase::Background,
            || true,
            |sup| sup.on_background_quiesce(now_ms),
        )
    }

    pub fn request_connect(
        &self,
        environment_id: String,
        candidates: Vec<FfiSupervisorRouteCandidate>,
        now_ms: u64,
    ) -> Result<Vec<String>, FfiSupervisorError> {
        self.mutate(|sup| {
            let core_candidates = candidates.into_iter().map(Into::into).collect();
            Ok(sup.request_connect(&environment_id, core_candidates, now_ms)?)
        })
    }

    pub fn request_disconnect(&self, environment_id: String) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.request_disconnect(&environment_id)?;
            Ok(())
        })
    }

    pub fn revoke_host(&self, environment_id: String) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.revoke_host(&environment_id)?;
            Ok(())
        })
    }

    pub fn on_socket_connected(
        &self,
        environment_id: String,
        socket_id: String,
        measured_rtt_ms: Option<u64>,
        now_ms: u64,
    ) -> Result<FfiSupervisorSocketEventDisposition, FfiSupervisorError> {
        self.mutate(|sup| {
            Ok(sup
                .on_socket_connected(&environment_id, &socket_id, measured_rtt_ms, now_ms)
                .into())
        })
    }

    pub fn on_socket_activity(
        &self,
        environment_id: String,
        socket_id: String,
        now_ms: u64,
    ) -> Result<FfiSupervisorSocketEventDisposition, FfiSupervisorError> {
        self.mutate(|sup| {
            Ok(sup
                .on_socket_activity(&environment_id, &socket_id, now_ms)
                .into())
        })
    }

    pub fn on_socket_closed(
        &self,
        environment_id: String,
        socket_id: String,
        close_code: Option<u16>,
        reason: String,
        now_ms: u64,
    ) -> Result<FfiSupervisorSocketEventDisposition, FfiSupervisorError> {
        self.mutate(|sup| {
            Ok(sup
                .on_socket_closed(&environment_id, &socket_id, close_code, reason, now_ms)
                .into())
        })
    }

    pub fn tick(&self, now_ms: u64) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.tick(now_ms);
            Ok(())
        })
    }

    pub fn host_state(
        &self,
        environment_id: String,
    ) -> Result<FfiSupervisorHostState, FfiSupervisorError> {
        self.read(|sup| sup.host_state(&environment_id).into())
    }

    pub fn connection_status(
        &self,
        environment_id: String,
    ) -> Result<FfiSupervisorConnectionStatus, FfiSupervisorError> {
        self.read(|sup| sup.connection_status(&environment_id).into())
    }

    pub fn lifecycle_phase(&self) -> Result<FfiSupervisorLifecyclePhase, FfiSupervisorError> {
        self.read(|sup| sup.lifecycle_phase().into())
    }

    pub fn stats(&self) -> Result<FfiSupervisorStats, FfiSupervisorError> {
        let failures = self.listener_failures.load(Ordering::Relaxed);
        self.read(|sup| stats_to_ffi(sup.stats(), failures))
    }

    /// Configure cross-host Hub failover timings (grace, failback cool-down, retry/probe backoffs).
    pub fn configure_hub_failover(
        &self,
        config: FfiHubFailoverConfig,
    ) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| Ok(sup.configure_hub_failover(config.into())?))
    }

    /// Set preferred Home Hub using eligible enabled, non-revoked hosts from the catalog.
    pub fn set_preferred_hub(
        &self,
        preferred_hub_id: Option<String>,
        now_ms: u64,
    ) -> Result<FfiHubFailoverState, FfiSupervisorError> {
        self.mutate(|sup| Ok(sup.set_preferred_hub(preferred_hub_id, now_ms)?.into()))
    }

    /// Explicitly configure preferred Home Hub and candidate fleet (`desktop_class`, `standby`).
    pub fn set_hub_failover_candidates(
        &self,
        preferred_hub_id: Option<String>,
        candidates: Vec<FfiHubCandidate>,
        now_ms: u64,
    ) -> Result<FfiHubFailoverState, FfiSupervisorError> {
        self.mutate(|sup| {
            let core_candidates = candidates.into_iter().map(Into::into).collect();
            Ok(sup
                .set_hub_failover_candidates(preferred_hub_id, core_candidates, now_ms)?
                .into())
        })
    }

    /// Explicitly promote an enabled, non-revoked paired host to preferred Home Hub.
    pub fn promote_standby_hub(
        &self,
        environment_id: String,
        now_ms: u64,
    ) -> Result<FfiHubFailoverState, FfiSupervisorError> {
        self.mutate(|sup| Ok(sup.promote_standby_hub(&environment_id, now_ms)?.into()))
    }

    /// Report connection health for one host directly into the Hub failover state machine.
    pub fn report_hub_health(
        &self,
        environment_id: String,
        health: FfiHubHealth,
        now_ms: u64,
    ) -> Result<FfiHubFailoverState, FfiSupervisorError> {
        self.mutate(|sup| {
            Ok(sup
                .report_hub_health(&environment_id, health.into(), now_ms)
                .into())
        })
    }

    /// Reset Hub failover failure backoffs and probe misses (e.g. when network comes back).
    pub fn reset_hub_failover_failures(
        &self,
        now_ms: u64,
    ) -> Result<FfiHubFailoverState, FfiSupervisorError> {
        self.mutate(|sup| Ok(sup.reset_hub_failover_failures(now_ms).into()))
    }

    /// Set whether Socket #2 (peer slot) is free to run a preferred-Hub failback probe.
    pub fn set_hub_failback_probe_allowed(
        &self,
        allowed: bool,
        now_ms: u64,
    ) -> Result<FfiHubFailoverState, FfiSupervisorError> {
        self.mutate(|sup| Ok(sup.set_hub_failback_probe_allowed(allowed, now_ms).into()))
    }

    /// Read current cross-host Hub failover snapshot.
    pub fn hub_failover_state(&self) -> Result<FfiHubFailoverState, FfiSupervisorError> {
        self.read(|sup| sup.hub_failover_state().into())
    }

    /// Earliest timestamp strictly after `now_ms` when Hub failover needs a `tick`, or `None`.
    pub fn hub_failover_next_deadline_ms(
        &self,
        now_ms: u64,
    ) -> Result<Option<u64>, FfiSupervisorError> {
        self.read(|sup| sup.hub_failover_next_deadline_ms(now_ms))
    }

    /// Hosts whose connection health Hub failover watches: active hub and (if failed over) preferred hub.
    pub fn hub_failover_watched_ids(&self) -> Result<Vec<String>, FfiSupervisorError> {
        self.read(ConnectionSupervisor::hub_failover_watched_ids)
    }

    /// Fold active thread/screen/bot/library interests into the exact desired active-socket target
    /// set (`MAX_ACTIVE_MOBILE_SOCKETS = 2`: Home/Standby Hub + `<= 1` ephemeral direct peer or
    /// failback probe) with deterministic idle/switch-grace/background deadlines.
    pub fn fold_machine_interest(
        &self,
        input: FfiMachineInterestInput,
        now_ms: u64,
    ) -> Result<FfiFoldedMachineInterestPlan, FfiSupervisorError> {
        self.mutate(|sup| Ok(sup.fold_machine_interest(input.into(), now_ms)?.into()))
    }

    /// Stateless per-machine interest level folding (`Focus > Visible > Summary`, hidden -> `Summary`).
    pub fn fold_interest_levels(
        &self,
        levels: Vec<FfiMachineInterestLevel>,
        hidden: bool,
    ) -> Result<FfiMachineInterestLevel, FfiSupervisorError> {
        guard_ffi_call(|| {
            let core_levels: Vec<MachineInterestLevel> =
                levels.into_iter().map(Into::into).collect();
            Ok(fold_machine_interest_levels(&core_levels, hidden).into())
        })
    }
}

/// Not called by an app today, so not exported.
impl SupervisorHandle {
    pub fn update_direct_addresses(
        &self,
        environment_id: String,
        addresses: Vec<FfiSupervisorDirectAddressHint>,
        route_preference: Option<FfiSupervisorRoutePreference>,
    ) -> Result<Option<FfiSupervisorHostRecord>, FfiSupervisorError> {
        self.mutate(|sup| {
            let hints = addresses.into_iter().map(Into::into).collect();
            let pref = route_preference.map(Into::into);
            Ok(sup
                .update_direct_addresses(&environment_id, hints, pref)?
                .map(Into::into))
        })
    }

    pub fn update_host_health(
        &self,
        environment_id: String,
        reachability: FfiSupervisorPeerReachability,
        drain_state: FfiSupervisorDrainState,
        server_version: Option<String>,
        last_seen_ms: Option<u64>,
    ) -> Result<Option<FfiSupervisorHostRecord>, FfiSupervisorError> {
        self.mutate(|sup| {
            Ok(sup
                .update_host_health(
                    &environment_id,
                    reachability.into(),
                    drain_state.into(),
                    server_version,
                    last_seen_ms,
                )?
                .map(Into::into))
        })
    }

    pub fn export_direct_hints_json(&self) -> Result<String, FfiSupervisorError> {
        guard_ffi_call(|| {
            let guard = lock_state(&self.state)?;
            Ok(guard.supervisor.export_direct_hints_json()?)
        })
    }

    pub fn import_direct_hints_json(
        &self,
        raw_json: String,
    ) -> Result<Vec<FfiSupervisorHostRecord>, FfiSupervisorError> {
        self.mutate(|sup| {
            Ok(sup
                .import_direct_hints_json(&raw_json)?
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn catalog_entries(&self) -> Result<Vec<FfiSupervisorHostRecord>, FfiSupervisorError> {
        self.read(|sup| sup.catalog_entries().into_iter().map(Into::into).collect())
    }

    pub fn set_tab_visible(&self, visible: bool) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.set_tab_visible(visible);
            Ok(())
        })
    }

    pub fn set_client_surface(
        &self,
        surface: FfiClientSurface,
        now_ms: u64,
    ) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.set_client_surface(surface.into(), now_ms);
            Ok(())
        })
    }

    pub fn set_network_connectivity(
        &self,
        connectivity: FfiSupervisorNetworkConnectivity,
        now_ms: u64,
    ) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.set_network_connectivity(connectivity.into(), now_ms);
            Ok(())
        })
    }

    pub fn subscriptions_frozen(&self) -> Result<bool, FfiSupervisorError> {
        self.read(ConnectionSupervisor::subscriptions_frozen)
    }
}
