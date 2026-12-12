//! How a machine stayed on over its last 72 hours, as it observes itself (P15-9 `alwaysOn` classification).
//!
//! The host observes itself on a heartbeat ([HEARTBEAT_MS]), at start and at a graceful stop. A wall-clock step of
//! [OFF_GAP_MS] or more since the previous observation is an off period: the machine slept, or the host was not
//! running (a restart is measured from the last saved observation, at most one heartbeat old, so it errs towards an
//! off period). A forward clock correction of that size reads as one too: conservative, so a machine is never called
//! `always_on` by mistake; it reads `sleeps` for 72 hours instead. A step backwards is never an off period. Only the
//! latest off period decides, so nothing is ever capped away.
//!
//! A machine knows when it slept or stopped; a viewer that guessed from its own link history would count its own
//! sleep. Pure: every method takes the time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_contracts::HostAvailability;
use serde_json::{Value, json};

/// The window the class looks back over.
pub const WINDOW_MS: u64 = 72 * 60 * 60 * 1000;
/// The shortest step between two observations that is an off period.
pub const OFF_GAP_MS: u64 = 20 * 60 * 1000;
/// How often the host observes itself (and saves the log).
pub const HEARTBEAT_MS: u64 = 5 * 60 * 1000;

/// What the host keeps of its own availability (`<data dir>/fleet/availability.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwakeLog {
    /// The first observation of this log (a fresh install, or the first after an unreadable log).
    pub since_ms: u64,
    /// The latest observation.
    pub last_ms: u64,
    /// The latest off period, start and end.
    pub last_off: Option<(u64, u64)>,
}

impl AwakeLog {
    pub fn new(now_ms: u64) -> Self {
        Self {
            since_ms: now_ms,
            last_ms: now_ms,
            last_off: None,
        }
    }

    /// One observation at `now_ms`; true when it found an off period since the previous one.
    pub fn observe(&mut self, now_ms: u64) -> bool {
        let Some(step) = now_ms.checked_sub(self.last_ms) else {
            // The clock stepped back: no off period, and the next step is measured from here.
            self.last_ms = now_ms;
            return false;
        };
        self.last_ms = now_ms;
        if step >= OFF_GAP_MS {
            self.last_off = Some((now_ms - step, now_ms));
            return true;
        }
        false
    }

    /// The class at `now_ms`: `sleeps` while the latest off period ended within the window (or ends in the future,
    /// after a clock step back), else `always_on` once the log covers the window, else `learning`.
    pub fn classify(&self, now_ms: u64) -> HostAvailability {
        if let Some((_, end)) = self.last_off
            && now_ms.checked_sub(end).is_none_or(|ago| ago < WINDOW_MS)
        {
            return HostAvailability::Sleeps;
        }
        if now_ms
            .checked_sub(self.since_ms)
            .is_some_and(|covered| covered >= WINDOW_MS)
        {
            HostAvailability::AlwaysOn
        } else {
            HostAvailability::Learning
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "version": 1,
            "sinceMs": self.since_ms,
            "lastMs": self.last_ms,
            "lastOff": self.last_off.map(|(start, end)| json!([start, end])),
        })
    }

    /// The saved log; None for anything else (the host then starts a fresh one, which reads `learning`).
    pub fn from_json(value: &Value) -> Option<Self> {
        if value.get("version")?.as_u64()? != 1 {
            return None;
        }
        let last_off = match value.get("lastOff")? {
            Value::Null => None,
            Value::Array(pair) if pair.len() == 2 => {
                let (start, end) = (pair[0].as_u64()?, pair[1].as_u64()?);
                if start > end {
                    return None;
                }
                Some((start, end))
            }
            _ => return None,
        };
        Some(Self {
            since_ms: value.get("sinceMs")?.as_u64()?,
            last_ms: value.get("lastMs")?.as_u64()?,
            last_off,
        })
    }
}

/// The log's file under a host's data dir.
pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("fleet").join("availability.json")
}

