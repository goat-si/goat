//! Idle auto-shutdown for Android emulators GOAT booted. A running emulator burns host CPU even when
//! nothing uses it (QEMU runs a host thread per guest core; one idle AVD measured 803%), so the idle
//! sweeper stops it with `adb emu kill` once nothing has used it for
//! [`DeviceIdleConfig::emulator_idle_timeout`](super::DeviceIdleConfig). It never touches a physical
//! device, an emulator GOAT did not boot (no `booted_by` record) or a paused one, and waits while an
//! agent session or a pending release holds the emulator, a device is booting, or any hub lease (a
//! preview stream, WebRTC peer or hub RPC) is open.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use super::operations::is_android_emulator_serial;
use super::{
    DeviceError, DevicePlatform, DeviceService, LOCAL_DEVICE_HOST_ID, ShutdownGateEntries,
};

/// How long a GOAT-booted emulator may sit unused before it is stopped.
pub(crate) const DEFAULT_EMULATOR_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Seconds before an unused GOAT-booted emulator is stopped; `0` or `off` turns it off.
pub const EMULATOR_IDLE_TIMEOUT_ENV: &str = "GOAT2_EMULATOR_IDLE_TIMEOUT_SECS";

/// Reads [`EMULATOR_IDLE_TIMEOUT_ENV`]: unset or unreadable keeps the default, `0`/`off` disables.
pub(crate) fn emulator_idle_timeout_from(raw: Option<&str>) -> Option<Duration> {
    let Some(raw) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Some(DEFAULT_EMULATOR_IDLE_TIMEOUT);
    };
    if raw.eq_ignore_ascii_case("off") {
        return None;
    }
    match raw.parse::<u64>() {
        Ok(0) => None,
        Ok(secs) => Some(Duration::from_secs(secs)),
        Err(_) => {
            tracing::warn!(
                variable = EMULATOR_IDLE_TIMEOUT_ENV,
                "unreadable emulator idle timeout; keeping the default"
            );
            Some(DEFAULT_EMULATOR_IDLE_TIMEOUT)
        }
    }
}

type KillFuture = Pin<Box<dyn Future<Output = Result<(), DeviceError>> + Send>>;
/// Stops one emulator by serial; production runs `adb -s <serial> emu kill`.
pub(crate) type EmulatorKiller = Arc<dyn Fn(String) -> KillFuture + Send + Sync>;

/// When each candidate emulator was first seen idle.
#[derive(Default)]
pub(crate) struct EmulatorIdleClock {
    idle_since: HashMap<String, Instant>,
}

impl EmulatorIdleClock {
    /// Takes every candidate `(serial, busy)` and returns the serials idle for at least `timeout`.
    /// A busy candidate restarts its clock; a serial no longer listed is forgotten.
    pub(crate) fn due(
        &mut self,
        now: Instant,
        timeout: Duration,
        candidates: &[(String, bool)],
    ) -> Vec<String> {
        self.idle_since
            .retain(|serial, _| candidates.iter().any(|(s, busy)| s == serial && !busy));
        candidates
            .iter()
            .filter(|(_, busy)| !busy)
            .filter(|(serial, _)| {
                let since = *self.idle_since.entry(serial.clone()).or_insert(now);
                now.saturating_duration_since(since) >= timeout
            })
            .map(|(serial, _)| serial.clone())
            .collect()
    }

    /// Restarts the idle clock of `serial` (it was busy or its stop failed).
    pub(crate) fn restart(&mut self, serial: &str, now: Instant) {
        self.idle_since.insert(serial.to_owned(), now);
    }

    pub(crate) fn forget(&mut self, serial: &str) {
        self.idle_since.remove(serial);
    }
}

pub(crate) struct EmulatorIdleShutdown {
    clock: StdMutex<EmulatorIdleClock>,
    killer: StdMutex<EmulatorKiller>,
}

impl Default for EmulatorIdleShutdown {
    fn default() -> Self {
        #[cfg(not(test))]
        let killer: EmulatorKiller = Arc::new(|serial| {
            Box::pin(async move { super::android_adb::kill_emulator(&serial).await })
        });
        // Tests never reach a real adb: a test that expects a stop installs its own killer.
        #[cfg(test)]
        let killer: EmulatorKiller = Arc::new(|_| {
            Box::pin(async {
                Err(DeviceError::operation_failed(
                    "shutdown",
                    "test_killer",
                    "no emulator killer installed",
                    false,
                ))
            })
        });
        Self {
            clock: StdMutex::new(EmulatorIdleClock::default()),
            killer: StdMutex::new(killer),
        }
    }
}

