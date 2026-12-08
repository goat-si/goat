//! Android keep-awake while GOAT shows a device: scrcpy's `stay_on_while_plugged_in 7`
//! (AC | USB | wireless charging), plus an unbounded `screen_off_timeout` on Wi-Fi ADB where the
//! phone may be unplugged, and a non-toggling `KEYCODE_WAKEUP`. Refcounted per serial.
//!
//! The original values are a restore record that lives until every value is back on the device:
//! a failed, timed-out or cancelled restore keeps it (and a later acquire reuses it instead of
//! reading GOAT's own `7` as the original), it is persisted so a host restart can finish the
//! job, and acquire/restore for one serial are serialized through completion. A setting whose
//! original value cannot be put back verbatim (not an integer) is never changed.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

use super::actions::run_direct_command;

pub(crate) const STAY_ON_ALL_SOURCES: &str = "7";
pub(crate) const WIRELESS_SCREEN_OFF_TIMEOUT_MS: &str = "2147483647";
#[cfg_attr(test, allow(dead_code))]
const ADB_STEP_TIMEOUT: Duration = Duration::from_secs(5);

/// `adb -s <serial> shell <args...>`, returning trimmed stdout.
#[async_trait]
pub(crate) trait AdbShell: Send + Sync {
    async fn shell(&self, serial: &str, args: &[&str]) -> Result<String, String>;
}

#[cfg_attr(test, allow(dead_code))]
pub(crate) struct RealAdbShell;

#[async_trait]
impl AdbShell for RealAdbShell {
    async fn shell(&self, serial: &str, args: &[&str]) -> Result<String, String> {
        if !super::android_adb::valid_serial(serial) {
            return Err("invalid serial".into());
        }
        let mut full = vec!["-s", serial, "shell"];
        full.extend_from_slice(args);
        let out = run_direct_command("adb", &full, None, ADB_STEP_TIMEOUT).await?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            let msg = if stderr.is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            } else {
                stderr
            };
            return Err(msg);
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
}

/// Unit-test default: every adb call fails, so no test can touch a real attached device.
#[cfg(test)]
pub(crate) struct DisabledAdbShell;

