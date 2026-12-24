//! Ends the sessions of devices that are gone.
//!
//! A simulator that a complete listing no longer shows running was closed or deleted outside GOAT: its sessions end at
//! once. A phone is only unplugged, often for a moment, and a restarting adb server hides a running emulator, so
//! their sessions end after [LISTINGS_WITHOUT_DEVICE] complete listings in a row without them, [ABSENCE_SPACING]
//! apart. An emulator that adb still names in any state is running, whatever the listing says: while it reboots, the
//! hub lists it as stopped. A platform that could not be listed says nothing
//! about its devices. Every session ends through [DeviceService::close_if], which releases the thread's control and its
//! issued credentials, and never powers a device off.
use super::*;

/// Complete listings in a row without a phone or emulator before its sessions end: a loose cable does not end work.
const LISTINGS_WITHOUT_DEVICE: u8 = 2;

/// How far apart two of those listings are. Several clients can refresh within one moment, which is still the same
/// absence. Shorter than the presence interval, so the next check is always far enough away.
const ABSENCE_SPACING: Duration = Duration::from_secs(PRESENCE_WATCH_INTERVAL.as_secs() / 2);

/// A device with an open session that the last complete listings did not show.
#[derive(Debug, Clone, Copy)]
pub(super) struct Absence {
    listings: u8,
    counted_at: std::time::Instant,
}

/// Which devices one [DeviceService::list] pass listed completely.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ListedCompletely {
    pub(super) simulators: bool,
    /// Emulators and physical Android phones: one adb listing.
    pub(super) android: bool,
    pub(super) iphones: bool,
}

/// Whether the session's device is a phone or tablet. One that is not listed is a virtual device only when its id
/// proves it: an emulator serial or a simulator UUID.
fn is_phone(guard: &DeviceServiceInner, session: &DeviceSession) -> bool {
    let known = guard
        .state
        .devices
        .iter()
        .chain(&guard.physical_ios_devices)
        .find(|d| is_device_of(d, session));
    known.map_or_else(
        || match session.platform {
            DevicePlatform::Android => !operations::is_android_emulator_serial(&session.device_id),
            DevicePlatform::Ios => operations::validate_simulator_uuid(&session.device_id).is_err(),
        },
        |d| d.physical,
    )
}

fn is_device_of(device: &DeviceSummary, session: &DeviceSession) -> bool {
    device.host_id == session.host_id
        && device.platform == session.platform
        && device.id.eq_ignore_ascii_case(&session.device_id)
}

/// The device is listed, and running when it is a virtual one. One that GOAT is booting counts as there.
fn is_there(guard: &DeviceServiceInner, session: &DeviceSession) -> bool {
    let state = &guard.state;
    let booting = state.booting_devices.as_deref().unwrap_or(&[]);
    booting.iter().any(|b| is_device_of(&b.device, session))
        || state
            .devices
            .iter()
            .any(|d| is_device_of(d, session) && (d.physical || d.booted))
}

fn device_key(session: &DeviceSession) -> (String, String) {
    (
        session.host_id.clone(),
        session.device_id.to_ascii_uppercase(),
    )
}

/// Whether adb names the emulator, running or not reachable right now (`offline` while it reboots).
fn adb_names(adb: &std::collections::BTreeSet<String>, serial: &str) -> bool {
    let entry = format!("{serial}:");
    adb.iter().any(|known| known.starts_with(&entry))
}

impl DeviceService {
    /// The next listing counts as far enough from the last one.
    #[cfg(test)]
    pub(super) fn age_absences_for_test(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        for absence in guard.missing_devices.values_mut() {
            absence.counted_at -= ABSENCE_SPACING;
        }
    }

