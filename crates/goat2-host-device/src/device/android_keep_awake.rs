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
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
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
    ) -> bool {
        let result = match original {
            Original::Unset => adb.shell(serial, &["settings", "delete", ns, key]).await,
            Original::Value(v) => adb.shell(serial, &["settings", "put", ns, key, v]).await,
        };
        if let Err(err) = &result {
            tracing::warn!(%serial, %key, error = %err, "Android keep-awake restore failed; will retry");
        }
        result.is_ok()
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
    /// restored are dropped from the record; anything that failed stays pending.
    async fn restore_locked(&self, serial: &str, st: &mut SerialState) {
        let Some(mut record) = st.record.clone() else {
            return;
        };
        let adb = self.adb();
        if let Some(original) = &record.stay_on
            && Self::put_back(
                adb.as_ref(),
                serial,
                "global",
                "stay_on_while_plugged_in",
                original,
            )
            .await
        {
            record.stay_on = None;
        }
        if let Some(original) = &record.screen_off
            && Self::put_back(
                adb.as_ref(),
                serial,
                "system",
                "screen_off_timeout",
                original,
            )
            .await
        {
            record.screen_off = None;
        }
        if record.is_empty() {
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
        pub(crate) fn heal(&self) {
            self.failing.lock().unwrap().clear();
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
mod tests {
    use super::test_fake::FakeAdb;
    use super::*;

    const USB: &str = "R5CT1234ABC";
    const WIFI: &str = "192.168.1.20:41234";

    #[tokio::test]
    async fn first_viewer_saves_and_applies_and_last_release_restores_exact_value() {
        let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "2")]);
        let ka = AndroidKeepAwake::new(adb.clone());
        assert!(ka.acquire(USB).await);
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("7")
        );
        assert!(
            adb.calls()
                .iter()
                .any(|(_, c)| c == "input keyevent KEYCODE_WAKEUP")
        );
        let after_first = adb.calls().len();
        assert!(ka.acquire(USB).await, "second viewer shares the hold");
        assert_eq!(
            adb.calls().len(),
            after_first,
            "refcounted: no second save/apply"
        );
        ka.release(USB).await;
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("7")
        );
        ka.release(USB).await;
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("2")
        );
        assert_eq!(ka.holders(USB).await, 0);
        assert!(
            !adb.calls()
                .iter()
                .any(|(_, c)| c.contains("screen_off_timeout")),
            "USB devices keep their screen-off timeout"
        );
    }

    #[tokio::test]
    async fn unset_original_is_deleted_on_restore() {
        let adb = FakeAdb::with(&[]);
        let ka = AndroidKeepAwake::new(adb.clone());
        assert!(ka.acquire(USB).await);
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("7")
        );
        ka.release(USB).await;
        assert_eq!(adb.value(USB, "stay_on_while_plugged_in"), None);
        assert!(
            adb.calls()
                .iter()
                .any(|(_, c)| c == "settings delete global stay_on_while_plugged_in")
        );
    }

    #[tokio::test]
    async fn wireless_adb_also_saves_and_restores_screen_off_timeout() {
        let adb = FakeAdb::with(&[
            (WIFI, "stay_on_while_plugged_in", "0"),
            (WIFI, "screen_off_timeout", "30000"),
        ]);
        let ka = AndroidKeepAwake::new(adb.clone());
        assert!(ka.acquire(WIFI).await);
        assert_eq!(
            adb.value(WIFI, "screen_off_timeout").as_deref(),
            Some(WIRELESS_SCREEN_OFF_TIMEOUT_MS)
        );
        ka.release(WIFI).await;
        assert_eq!(
            adb.value(WIFI, "stay_on_while_plugged_in").as_deref(),
            Some("0")
        );
        assert_eq!(
            adb.value(WIFI, "screen_off_timeout").as_deref(),
            Some("30000")
        );
    }

    #[tokio::test]
    async fn forced_restore_and_shutdown_restore_ignore_remaining_holders() {
        let adb = FakeAdb::with(&[
            (USB, "stay_on_while_plugged_in", "1"),
            (WIFI, "stay_on_while_plugged_in", "3"),
        ]);
        let ka = AndroidKeepAwake::new(adb.clone());
        ka.acquire(USB).await;
        ka.acquire(USB).await;
        ka.acquire(WIFI).await;
        ka.restore_now(WIFI).await;
        assert_eq!(
            adb.value(WIFI, "stay_on_while_plugged_in").as_deref(),
            Some("3")
        );
        ka.restore_all().await;
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("1")
        );
        assert_eq!(ka.holders(USB).await, 0);
        let before = adb.calls().len();
        ka.release(USB).await;
        assert_eq!(
            adb.calls().len(),
            before,
            "release after shutdown restore is a no-op"
        );
    }

    #[tokio::test]
    async fn unrestorable_original_or_unreachable_device_is_never_mutated() {
        let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "7; reboot")]);
        let ka = AndroidKeepAwake::new(adb.clone());
        assert!(!ka.acquire(USB).await);
        assert!(
            !adb.calls()
                .iter()
                .any(|(_, c)| c.starts_with("settings put"))
        );
        ka.release(USB).await;
        assert_eq!(adb.calls().len(), 1, "only the read happened");

        let disabled = AndroidKeepAwake::new(Arc::new(DisabledAdbShell));
        assert!(!disabled.acquire(USB).await);
        disabled.release(USB).await;
    }

    /// Review P1: a new viewer must never observe GOAT's temporary value as the original while a
    /// restore is still in flight; acquire and restore are serialized per serial.
    #[tokio::test]
    async fn acquire_waits_for_an_in_flight_restore_and_saves_the_real_original() {
        let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "2")]);
        let ka = Arc::new(AndroidKeepAwake::new(adb.clone()));
        assert!(ka.acquire(USB).await);
        let (entered, release) = adb.gate("settings put global stay_on_while_plugged_in 2");
        let releasing = {
            let ka = ka.clone();
            tokio::spawn(async move { ka.release(USB).await })
        };
        entered.notified().await;
        let acquiring = {
            let ka = ka.clone();
            tokio::spawn(async move { ka.acquire(USB).await })
        };
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            adb.count("settings get global stay_on_while_plugged_in"),
            1,
            "the new acquire waited for the restore instead of reading GOAT's 7"
        );
        release.notify_one();
        releasing.await.unwrap();
        assert!(acquiring.await.unwrap());
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("7")
        );
        ka.release(USB).await;
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("2")
        );
    }

    /// Review P1: a failed restore keeps the original values pending; the next viewer reuses
    /// them (never re-reading GOAT's 7) and a later release or retry puts them back.
    #[tokio::test]
    async fn failed_restore_keeps_originals_pending_until_a_later_restore_succeeds() {
        let adb = FakeAdb::with(&[
            (WIFI, "stay_on_while_plugged_in", "2"),
            (WIFI, "screen_off_timeout", "30000"),
        ]);
        let ka = AndroidKeepAwake::new(adb.clone());
        assert!(ka.acquire(WIFI).await);
        adb.fail("settings put system screen_off_timeout 30000");
        ka.release(WIFI).await;
        assert_eq!(
            adb.value(WIFI, "stay_on_while_plugged_in").as_deref(),
            Some("2")
        );
        assert_eq!(
            adb.value(WIFI, "screen_off_timeout").as_deref(),
            Some(WIRELESS_SCREEN_OFF_TIMEOUT_MS)
        );
        assert!(ka.is_pending(WIFI));

        let reads = adb.count("settings get system screen_off_timeout");
        assert!(ka.acquire(WIFI).await);
        assert_eq!(
            adb.count("settings get system screen_off_timeout"),
            reads,
            "the pending original is reused, not re-read from the mutated device"
        );
        adb.fail("settings put system screen_off_timeout 30000");
        ka.release(WIFI).await;
        assert!(ka.is_pending(WIFI));
        adb.heal();
        ka.retry_pending().await;
        assert_eq!(
            adb.value(WIFI, "screen_off_timeout").as_deref(),
            Some("30000")
        );
        assert_eq!(
            adb.value(WIFI, "stay_on_while_plugged_in").as_deref(),
            Some("2")
        );
        assert!(!ka.is_pending(WIFI));
        assert!(!ka.has_pending());
    }

    /// Review P1: a host that dies (or times out on shutdown) mid-hold leaves a persisted record
    /// that the next host restores.
    #[tokio::test]
    async fn persisted_record_survives_a_restart_and_is_restored() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("device").join("android-keep-awake.json");
        let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "1")]);
        {
            let crashed = AndroidKeepAwake::with_store(adb.clone(), Some(store.clone()));
            assert!(crashed.acquire(USB).await);
            assert_eq!(
                adb.value(USB, "stay_on_while_plugged_in").as_deref(),
                Some("7")
            );
        }
        assert!(store.exists());
        let next = AndroidKeepAwake::with_store(adb.clone(), Some(store.clone()));
        assert!(next.has_pending());
        next.retry_pending().await;
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("1")
        );
        assert!(
            !store.exists(),
            "nothing pending: the record file is removed"
        );
        assert!(!AndroidKeepAwake::with_store(adb.clone(), Some(store)).has_pending());
    }

    /// A restore cancelled mid-flight (shutdown timeout) keeps its record for the retry.
    #[tokio::test]
    async fn cancelled_restore_stays_pending() {
        let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "3")]);
        let ka = Arc::new(AndroidKeepAwake::new(adb.clone()));
        ka.acquire(USB).await;
        let (entered, _release) = adb.gate("settings put global stay_on_while_plugged_in 3");
        let restoring = {
            let ka = ka.clone();
            tokio::spawn(async move { ka.restore_all().await })
        };
        entered.notified().await;
        restoring.abort();
        let _ = restoring.await;
        assert!(ka.is_pending(USB));
        ka.retry_pending().await;
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("3")
        );
        assert!(!ka.is_pending(USB));
    }

    /// Review round 2 P1: if the restore record cannot be committed, the phone is not changed.
    #[tokio::test]
    async fn unwritable_store_refuses_to_change_the_phone() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("device");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let adb = FakeAdb::with(&[(USB, "stay_on_while_plugged_in", "2")]);
        let ka = AndroidKeepAwake::with_store(
            adb.clone(),
            Some(blocker.join("android-keep-awake.json")),
        );
        assert!(!ka.acquire(USB).await);
        assert_eq!(
            adb.value(USB, "stay_on_while_plugged_in").as_deref(),
            Some("2")
        );
        assert!(
            !adb.calls()
                .iter()
                .any(|(_, c)| c.starts_with("settings put"))
        );
        assert!(!ka.is_pending(USB));
    }

    /// Review round 2 P1: records of different serials are committed one at a time, so the file
    /// always ends up holding every pending record (checked by reloading it).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_serials_all_land_in_the_persisted_records() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("device").join("android-keep-awake.json");
        let serials: Vec<String> = (0..24).map(|i| format!("SERIAL{i:02}")).collect();
        let table: Vec<(String, String, String)> = serials
            .iter()
            .map(|s| {
                (
                    s.clone(),
                    "stay_on_while_plugged_in".to_owned(),
                    "1".to_owned(),
                )
            })
            .collect();
        let refs: Vec<(&str, &str, &str)> = table
            .iter()
            .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()))
            .collect();
        let adb = FakeAdb::with(&refs);
        let ka = Arc::new(AndroidKeepAwake::with_store(
            adb.clone(),
            Some(store.clone()),
        ));
        let concurrent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let max_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        ka.set_store_probe_for_test({
            let concurrent = concurrent.clone();
            let max_seen = max_seen.clone();
            Arc::new(move || {
                let now = concurrent.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                max_seen.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                concurrent.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            })
        });
        let tasks: Vec<_> = serials
            .iter()
            .cloned()
            .map(|serial| {
                let ka = ka.clone();
                tokio::spawn(async move { ka.acquire(&serial).await })
            })
            .collect();
        for task in tasks {
            assert!(task.await.unwrap());
        }
        assert_eq!(
            max_seen.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one commit at a time"
        );
        let reloaded = AndroidKeepAwake::with_store(adb.clone(), Some(store.clone()));
        for serial in &serials {
            assert!(reloaded.is_pending(serial), "{serial} lost from the store");
        }
    }
}