#[cfg(test)]
#[async_trait]
impl AdbShell for DisabledAdbShell {
    async fn shell(&self, _serial: &str, _args: &[&str]) -> Result<String, String> {
        Err("adb is disabled in unit tests".into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Original {
    Unset,
    Value(String),
}

impl Original {
    /// `settings get` prints `null` for an unset key. Only integers are restorable verbatim
    /// (both settings are integers); anything else means "do not touch".
    fn parse(raw: &str) -> Option<Self> {
        let value = raw.trim();
        if value.is_empty() || value == "null" {
            return Some(Self::Unset);
        }
        let parsed = Self::Value(value.to_owned());
        parsed.is_restorable().then_some(parsed)
    }
    fn is_restorable(&self) -> bool {
        match self {
            Self::Unset => true,
            Self::Value(value) => {
                let digits = value.strip_prefix('-').unwrap_or(value);
                !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
            }
        }
    }
}

/// Values GOAT still has to put back on one device (`None` = nothing pending for that key).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreRecord {
    stay_on: Option<Original>,
    screen_off: Option<Original>,
}

impl RestoreRecord {
    fn is_empty(&self) -> bool {
        self.stay_on.is_none() && self.screen_off.is_none()
    }
    fn is_restorable(&self) -> bool {
        self.stay_on
            .iter()
            .chain(&self.screen_off)
            .all(Original::is_restorable)
    }
}

#[derive(Default)]
struct SerialState {
    refs: usize,
    record: Option<RestoreRecord>,
}

pub(crate) fn is_wireless_serial(serial: &str) -> bool {
    serial.contains(':') || serial.contains("_adb-tls-connect")
}

fn is_ephemeral_emulator_serial(serial: &str) -> bool {
    serial.starts_with("emulator-")
}

fn is_gone_emulator_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("not found")
        || lower.contains("offline")
        || lower.contains("closed")
        || lower.contains("no emulators found")
        || lower.contains("no devices")
        || lower.contains("disconnected")
        || lower.contains("no such file or directory")
        || lower.contains("cannot find the file")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PutBackOutcome {
    Restored,
    Retry,
    DropStaleEmulator,
}

pub(crate) struct AndroidKeepAwake {
    adb: StdMutex<Arc<dyn AdbShell>>,
    /// Per-serial state; each serial's async lock is held through acquire and restore.
    serials: StdMutex<HashMap<String, Arc<AsyncMutex<SerialState>>>>,
    /// Mirror of every pending restore record, written to `store` on each change.
    records: StdMutex<HashMap<String, RestoreRecord>>,
    store: Option<PathBuf>,
    #[cfg(test)]
    store_probe: StdMutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl AndroidKeepAwake {
    #[cfg(test)]
    pub(crate) fn new(adb: Arc<dyn AdbShell>) -> Self {
        Self::with_store(adb, None)
    }

    /// `store` keeps pending restore records across host restarts; records found there are
    /// restored by `retry_pending` (or reused by the next acquire of that serial).
    pub(crate) fn with_store(adb: Arc<dyn AdbShell>, store: Option<PathBuf>) -> Self {
        let mut serials = HashMap::new();
        let mut records = HashMap::new();
        if let Some(path) = &store
            && let Ok(bytes) = std::fs::read(path)
        {
            match serde_json::from_slice::<HashMap<String, RestoreRecord>>(&bytes) {
                Ok(saved) => {
                    for (serial, record) in saved {
                        if record.is_empty()
                            || !record.is_restorable()
                            || !super::android_adb::valid_serial(&serial)
                        {
                            continue;
                        }
                        serials.insert(
                            serial.clone(),
                            Arc::new(AsyncMutex::new(SerialState {
                                refs: 0,
                                record: Some(record.clone()),
                            })),
                        );
                        records.insert(serial, record);
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "ignoring unreadable Android keep-awake records")
                }
            }
        }
        Self {
            adb: StdMutex::new(adb),
            serials: StdMutex::new(serials),
            records: StdMutex::new(records),
            store,
            #[cfg(test)]
            store_probe: StdMutex::new(None),
        }
    }

    /// Test hook run inside each store-file commit.
    #[cfg(test)]
    pub(crate) fn set_store_probe_for_test(&self, probe: Arc<dyn Fn() + Send + Sync>) {
        *self.store_probe.lock().unwrap() = Some(probe);
    }

    #[cfg(test)]
    pub(crate) fn set_adb_for_test(&self, adb: Arc<dyn AdbShell>) {
        *self.adb.lock().unwrap_or_else(|p| p.into_inner()) = adb;
    }

    fn adb(&self) -> Arc<dyn AdbShell> {
        self.adb.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn slot(&self, serial: &str) -> Arc<AsyncMutex<SerialState>> {
        self.serials
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(serial.to_owned())
            .or_default()
            .clone()
    }

    /// Record (or clear) the pending restore for `serial` and commit all records to the store.
    /// Commits are serialized under the records lock (snapshot, temp write, fsync, rename), so
    /// concurrent serials can never write out of order or share a half-written temp file. On a
    /// failed commit the in-memory record is rolled back and the error returned.
    fn set_record(&self, serial: &str, record: Option<&RestoreRecord>) -> std::io::Result<()> {
        let mut records = self.records.lock().unwrap_or_else(|p| p.into_inner());
        let previous = records.get(serial).cloned();
        match record {
            Some(record) if !record.is_empty() => {
                records.insert(serial.to_owned(), record.clone());
            }
            _ => {
                records.remove(serial);
            }
        }
        let Some(path) = &self.store else {
            return Ok(());
        };
        let commit = |snapshot: &HashMap<String, RestoreRecord>| -> std::io::Result<()> {
            #[cfg(test)]
            {
                let probe = self.store_probe.lock().unwrap().clone();
                if let Some(probe) = probe {
                    probe();
                }
            }
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            if snapshot.is_empty() {
                return match std::fs::remove_file(path) {
                    Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
                    _ => Ok(()),
                };
            }
            let tmp = path.with_extension("json.tmp");
            {
                use std::io::Write;
                let mut file = std::fs::File::create(&tmp)?;
                file.write_all(&serde_json::to_vec(snapshot).map_err(std::io::Error::other)?)?;
                file.sync_all()?;
            }
            std::fs::rename(&tmp, path)
        };
        let result = commit(&records);
        if let Err(err) = &result {
            tracing::warn!(error = %err, "could not persist Android keep-awake restore records");
            match previous {
                Some(previous) => {
                    records.insert(serial.to_owned(), previous);
                }
                None => {
                    records.remove(serial);
                }
            }
        }
        result
    }

    async fn read(adb: &dyn AdbShell, serial: &str, ns: &str, key: &str) -> Option<Original> {
        Original::parse(
            &adb.shell(serial, &["settings", "get", ns, key])
                .await
                .ok()?,
        )
    }

    async fn put_back(
        adb: &dyn AdbShell,
        serial: &str,
        ns: &str,
        key: &str,
        original: &Original,
    ) -> PutBackOutcome {
        let result = match original {
            Original::Unset => adb.shell(serial, &["settings", "delete", ns, key]).await,
            Original::Value(v) => adb.shell(serial, &["settings", "put", ns, key, v]).await,
        };
        match result {
            Ok(_) => PutBackOutcome::Restored,
            Err(err) if is_ephemeral_emulator_serial(serial) && is_gone_emulator_error(&err) => {
                tracing::info!(
                    %serial,
                    %key,
                    error = %err,
                    "dropping stale Android keep-awake record for gone emulator"
                );
                PutBackOutcome::DropStaleEmulator
            }
            Err(err) => {
                tracing::warn!(%serial, %key, error = %err, "Android keep-awake restore failed; will retry");
                PutBackOutcome::Retry
            }
        }
    }

    /// Hold keep-awake for one viewer of `serial`; the first holder saves and applies.
    /// Returns whether keep-awake is applied for the serial.
    pub(crate) async fn acquire(&self, serial: &str) -> bool {
        let slot = self.slot(serial);
        let mut st = slot.lock().await;
        st.refs += 1;
        if st.refs > 1 {
            return st.record.is_some();
        }
        let adb = self.adb();
        let wireless = is_wireless_serial(serial);
        // A pending record (failed restore, host restart) already holds the true originals; a
        // key without a pending value was restored, so its current value is the original.
        let mut record = st.record.clone().unwrap_or_default();
        if record.stay_on.is_none() {
            record.stay_on =
                Self::read(adb.as_ref(), serial, "global", "stay_on_while_plugged_in").await;
        }
        if wireless && record.screen_off.is_none() {
            record.screen_off =
                Self::read(adb.as_ref(), serial, "system", "screen_off_timeout").await;
        }
        if record.is_empty() {
            return false;
        }
        // Committed before the writes (a write that times out may still land); a record that
        // cannot be committed means the phone is not touched at all.
        if self.set_record(serial, Some(&record)).is_err() {
            return false;
        }
        st.record = Some(record.clone());
        if record.stay_on.is_some() {
            let _ = adb
                .shell(
                    serial,
                    &[
                        "settings",
                        "put",
                        "global",
                        "stay_on_while_plugged_in",
                        STAY_ON_ALL_SOURCES,
                    ],
                )
                .await;
        }
        if record.screen_off.is_some() {
            let _ = adb
                .shell(
                    serial,
                    &[
                        "settings",
                        "put",
                        "system",
                        "screen_off_timeout",
                        WIRELESS_SCREEN_OFF_TIMEOUT_MS,
                    ],
                )
                .await;
        }
        // KEYCODE_WAKEUP is a no-op on an awake screen (unlike POWER, it never toggles).
        let _ = adb
            .shell(serial, &["input", "keyevent", "KEYCODE_WAKEUP"])
            .await;
        true
    }

    /// Put back whatever is pending for this serial (caller holds its lock). Values that were
    /// restored are dropped from the record; anything that failed stays pending, except stale
    /// records for ephemeral emulators that are already gone/offline.
    async fn restore_locked(&self, serial: &str, st: &mut SerialState) {
        let Some(mut record) = st.record.clone() else {
            return;
        };
        let adb = self.adb();
        let mut drop_stale_emulator = false;
        if let Some(original) = &record.stay_on {
            match Self::put_back(
                adb.as_ref(),
                serial,
                "global",
                "stay_on_while_plugged_in",
                original,
            )
            .await
            {
                PutBackOutcome::Restored => record.stay_on = None,
                PutBackOutcome::DropStaleEmulator => drop_stale_emulator = true,
                PutBackOutcome::Retry => {}
            }
        }
        if !drop_stale_emulator && let Some(original) = &record.screen_off {
            match Self::put_back(
                adb.as_ref(),
                serial,
                "system",
                "screen_off_timeout",
                original,
            )
            .await
            {
                PutBackOutcome::Restored => record.screen_off = None,
                PutBackOutcome::DropStaleEmulator => drop_stale_emulator = true,
                PutBackOutcome::Retry => {}
            }
        }
        if drop_stale_emulator || record.is_empty() {
            // If clearing the stored record fails, keep it pending so a retry clears it later
            // (re-putting an original value is harmless).
            if self.set_record(serial, None).is_ok() {
                st.record = None;
            }
        } else {
            let _ = self.set_record(serial, Some(&record));
            st.record = Some(record);
        }
    }

    /// Drop one hold; the last one restores the original settings.
    pub(crate) async fn release(&self, serial: &str) {
        let slot = self.slot(serial);
        let mut st = slot.lock().await;
        if st.refs == 0 {
            return;
        }
        st.refs -= 1;
        if st.refs == 0 {
            self.restore_locked(serial, &mut st).await;
        }
    }

    /// Restore now regardless of holders (the transport is about to go away).
    pub(crate) async fn restore_now(&self, serial: &str) {
        let slot = self.slot(serial);
        let mut st = slot.lock().await;
        st.refs = 0;
        self.restore_locked(serial, &mut st).await;
    }

    /// Restore every device (service shutdown).
    pub(crate) async fn restore_all(&self) {
        let serials: Vec<String> = self
            .serials
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .keys()
            .cloned()
            .collect();
        for serial in serials {
            self.restore_now(&serial).await;
        }
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self
            .records
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_empty()
    }

    /// Retry restores left pending by an earlier failure or a host restart, for serials no
    /// viewer currently holds. Cheap when nothing is pending.
    pub(crate) async fn retry_pending(&self) {
        let pending: Vec<String> = self
            .records
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .keys()
            .cloned()
            .collect();
        for serial in pending {
            let slot = self.slot(&serial);
            let mut st = slot.lock().await;
            if st.refs == 0 {
                self.restore_locked(&serial, &mut st).await;
            }
        }
    }

    #[cfg(test)]
    pub(crate) async fn holders(&self, serial: &str) -> usize {
        self.slot(serial).lock().await.refs
    }

    #[cfg(test)]
    pub(crate) fn is_pending(&self, serial: &str) -> bool {
        self.records.lock().unwrap().contains_key(serial)
    }
}

#[cfg(test)]
pub(crate) mod test_fake {
    use super::*;

    /// Records every `adb shell` call and serves `settings get` from an in-memory table.
    /// A gated command: the joined args, then the `entered` and `release` signals.
    type Gate = (String, Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

    #[derive(Default)]
    pub(crate) struct FakeAdb {
        pub(crate) calls: StdMutex<Vec<(String, String)>>,
        pub(crate) settings: StdMutex<HashMap<(String, String), String>>,
        /// Commands (joined args) that fail until healed.
        pub(crate) failing: StdMutex<std::collections::HashSet<String>>,
        /// Per-serial errors returned for any command while set (simulates gone/offline device).
        pub(crate) serial_errors: StdMutex<HashMap<String, String>>,
        /// One command that blocks: signals `entered`, then waits for `release`.
        pub(crate) gate: StdMutex<Option<Gate>>,
    }

    impl FakeAdb {
        pub(crate) fn with(settings: &[(&str, &str, &str)]) -> Arc<Self> {
            let fake = Self::default();
            {
                let mut table = fake.settings.lock().unwrap();
                for (serial, key, value) in settings {
                    table.insert(((*serial).into(), (*key).into()), (*value).into());
                }
            }
            Arc::new(fake)
        }
        pub(crate) fn calls(&self) -> Vec<(String, String)> {
            self.calls.lock().unwrap().clone()
        }
        pub(crate) fn value(&self, serial: &str, key: &str) -> Option<String> {
            self.settings
                .lock()
                .unwrap()
                .get(&(serial.to_owned(), key.to_owned()))
                .cloned()
        }
        pub(crate) fn fail(&self, command: &str) {
            self.failing.lock().unwrap().insert(command.to_owned());
        }
        pub(crate) fn fail_serial(&self, serial: &str, error: &str) {
            self.serial_errors
                .lock()
                .unwrap()
                .insert(serial.to_owned(), error.to_owned());
        }
        pub(crate) fn heal_serial(&self, serial: &str) {
            self.serial_errors.lock().unwrap().remove(serial);
        }
        pub(crate) fn heal(&self) {
            self.failing.lock().unwrap().clear();
            self.serial_errors.lock().unwrap().clear();
        }
        pub(crate) fn gate(
            &self,
            command: &str,
        ) -> (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>) {
            let entered = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            *self.gate.lock().unwrap() =
                Some((command.to_owned(), entered.clone(), release.clone()));
            (entered, release)
        }
        pub(crate) fn count(&self, command: &str) -> usize {
            self.calls().iter().filter(|(_, c)| c == command).count()
        }
    }

    #[async_trait]
    impl AdbShell for FakeAdb {
        async fn shell(&self, serial: &str, args: &[&str]) -> Result<String, String> {
            let joined = args.join(" ");
            self.calls
                .lock()
                .unwrap()
                .push((serial.to_owned(), joined.clone()));
            let gate = {
                let mut slot = self.gate.lock().unwrap();
                if slot.as_ref().is_some_and(|(cmd, _, _)| *cmd == joined) {
                    slot.take()
                } else {
                    None
                }
            };
            if let Some((_, entered, release)) = gate {
                entered.notify_one();
                release.notified().await;
            }
            if let Some(err) = self.serial_errors.lock().unwrap().get(serial).cloned() {
                return Err(err);
            }
            if self.failing.lock().unwrap().contains(&joined) {
                return Err(format!("adb: {joined} failed"));
            }
            let mut table = self.settings.lock().unwrap();
            match args {
                ["settings", "get", _, key] => Ok(table
                    .get(&(serial.to_owned(), (*key).to_owned()))
                    .cloned()
                    .unwrap_or_else(|| "null".into())),
                ["settings", "put", _, key, value] => {
                    table.insert((serial.to_owned(), (*key).to_owned()), (*value).to_owned());
                    Ok(String::new())
                }
                ["settings", "delete", _, key] => {
                    table.remove(&(serial.to_owned(), (*key).to_owned()));
                    Ok(String::new())
                }
                ["input", "keyevent", _] => Ok(String::new()),
                other => Err(format!("unexpected adb shell {other:?}")),
            }
        }
    }
}

#[cfg(test)]
#[path = "android_keep_awake_tests.rs"]
mod tests;
