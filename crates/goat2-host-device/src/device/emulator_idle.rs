//! Idle auto-shutdown for emulators and simulators GOAT booted. A running emulator burns host CPU even when
//! nothing uses it (QEMU runs a host thread per guest core; one idle AVD measured 803%), so the idle
//! sweeper stops it once nothing has used it for
//! [`DeviceIdleConfig::emulator_idle_timeout`](super::DeviceIdleConfig). It never touches a physical
//! device, an emulator or simulator GOAT did not boot (no `booted_by` record) or a paused one, and
//! waits while an agent session or a pending release holds it, a device is booting, or any hub lease (a
//! preview stream, WebRTC peer or hub RPC) is open. While it stops one, new hub leases wait.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use super::actions::{ACTION_TIMEOUT, run_direct_command};
use super::operations::{self, is_android_emulator_serial};
use super::{
    DeviceError, DevicePlatform, DeviceService, HubStopClaimGuard, IdleTracker,
    LOCAL_DEVICE_HOST_ID, ShutdownGateEntries, android_adb,
};

/// How long a GOAT-booted emulator or simulator may sit unused before it is stopped.
pub(crate) const DEFAULT_EMULATOR_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Seconds before an unused GOAT-booted emulator or simulator is stopped; `0` or `off` turns it off.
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
/// Test stand-in for the device stop, including its platform.
pub(crate) type EmulatorKiller = Arc<dyn Fn(String, DevicePlatform) -> KillFuture + Send + Sync>;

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

#[derive(Default)]
pub(crate) struct EmulatorIdleShutdown {
    clock: StdMutex<EmulatorIdleClock>,
    /// Replaces the real stop in tests; with none set a test build refuses to stop anything.
    killer: StdMutex<Option<EmulatorKiller>>,
}

impl EmulatorIdleShutdown {
    fn clock(&self) -> std::sync::MutexGuard<'_, EmulatorIdleClock> {
        self.clock.lock().unwrap_or_else(|p| p.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn set_killer(&self, killer: EmulatorKiller) {
        *self.killer.lock().unwrap_or_else(|p| p.into_inner()) = Some(killer);
    }
}

impl IdleTracker {
    /// Claims the hub the way an idle hub stop does, so every new hub lease (preview stream,
    /// WebRTC peer, phone relay, hub RPC) waits until the claim drops. Refused while a lease is open.
    fn try_claim_drain(self: &Arc<Self>) -> Option<HubStopClaimGuard> {
        let mut state = self.hub.lock().unwrap_or_else(|p| p.into_inner());
        if state.stopping || state.active_leases > 0 {
            return None;
        }
        state.stopping = true;
        self.hub_stopping.send_replace(true);
        Some(HubStopClaimGuard {
            tracker: self.clone(),
        })
    }
}

impl DeviceService {
    /// Stops GOAT-booted emulators and simulators that have been unused for the configured idle timeout.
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