    pub(super) fn local_sessions(&self) -> Vec<DeviceSession> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let sessions = guard.state.sessions.iter();
        sessions
            .filter(|s| s.host_id == LOCAL_DEVICE_HOST_ID)
            .cloned()
            .collect()
    }

    /// Ends the sessions whose device a listing shows is gone. `before` are the sessions from before that listing
    /// started: one opened meanwhile may be for a device the listing could not see yet.
    pub(super) async fn end_sessions_of_gone_devices(
        &self,
        before: &[DeviceSession],
        listed: ListedCompletely,
    ) {
        let adb = if self.misses_an_emulator(before) {
            self.presence_now().await.adb
        } else {
            Default::default()
        };
        for session in self.sessions_to_end(before, listed, &adb) {
            let input = DeviceCloseInput {
                host_id: Some(session.host_id.clone()),
                thread_id: session.thread_id.clone(),
                device_id: Some(session.device_id.clone()),
                shutdown: None,
            };
            // The device may be back, or the session opened again, while the close waited for its turn.
            let still_gone = || {
                let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                guard.state.sessions.contains(&session) && !is_there(&guard, &session)
            };
            if let Err(err) = self.close_if(input, still_gone).await {
                tracing::warn!(error = %err.message, "closing the session of a gone device failed");
            }
        }
    }

    pub(super) async fn presence_now(&self) -> DevicePresence {
        let probe = self
            .presence_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        probe().await
    }

    fn misses_an_emulator(&self, sessions: &[DeviceSession]) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        sessions.iter().any(|s| {
            s.platform == DevicePlatform::Android && !is_phone(&guard, s) && !is_there(&guard, s)
        })
    }

    fn sessions_to_end(
        &self,
        before: &[DeviceSession],
        listed: ListedCompletely,
        adb: &std::collections::BTreeSet<String>,
    ) -> Vec<DeviceSession> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut missing = std::mem::take(&mut guard.missing_devices);
        let open: std::collections::HashSet<_> =
            guard.state.sessions.iter().map(device_key).collect();
        missing.retain(|key, _| open.contains(key));
        let mut counted = std::collections::HashSet::new();
        let mut ended = Vec::new();
        for session in before {
            if !guard.state.sessions.contains(session) {
                continue;
            }
            let phone = is_phone(&guard, session);
            let complete = match (session.platform, phone) {
                // A companion phone is in no listing: connected or not is known at once.
                (DevicePlatform::Android, _) if is_companion_phone(&session.device_id) => true,
                (DevicePlatform::Android, _) => listed.android,
                (DevicePlatform::Ios, true) => listed.iphones,
                (DevicePlatform::Ios, false) => listed.simulators,
            };
            if !complete {
                continue;
            }
            let key = device_key(session);
            let running_emulator = session.platform == DevicePlatform::Android
                && !phone
                && adb_names(adb, &session.device_id);
            if is_there(&guard, session) || running_emulator {
                missing.remove(&key);
            } else if session.platform == DevicePlatform::Ios && !phone {
                ended.push(session.clone());
            } else {
                let now = std::time::Instant::now();
                let absence = missing.entry(key.clone()).or_insert(Absence {
                    listings: 0,
                    counted_at: now,
                });
                let apart = absence.listings == 0
                    || now.duration_since(absence.counted_at) >= ABSENCE_SPACING;
                if counted.insert(key) && apart {
                    absence.listings = absence.listings.saturating_add(1);
                    absence.counted_at = now;
                }
                if absence.listings >= LISTINGS_WITHOUT_DEVICE {
                    ended.push(session.clone());
                }
            }
        }
        guard.missing_devices = missing;
        ended
    }

    /// Whether a session's device needs another listing even though no phone was attached or detached: one that was
    /// missing once, or an emulator or simulator that no longer runs.
    pub(super) async fn needs_absence_listing(
        &self,
        sessions: &[DeviceSession],
        now: &DevicePresence,
    ) -> bool {
        let simulators: Vec<&str> = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !guard.missing_devices.is_empty() {
                return true;
            }
            let mut simulators = Vec::new();
            for session in sessions {
                if is_phone(&guard, session) {
                    continue;
                }
                match session.platform {
                    DevicePlatform::Ios => simulators.push(session.device_id.as_str()),
                    // An adb server that did not answer lists nothing; the listing then decides.
                    DevicePlatform::Android => {
                        if !adb_names(&now.adb, &session.device_id) {
                            return true;
                        }
                    }
                }
            }
            simulators
        };
        if simulators.is_empty() {
            return false;
        }
        let probe = self
            .simulator_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(booted) = probe().await else {
            return false;
        };
        simulators.iter().any(|id| {
            !booted
                .iter()
                .any(|running| running.eq_ignore_ascii_case(id))
        })
    }
}

/// How long `xcrun simctl` has to list the running simulators.
#[cfg(all(target_os = "macos", not(test)))]
const SIMCTL_DEADLINE: Duration = Duration::from_secs(5);

/// The simulators running now, asked only while a simulator session is open.
#[cfg_attr(test, allow(dead_code))]
pub(super) async fn booted_simulators() -> Option<std::collections::BTreeSet<String>> {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let args = ["simctl", "list", "devices", "booted", "--json"];
        let output = actions::run_direct_command("xcrun", &args, None, SIMCTL_DEADLINE)
            .await
            .ok()?;
        output
            .status
            .success()
            .then(|| parse_booted_simulators(&String::from_utf8_lossy(&output.stdout)))
            .flatten()
    }
    #[cfg(not(all(target_os = "macos", not(test))))]
    None
}

/// The `udid`s of a `simctl list devices booted --json` answer; None when it is not one.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_booted_simulators(json: &str) -> Option<std::collections::BTreeSet<String>> {
    let listed: serde_json::Value = serde_json::from_str(json).ok()?;
    let runtimes = listed.get("devices")?.as_object()?;
    let devices = runtimes.values().filter_map(serde_json::Value::as_array);
    Some(
        devices
            .flatten()
            .filter(|d| d.get("state").and_then(serde_json::Value::as_str) == Some("Booted"))
            .filter_map(|d| Some(d.get("udid")?.as_str()?.to_owned()))
            .collect(),
    )
}