/// Wall-clock milliseconds since the Unix epoch (a clock before 1970 reads 0).
pub fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// One host's log on disk, observed by its heartbeat thread.
struct Tracker {
    path: PathBuf,
    log: Mutex<AwakeLog>,
    /// Dropping it ends the heartbeat thread at once.
    stop: Mutex<Option<mpsc::Sender<()>>>,
}

impl Tracker {
    /// Loads the saved log (an unreadable one starts over, which reads `learning`) and observes `now_ms`: the step
    /// since the last saved observation is the restart gap.
    fn open(path: PathBuf, now_ms: u64) -> Self {
        let saved = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .and_then(|value| AwakeLog::from_json(&value));
        let mut log = saved.unwrap_or_else(|| AwakeLog::new(now_ms));
        log.observe(now_ms);
        save(&path, &log);
        Self {
            path,
            log: Mutex::new(log),
            stop: Mutex::new(None),
        }
    }

    fn observe(&self, now_ms: u64) {
        let snapshot = {
            let mut log = self.log.lock().unwrap_or_else(|p| p.into_inner());
            log.observe(now_ms);
            log.clone()
        };
        save(&self.path, &snapshot);
    }

    /// The class at `now_ms` as if observed then (nothing saved).
    fn class_at(&self, now_ms: u64) -> HostAvailability {
        let mut log = self.log.lock().unwrap_or_else(|p| p.into_inner()).clone();
        log.observe(now_ms);
        log.classify(now_ms)
    }
}

/// Replaces the file, never writes in place: a crash mid-write leaves the previous log. Only inside a data dir that
/// still exists: `fleet/` is made with `create_dir`, which fails when the data dir itself is gone, so a heartbeat
/// never recreates a removed one.
fn save(path: &Path, log: &AwakeLog) {
    let Some(fleet) = path.parent() else {
        return;
    };
    if !fleet.is_dir() {
        match std::fs::create_dir(fleet) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return,
        }
    }
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    let written =
        std::fs::write(&tmp, log.to_json().to_string()).and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The running hosts' logs in this process, by data dir (tests run many hosts in one process).
fn trackers() -> &'static Mutex<HashMap<PathBuf, Arc<Tracker>>> {
    static TRACKERS: OnceLock<Mutex<HashMap<PathBuf, Arc<Tracker>>>> = OnceLock::new();
    TRACKERS.get_or_init(Default::default)
}

/// A host started on `data_dir`: opens its log and observes every [HEARTBEAT_MS] on a thread of its own (it sleeps in
/// between, and a stop wakes it at once), so an idle host still notices its own sleep.
pub fn start(data_dir: &Path) {
    let mut held = trackers().lock().unwrap_or_else(|p| p.into_inner());
    if held.contains_key(data_dir) {
        return;
    }
    let tracker = Arc::new(Tracker::open(log_path(data_dir), wall_ms()));
    let (stop, stopped) = mpsc::channel::<()>();
    *tracker.stop.lock().unwrap_or_else(|p| p.into_inner()) = Some(stop);
    let beating = Arc::clone(&tracker);
    let spawned = std::thread::Builder::new()
        .name("goat2-availability".into())
        .spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                stopped.recv_timeout(Duration::from_millis(HEARTBEAT_MS))
            {
                beating.observe(wall_ms());
            }
        });
    if spawned.is_ok() {
        held.insert(data_dir.to_path_buf(), tracker);
    }
}

/// A graceful stop: the exact stop time is saved (the next start measures the real gap) and the heartbeat ends.
pub fn stop(data_dir: &Path) {
    let tracker = trackers()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(data_dir);
    if let Some(tracker) = tracker {
        tracker
            .stop
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        tracker.observe(wall_ms());
    }
}