    /// Devices GOAT booted on this machine and still lists as running, unpaused
    /// emulators or simulators under the name it booted, each with whether something still uses it. A record
    /// whose serial is unlisted or now names another AVD (a reused port) is never a candidate.
    fn idle_emulator_candidates(&self) -> Vec<(String, bool)> {
        let hub_busy = self
            .idle
            .hub
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active_leases
            > 0;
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
            .filter(|rec| rec.host_id == LOCAL_DEVICE_HOST_ID)
            .filter(|rec| {
                state.devices.iter().any(|d| {
                    d.host_id == rec.host_id
                        && d.id == rec.device_id
                        && (rec.device_name.is_empty() || d.name == rec.device_name)
                        && match d.platform {
                            DevicePlatform::Android => is_android_emulator_serial(&d.id),
                            DevicePlatform::Ios => {
                                operations::validate_simulator_uuid(&d.id).is_ok()
                            }
                        }
                        && !d.physical
                        && d.booted
                        && d.paused != Some(true)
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

    fn still_idle_candidate(&self, serial: &str) -> bool {
        self.idle_emulator_candidates()
            .iter()
            .any(|(s, busy)| s == serial && !busy)
    }

    async fn stop_idle_emulator(&self, serial: &str, now: Instant) {
        let key = (LOCAL_DEVICE_HOST_ID.to_owned(), serial.to_owned());
        // Same admission rule as a close that shuts a device down: checked and claimed under the
        // lifecycle lock and the shutdown gate, so no session can open on it while it stops. The
        // hub drain claim is taken in the same critical section: no lease is open now, and a new
        // one waits until the stop is over.
        let (_gate, _drain) = {
            let _lifecycle = self.lifecycle_lock.lock().await;
            let mut gate = self.shutdown_gate.lock().unwrap_or_else(|p| p.into_inner());
            let drain = (!gate.contains(&key) && !self.has_active_or_pending_session_for(serial))
                .then(|| self.idle.try_claim_drain())
                .flatten();
            let Some(drain) = drain else {
                self.emulator_idle.clock().forget(serial);
                return;
            };
            gate.insert(key.clone());
            let entries = ShutdownGateEntries {
                gate: &self.shutdown_gate,
                keys: vec![key],
            };
            (entries, drain)
        };
        let platform = {
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner
                .state
                .devices
                .iter()
                .find(|d| d.host_id == LOCAL_DEVICE_HOST_ID && d.id == serial)
                .map(|d| d.platform)
        };
        let Some(platform) = platform else {
            self.emulator_idle.clock().forget(serial);
            return;
        };
        if platform == DevicePlatform::Android {
            // Another AVD can have taken the port since the last listing; GOAT did not boot that one.
            if !self.is_listed_emulator(serial).await {
                self.emulator_idle.clock().forget(serial);
                return;
            }
            self.android_keep_awake.restore_now(serial).await;
        }
        let origin = self.host.hub_origin().await;
        // Last check right before the stop, with no await in between: a person may have paused
        // it, or it may have exited or changed meanwhile.
        if !self.still_idle_candidate(serial) {
            self.emulator_idle.clock().forget(serial);
            return;
        }
        match self.stop_emulator(serial, platform, origin).await {
            Ok(()) => {
                tracing::info!(serial, "stopped an idle device GOAT booted");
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
                tracing::warn!(serial, error = %err.message, "idle device stop failed");
                // Try again after another full idle period.
                self.emulator_idle.clock().restart(serial, now);
            }
        }
    }

    /// Uses hub shutdown when running, otherwise the platform tool to stop the device.
    async fn stop_emulator(
        &self,
        serial: &str,
        platform: DevicePlatform,
        origin: Option<String>,
    ) -> Result<(), DeviceError> {
        let killer = self
            .emulator_idle
            .killer
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(killer) = killer {
            return killer(serial.to_owned(), platform).await;
        }
        if cfg!(test) {
            return Err(DeviceError::operation_failed(
                "shutdown",
                "test_killer",
                "no emulator killer installed",
                false,
            ));
        }
        match origin {
            Some(origin) => {
                operations::shutdown_device(
                    self.host.http(),
                    &origin,
                    LOCAL_DEVICE_HOST_ID,
                    serial,
                    platform,
                )
                .await
            }
            None => match platform {
                DevicePlatform::Android => android_adb::kill_emulator(serial).await,
                DevicePlatform::Ios => {
                    operations::validate_simulator_uuid(serial)?;
                    let output = run_direct_command(
                        "xcrun",
                        &["simctl", "shutdown", serial],
                        None,
                        ACTION_TIMEOUT,
                    )
                    .await
                    .map_err(|err| {
                        DeviceError::operation_failed("shutdown", "command_failed", err, true)
                    })?;
                    if !output.status.success() {
                        return Err(DeviceError::operation_failed(
                            "shutdown",
                            "command_failed",
                            format!(
                                "xcrun simctl shutdown failed (exit {:?}): {}",
                                output.status.code(),
                                String::from_utf8_lossy(&output.stderr).trim()
                            ),
                            true,
                        ));
                    }
                    Ok(())
                }
            },
        }
    }
}

#[cfg(test)]
#[path = "emulator_idle_tests.rs"]
mod tests;