impl EmulatorIdleShutdown {
    fn clock(&self) -> std::sync::MutexGuard<'_, EmulatorIdleClock> {
        self.clock.lock().unwrap_or_else(|p| p.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn set_killer(&self, killer: EmulatorKiller) {
        *self.killer.lock().unwrap_or_else(|p| p.into_inner()) = killer;
    }
}

impl DeviceService {
    /// Stops GOAT-booted Android emulators that have been unused for the configured idle timeout.
    pub(crate) async fn reclaim_idle_emulators(&self) {
        self.reclaim_idle_emulators_at(Instant::now()).await;
    }

    pub(crate) async fn reclaim_idle_emulators_at(&self, now: Instant) {
        let Some(timeout) = self.idle_config.emulator_idle_timeout else {
            return;
        };
        if !self.is_enabled() {
            return;
        }
        let candidates = self.idle_emulator_candidates();
        let due = self.emulator_idle.clock().due(now, timeout, &candidates);
        for serial in due {
            self.stop_idle_emulator(&serial, now).await;
        }
    }

    fn hub_leases_active(&self) -> bool {
        self.idle
            .hub
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active_leases
            > 0
    }

    /// Emulators GOAT booted on this machine, each with whether something still uses it.
    fn idle_emulator_candidates(&self) -> Vec<(String, bool)> {
        let hub_busy = self.hub_leases_active();
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let state = &inner.state;
        let booting = state
            .booting_devices
            .as_ref()
            .is_some_and(|b| !b.is_empty());
        state
            .booted_by
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter(|rec| {
                rec.host_id == LOCAL_DEVICE_HOST_ID && is_android_emulator_serial(&rec.device_id)
            })
            .filter(|rec| {
                // A listed device must still be a running, unpaused Android emulator.
                !state.devices.iter().any(|d| {
                    d.host_id == rec.host_id
                        && d.id == rec.device_id
                        && (d.physical
                            || d.platform != DevicePlatform::Android
                            || !d.booted
                            || d.paused == Some(true))
                })
            })
            .map(|rec| {
                let held = state.sessions.iter().any(|s| {
                    s.host_id == rec.host_id
                        && (s.device_id == rec.device_id
                            || (!rec.device_name.is_empty() && s.device_id == rec.device_name))
                });
                let busy = hub_busy
                    || booting
                    || held
                    || self.agent_releaser.has_pending_for(&rec.device_id);
                (rec.device_id.clone(), busy)
            })
            .collect()
    }

    async fn stop_idle_emulator(&self, serial: &str, now: Instant) {
        let key = (LOCAL_DEVICE_HOST_ID.to_owned(), serial.to_owned());
        // Same admission rule as a close that shuts a device down: checked and claimed under the
        // lifecycle lock and the shutdown gate, so no session can open on it while it stops.
        let _gate = {
            let _lifecycle = self.lifecycle_lock.lock().await;
            let mut gate = self.shutdown_gate.lock().unwrap_or_else(|p| p.into_inner());
            if gate.contains(&key)
                || self.has_active_or_pending_session_for(serial)
                || self.hub_leases_active()
            {
                self.emulator_idle.clock().restart(serial, now);
                return;
            }
            gate.insert(key.clone());
            ShutdownGateEntries {
                gate: &self.shutdown_gate,
                keys: vec![key],
            }
        };
        self.android_keep_awake.restore_now(serial).await;
        let killer = self
            .emulator_idle
            .killer
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        match killer(serial.to_owned()).await {
            Ok(()) => {
                tracing::info!(serial, "stopped an idle Android emulator GOAT booted");
                self.emulator_idle.clock().forget(serial);
                self.mark_device_stopped(LOCAL_DEVICE_HOST_ID, serial);
                self.publish(false, |cur, _| {
                    let mut next = cur.clone();
                    if let Some(records) = next.booted_by.as_mut() {
                        records.retain(|r| {
                            !(r.host_id == LOCAL_DEVICE_HOST_ID && r.device_id == serial)
                        });
                    }
                    next
                });
            }
            Err(err) => {
                tracing::warn!(serial, error = %err.message, "idle Android emulator stop failed");
                // Try again after another full idle period.
                self.emulator_idle.clock().restart(serial, now);
            }
        }
    }
}

#[cfg(test)]
#[path = "emulator_idle_tests.rs"]
mod tests;