/// The class of the host running on `data_dir`, observed now: a machine that just woke reads `sleeps` at once, not
/// only after its next heartbeat. None when it has not started.
pub fn class(data_dir: &Path) -> Option<HostAvailability> {
    let tracker = trackers()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(data_dir)
        .cloned()?;
    Some(tracker.class_at(wall_ms()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: u64 = 60 * 1000;
    const HOUR: u64 = 60 * MIN;
    const T0: u64 = 1_800_000_000_000;

    /// Heartbeats every 5 minutes from `from` up to and including `to`.
    fn beat(log: &mut AwakeLog, from: u64, to: u64) {
        let mut t = from;
        while t <= to {
            assert!(
                !log.observe(t),
                "an awake heartbeat at {t} read as an off period"
            );
            t += HEARTBEAT_MS;
        }
    }

    #[test]
    fn a_new_machine_learns_for_72_hours_then_reads_always_on() {
        let mut log = AwakeLog::new(T0);
        assert_eq!(log.classify(T0), HostAvailability::Learning);
        beat(&mut log, T0, T0 + 72 * HOUR - MIN);
        assert_eq!(
            log.classify(T0 + 72 * HOUR - MIN),
            HostAvailability::Learning
        );
        beat(
            &mut log,
            T0 + 72 * HOUR - MIN + HEARTBEAT_MS,
            T0 + 72 * HOUR + HEARTBEAT_MS,
        );
        assert_eq!(log.classify(T0 + 72 * HOUR), HostAvailability::AlwaysOn);
    }

    #[test]
    fn a_laptop_night_reads_sleeps_for_72_hours_after_it_woke() {
        let mut log = AwakeLog::new(T0);
        beat(&mut log, T0, T0 + 100 * HOUR);
        assert_eq!(log.classify(T0 + 100 * HOUR), HostAvailability::AlwaysOn);
        // Lid closed at 22:00, opened at 07:00: the first heartbeat after the wake sees a 9-hour step.
        let woke = T0 + 109 * HOUR;
        assert!(log.observe(woke));
        assert_eq!(log.last_off, Some((T0 + 100 * HOUR, woke)));
        assert_eq!(log.classify(woke), HostAvailability::Sleeps);
        beat(&mut log, woke + HEARTBEAT_MS, woke + 72 * HOUR);
        assert_eq!(
            log.classify(woke + 72 * HOUR - MIN),
            HostAvailability::Sleeps
        );
        assert_eq!(log.classify(woke + 72 * HOUR), HostAvailability::AlwaysOn);
    }

    #[test]
    fn a_short_nap_or_a_quick_restart_is_not_an_off_period() {
        let mut log = AwakeLog::new(T0);
        beat(&mut log, T0, T0 + 72 * HOUR);
        // 19 minutes after the last heartbeat (a restart for an update, a short lid close).
        assert!(!log.observe(T0 + 72 * HOUR + 19 * MIN));
        assert_eq!(
            log.classify(T0 + 72 * HOUR + 19 * MIN),
            HostAvailability::AlwaysOn
        );
        // 20 minutes is one.
        assert!(log.observe(T0 + 72 * HOUR + 39 * MIN));
        assert_eq!(
            log.classify(T0 + 72 * HOUR + 39 * MIN),
            HostAvailability::Sleeps
        );
    }

    #[test]
    fn a_clock_step_back_is_never_an_off_period_and_a_forward_one_is_counted() {
        let mut log = AwakeLog::new(T0);
        beat(&mut log, T0, T0 + 80 * HOUR);
        assert!(!log.observe(T0 + 79 * HOUR));
        assert_eq!(log.last_ms, T0 + 79 * HOUR);
        assert!(!log.observe(T0 + 79 * HOUR + HEARTBEAT_MS));
        assert_eq!(
            log.classify(T0 + 79 * HOUR + HEARTBEAT_MS),
            HostAvailability::AlwaysOn
        );
        // A forward correction of 25 minutes reads as an off period: never a false always_on.
        assert!(log.observe(T0 + 79 * HOUR + HEARTBEAT_MS + 25 * MIN));
        assert_eq!(
            log.classify(T0 + 79 * HOUR + HEARTBEAT_MS + 25 * MIN),
            HostAvailability::Sleeps
        );
    }

    #[test]
    fn times_in_the_future_never_read_always_on() {
        // An off period that ends after now (the clock stepped back after it) still reads sleeps.
        let log = AwakeLog {
            since_ms: T0,
            last_ms: T0 + 100 * HOUR,
            last_off: Some((T0 + 90 * HOUR, T0 + 100 * HOUR)),
        };
        assert_eq!(log.classify(T0 + 80 * HOUR), HostAvailability::Sleeps);
        // A log that starts after now is still learning.
        assert_eq!(
            AwakeLog::new(T0 + HOUR).classify(T0),
            HostAvailability::Learning
        );
    }

    #[test]
    fn the_saved_log_round_trips_and_anything_else_is_refused() {
        let mut log = AwakeLog::new(T0);
        log.observe(T0 + 2 * HOUR);
        assert_eq!(AwakeLog::from_json(&log.to_json()), Some(log.clone()));
        let fresh = AwakeLog::new(T0);
        assert_eq!(AwakeLog::from_json(&fresh.to_json()), Some(fresh));
        for bad in [
            json!({}),
            json!({"version": 2, "sinceMs": T0, "lastMs": T0, "lastOff": null}),
            json!({"version": 1, "sinceMs": "x", "lastMs": T0, "lastOff": null}),
            json!({"version": 1, "sinceMs": T0, "lastMs": T0}),
            json!({"version": 1, "sinceMs": T0, "lastMs": T0, "lastOff": [T0 + 1, T0]}),
            json!({"version": 1, "sinceMs": T0, "lastMs": T0, "lastOff": [T0]}),
        ] {
            assert_eq!(AwakeLog::from_json(&bad), None, "{bad}");
        }
    }
    #[test]
    fn a_host_s_log_survives_restarts_and_counts_the_gap_between_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = log_path(dir.path());
        let first = Tracker::open(path.clone(), T0);
        let mut t = T0;
        while t < T0 + WINDOW_MS {
            t += HEARTBEAT_MS;
            first.observe(t);
        }
        // A graceful stop saved the last observation; an update restart 2 minutes later keeps always_on.
        let after_update = Tracker::open(path.clone(), t + 2 * MIN);
        assert_eq!(
            after_update.log.lock().unwrap().classify(t + 2 * MIN),
            HostAvailability::AlwaysOn
        );
        // The host was off for 30 minutes: the next start reads sleeps.
        let later = t + 32 * MIN;
        let after_night = Tracker::open(path.clone(), later);
        assert_eq!(
            after_night.log.lock().unwrap().classify(later),
            HostAvailability::Sleeps
        );
    }

    #[test]
    fn an_unreadable_log_starts_over_as_learning() {
        let dir = tempfile::tempdir().unwrap();
        let path = log_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{not json").unwrap();
        let tracker = Tracker::open(path.clone(), T0);
        assert_eq!(
            tracker.log.lock().unwrap().classify(T0 + WINDOW_MS - 1),
            HostAvailability::Learning
        );
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(AwakeLog::from_json(&saved), Some(AwakeLog::new(T0)));
    }

    #[test]
    fn a_started_host_reads_its_class_until_it_stops() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(class(dir.path()), None);
        start(dir.path());
        assert_eq!(class(dir.path()), Some(HostAvailability::Learning));
        assert!(log_path(dir.path()).is_file(), "the log is saved at start");
        stop(dir.path());
        assert_eq!(class(dir.path()), None);
    }

    #[test]
    fn a_machine_that_just_woke_reads_sleeps_before_its_next_heartbeat() {
        let dir = tempfile::tempdir().unwrap();
        let tracker = Tracker::open(log_path(dir.path()), T0);
        let mut t = T0;
        while t < T0 + WINDOW_MS {
            t += HEARTBEAT_MS;
            tracker.observe(t);
        }
        assert_eq!(tracker.class_at(t + MIN), HostAvailability::AlwaysOn);
        // Nine hours of sleep: read right after the wake, before the heartbeat comes.
        assert_eq!(tracker.class_at(t + 9 * HOUR), HostAvailability::Sleeps);
    }

    #[test]
    fn a_heartbeat_never_recreates_a_removed_data_dir() {
        let parent = tempfile::tempdir().unwrap();
        let data = parent.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let tracker = Tracker::open(log_path(&data), T0);
        assert!(log_path(&data).is_file());
        std::fs::remove_dir_all(&data).unwrap();
        tracker.observe(T0 + HEARTBEAT_MS);
        assert!(!data.exists(), "the removed data dir came back");
    }
}
