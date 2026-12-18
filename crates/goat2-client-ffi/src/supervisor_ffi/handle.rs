//! Synchronous, lock-safe UniFFI [`SupervisorHandle`] with wake-once-per-cycle pull-drain.
//!
//! Locking contract:
//! - Two locks (`state`, `listener`), never held simultaneously, and NEVER held while invoking
//!   [`SupervisorChangeListener::on_changes_available`].
//! - Wake discipline: `active_wake: Option<(subscription_id, wake_cycle)>` binds each outstanding
//!   wake to the subscriber and drain cycle that owns it.
//!   - A mutation queues >= 1 event; if a subscriber exists and `active_wake` is `None`, it claims
//!     `(sub_id, next_cycle)`, releases all locks, and invokes `on_changes_available` inside
//!     `catch_unwind`.
//!   - Subsequent mutations while `active_wake.is_some()` emit zero extra wakes.
//!   - `drain_events` clears `active_wake` once `!batch.has_more`.
//!   - `unsubscribe` clears `active_wake` for that subscriber so a replacement subscriber immediately
//!     receives any pending events.
//!   - A failed or panicking callback re-arms ONLY if `active_wake == Some((sub_id, cycle))`, so
//!     reentrant drains that already advanced to a newer cycle are never duplicated.
//! - Zero panics across FFI boundary; zero `unwrap()` in production code.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::supervisor::{ConnectionSupervisor, SupervisorConfig};

use super::convert_events::stats_to_ffi;
use super::types::{
    FfiSupervisorCatalogDiff, FfiSupervisorChangeSignal, FfiSupervisorCommand, FfiSupervisorConfig,
    FfiSupervisorConnectionStatus, FfiSupervisorDirectAddressHint, FfiSupervisorDrainState,
    FfiSupervisorError, FfiSupervisorEventBatch, FfiSupervisorHostInput, FfiSupervisorHostRecord,
    FfiSupervisorHostState, FfiSupervisorLifecyclePhase, FfiSupervisorListenerError,
    FfiSupervisorNetworkConnectivity, FfiSupervisorPeerReachability, FfiSupervisorRouteCandidate,
    FfiSupervisorRoutePreference, FfiSupervisorSocketEventDisposition, FfiSupervisorStats,
    FfiSupervisorSurface,
};

/// Foreign consumer woken once per non-empty supervisor event cycle.
#[uniffi::export(with_foreign)]
pub trait SupervisorChangeListener: Send + Sync {
    /// Queued supervisor events are available; call `drain_events` until `has_more` is false.
    fn on_changes_available(
        &self,
        signal: FfiSupervisorChangeSignal,
    ) -> Result<(), FfiSupervisorListenerError>;
}

struct HandleState {
    supervisor: ConnectionSupervisor,
    next_wake_cycle: u64,
    active_wake: Option<(u64, u64)>,
}

impl HandleState {
    fn claim_wake(&mut self, subscription_id: u64) -> Option<(u64, FfiSupervisorChangeSignal)> {
        let pending = self.supervisor.pending_events();
        if pending == 0 || self.active_wake.is_some() {
            return None;
        }
        self.next_wake_cycle = self.next_wake_cycle.saturating_add(1);
        let cycle = self.next_wake_cycle;
        self.active_wake = Some((subscription_id, cycle));
        Some((
            cycle,
            FfiSupervisorChangeSignal {
                revision: self.supervisor.event_revision(),
                pending_events: pending,
            },
        ))
    }

    fn release_wake_if_matching(&mut self, subscription_id: u64, cycle: u64) {
        if self.active_wake == Some((subscription_id, cycle)) {
            self.active_wake = None;
        }
    }

    fn release_wake_for_subscriber(&mut self, subscription_id: u64) {
        if self
            .active_wake
            .is_some_and(|(sub_id, _)| sub_id == subscription_id)
        {
            self.active_wake = None;
        }
    }
}

#[derive(Default)]
struct ListenerSlot {
    next_id: u64,
    active: Option<(u64, Arc<dyn SupervisorChangeListener>)>,
}

/// Thread-safe, synchronous UniFFI handle wrapping [`ConnectionSupervisor`].
#[derive(uniffi::Object)]
pub struct SupervisorHandle {
    state: Mutex<HandleState>,
    listener: Mutex<ListenerSlot>,
    listener_failures: AtomicU64,
}

fn lock_state(
    mutex: &Mutex<HandleState>,
) -> Result<MutexGuard<'_, HandleState>, FfiSupervisorError> {
    mutex.lock().map_err(|_| FfiSupervisorError::Poisoned)
}

fn lock_listener(mutex: &Mutex<ListenerSlot>) -> MutexGuard<'_, ListenerSlot> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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
    fn read<R>(&self, f: impl FnOnce(&ConnectionSupervisor) -> R) -> Result<R, FfiSupervisorError> {
        guard_ffi_call(|| {
            let guard = lock_state(&self.state)?;
            Ok(f(&guard.supervisor))
        })
    }

    fn mutate<R>(
        &self,
        f: impl FnOnce(&mut ConnectionSupervisor) -> Result<R, FfiSupervisorError>,
    ) -> Result<R, FfiSupervisorError> {
        guard_ffi_call(|| {
            let out = {
                let mut guard = lock_state(&self.state)?;
                f(&mut guard.supervisor)?
            };
            self.maybe_deliver_wake()?;
            Ok(out)
        })
    }

    /// Snapshot the current listener, claim a wake cycle under `state`, drop all locks, and
    /// deliver the wake. Re-arms ONLY the exact `(sub_id, cycle)` if delivery fails or panics.
    fn maybe_deliver_wake(&self) -> Result<(), FfiSupervisorError> {
        let Some((sub_id, cb)) = lock_listener(&self.listener)
            .active
            .as_ref()
            .map(|(id, l)| (*id, Arc::clone(l)))
        else {
            return Ok(());
        };
        let claimed = {
            let mut guard = lock_state(&self.state)?;
            guard.claim_wake(sub_id)
        };
        let Some((cycle, signal)) = claimed else {
            return Ok(());
        };
        let ok = matches!(
            catch_unwind(AssertUnwindSafe(|| cb.on_changes_available(signal))),
            Ok(Ok(()))
        );
        // Drop `cb` outside all locks before possibly re-acquiring `state`.
        drop(cb);
        if !ok {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
            lock_state(&self.state)?.release_wake_if_matching(sub_id, cycle);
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
            state: Mutex::new(HandleState {
                supervisor: ConnectionSupervisor::with_default_config(),
                next_wake_cycle: 0,
                active_wake: None,
            }),
            listener: Mutex::new(ListenerSlot::default()),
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
                state: Mutex::new(HandleState {
                    supervisor,
                    next_wake_cycle: 0,
                    active_wake: None,
                }),
                listener: Mutex::new(ListenerSlot::default()),
                listener_failures: AtomicU64::new(0),
            }))
        })
    }

    /// Subscribe the single pull-drain wake listener. Wakes immediately if events are already queued.
    pub fn subscribe(
        &self,
        listener: Arc<dyn SupervisorChangeListener>,
    ) -> Result<u64, FfiSupervisorError> {
        guard_ffi_call(|| {
            let id = {
                let mut slot = lock_listener(&self.listener);
                if slot.active.is_some() {
                    return Err(FfiSupervisorError::ListenerAlreadySubscribed);
                }
                slot.next_id = slot.next_id.saturating_add(1);
                let id = slot.next_id;
                slot.active = Some((id, listener));
                id
            };
            self.maybe_deliver_wake()?;
            Ok(id)
        })
    }

    /// Unsubscribe the active wake listener by subscription id and release its pending wake ownership.
    pub fn unsubscribe(&self, subscription_id: u64) -> Result<bool, FfiSupervisorError> {
        guard_ffi_call(|| {
            let removed = {
                let mut slot = lock_listener(&self.listener);
                if slot
                    .active
                    .as_ref()
                    .is_some_and(|(id, _)| *id == subscription_id)
                {
                    slot.active.take()
                } else {
                    None
                }
            };
            // Drop any foreign listener outside locks, then transfer wake responsibility.
            let was_present = removed.is_some();
            drop(removed);
            if was_present {
                lock_state(&self.state)?.release_wake_for_subscriber(subscription_id);
            }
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
        self.mutate(|sup| {
            sup.set_lifecycle_phase(phase.into(), now_ms);
            Ok(())
        })
    }

    pub fn set_tab_visible(&self, visible: bool) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.set_tab_visible(visible);
            Ok(())
        })
    }

    pub fn set_client_surface(
        &self,
        surface: FfiSupervisorSurface,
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

    pub fn on_network_path_changed(&self, now_ms: u64) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.on_network_path_changed(now_ms);
            Ok(())
        })
    }

    pub fn on_background_quiesce(&self, now_ms: u64) -> Result<(), FfiSupervisorError> {
        self.mutate(|sup| {
            sup.on_background_quiesce(now_ms);
            Ok(())
        })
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

    pub fn subscriptions_frozen(&self) -> Result<bool, FfiSupervisorError> {
        self.read(ConnectionSupervisor::subscriptions_frozen)
    }

    pub fn lifecycle_phase(&self) -> Result<FfiSupervisorLifecyclePhase, FfiSupervisorError> {
        self.read(|sup| sup.lifecycle_phase().into())
    }

    pub fn stats(&self) -> Result<FfiSupervisorStats, FfiSupervisorError> {
        let failures = self.listener_failures.load(Ordering::Relaxed);
        self.read(|sup| stats_to_ffi(sup.stats(), failures))
    }
}
