//! Durable 3-crash auto-resume circuit breaker and workflow-step exemption.
//!
//! Tracks `crashed_resumes` across host restarts in `<dataDir>/auto-resume-breaker.json` using
//! atomic writes. Once `crashed_resumes >= 3`, the breaker flips `auto_resume_limited_threads`
//! to `false` and emits a visible `"Auto-resume stopped"` notice. Workflow steps are exempt from
//! blanket auto-resume so workflow orchestration controls its own step retries.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};

/// Number of crashed auto-resumes across restarts that trips the circuit breaker.
pub const AUTO_RESUME_CRASH_LIMIT: u32 = 3;

/// Visible notice prefix emitted when the circuit breaker stops auto-resume.
pub const AUTO_RESUME_STOPPED_NOTICE: &str = "Auto-resume stopped";

/// Persisted breaker state filename under `<dataDir>`.
pub const BREAKER_STATE_FILE: &str = "auto-resume-breaker.json";

const STATE_VERSION: u32 = 1;

/// One auto-resumed run currently in flight; surviving in the file across an unexpected restart
/// counts as a crashed resume on startup reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InFlightAutoResume {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub started_at_ms: i64,
}

/// Durable on-disk state for [AutoResumeBreaker].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AutoResumeBreakerState {
    pub version: u32,
    pub crashed_resumes: u32,
    pub stopped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_crash_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub in_flight: BTreeMap<String, InFlightAutoResume>,
}

impl Default for AutoResumeBreakerState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            crashed_resumes: 0,
            stopped: false,
            last_crash_at_ms: None,
            last_thread_id: None,
            in_flight: BTreeMap::new(),
        }
    }
}

/// Visible notice emitted when the 3-crash breaker disables auto-resume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoResumeStoppedNotice {
    pub crashed_resumes: u32,
    pub thread_id: Option<String>,
    pub message: String,
}

/// Persistent 3-crash auto-resume circuit breaker backed by atomic JSON storage.
#[derive(Debug)]
pub struct AutoResumeBreaker {
    path: PathBuf,
    state: Mutex<AutoResumeBreakerState>,
}

impl AutoResumeBreaker {
    /// Opens (or initializes cleanly on missing/corrupt file) an isolated breaker handle under
    /// `data_dir` (primarily for restart-simulation tests).
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(BREAKER_STATE_FILE);
        let state = load_state(&path);
        Self {
            path,
            state: Mutex::new(state),
        }
    }

    /// Returns the process-shared breaker instance for `data_dir` so concurrent actors and timers
    /// serialize state mutations under one mutex and never clobber each other's updates.
    pub fn shared(data_dir: &Path) -> Arc<Self> {
        static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<AutoResumeBreaker>>>> =
            OnceLock::new();
        let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let mut map = REGISTRY
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            map.entry(key)
                .or_insert_with(|| Arc::new(Self::open(data_dir))),
        )
    }

    /// Current persisted `crashed_resumes` counter.
    pub fn crashed_resumes(&self) -> u32 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .crashed_resumes
    }

    /// True once `crashed_resumes >= AUTO_RESUME_CRASH_LIMIT` and not yet reset.
    pub fn is_stopped(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.stopped || st.crashed_resumes >= AUTO_RESUME_CRASH_LIMIT
    }

    /// Snapshot of current breaker state.
    pub fn snapshot(&self) -> AutoResumeBreakerState {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Records that `thread_id` is beginning an auto-resumed run so an unexpected crash/restart
    /// before completion is counted durably on recovery.
    pub fn mark_resume_started(
        &self,
        thread_id: &str,
        run_id: Option<&str>,
        now_ms: i64,
    ) -> std::io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.in_flight.insert(
            thread_id.to_owned(),
            InFlightAutoResume {
                thread_id: thread_id.to_owned(),
                run_id: run_id.map(str::to_owned),
                started_at_ms: now_ms,
            },
        );
        save_state(&self.path, &st)
    }

    /// Records a clean completed auto-resumed run: clears in-flight tracking and resets the crash
    /// streak so healthy operation clears prior transient crashes.
    pub fn record_resume_completed(&self, thread_id: &str) -> std::io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let removed = st.in_flight.remove(thread_id).is_some();
        let had_crashes = st.crashed_resumes > 0 || st.stopped;
        if removed || had_crashes {
            st.crashed_resumes = 0;
            st.stopped = false;
            save_state(&self.path, &st)?;
        }
        Ok(())
    }

    /// Clears in-flight tracking without counting a crash (e.g. explicit user Stop or graceful
    /// cancellation).
    pub fn clear_in_flight(&self, thread_id: &str) -> std::io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if st.in_flight.remove(thread_id).is_some() {
            save_state(&self.path, &st)?;
        }
        Ok(())
    }

    /// Records one unexpected crash during an auto-resumed run. At `crashed_resumes >= 3`, sets
    /// `stopped = true`, flips `settings.auto_resume_limited_threads = false` if provided, and
    /// returns a visible `"Auto-resume stopped"` notice.
    pub fn record_crashed_resume(
        &self,
        thread_id: &str,
        now_ms: i64,
        settings: Option<&crate::settings::SettingsStore>,
    ) -> std::io::Result<Option<AutoResumeStoppedNotice>> {
        let trip = {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.in_flight.remove(thread_id);
            st.crashed_resumes = st.crashed_resumes.saturating_add(1);
            st.last_crash_at_ms = Some(now_ms);
            st.last_thread_id = Some(thread_id.to_owned());
            let should_trip = st.crashed_resumes >= AUTO_RESUME_CRASH_LIMIT && !st.stopped;
            if st.crashed_resumes >= AUTO_RESUME_CRASH_LIMIT {
                st.stopped = true;
            }
            save_state(&self.path, &st)?;
            should_trip.then_some((st.crashed_resumes, st.last_thread_id.clone()))
        };
        Ok(trip.map(|(count, tid)| finalize_trip(count, tid, settings)))
    }

    /// Reconciles any auto-resumes left `in_flight` across an unexpected host crash/restart.
    /// Each stranded in-flight auto-resume increments `crashed_resumes`; reaching `>= 3` trips
    /// the breaker, flips `auto_resume_limited_threads = false`, and returns the visible notice.
    pub fn reconcile_after_restart(
        &self,
        now_ms: i64,
        settings: Option<&crate::settings::SettingsStore>,
    ) -> std::io::Result<Option<AutoResumeStoppedNotice>> {
        let trip = {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if self.path.exists() {
                *st = load_state(&self.path);
            }
            if st.in_flight.is_empty() {
                return Ok(None);
            }
            let stranded: Vec<InFlightAutoResume> =
                std::mem::take(&mut st.in_flight).into_values().collect();
            for item in stranded {
                st.crashed_resumes = st.crashed_resumes.saturating_add(1);
                st.last_crash_at_ms = Some(now_ms);
                st.last_thread_id = Some(item.thread_id);
            }
            let should_trip = st.crashed_resumes >= AUTO_RESUME_CRASH_LIMIT && !st.stopped;
            if st.crashed_resumes >= AUTO_RESUME_CRASH_LIMIT {
                st.stopped = true;
            }
            save_state(&self.path, &st)?;
            should_trip.then_some((st.crashed_resumes, st.last_thread_id.clone()))
        };
        Ok(trip.map(|(count, tid)| finalize_trip(count, tid, settings)))
    }

    /// Resets the breaker when the person explicitly re-enables auto-resume.
    pub fn reset_on_reenable(&self) -> std::io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if st.crashed_resumes == 0 && !st.stopped && st.in_flight.is_empty() {
            return Ok(());
        }
        st.crashed_resumes = 0;
        st.stopped = false;
        st.in_flight.clear();
        save_state(&self.path, &st)
    }

    /// Fast-path hook for run completion: returns immediately when no breaker state file exists,
    /// otherwise clears or counts a tracked in-flight auto-resume for `thread_id`.
    pub fn record_run_outcome_if_tracked(
        data_dir: &Path,
        thread_id: &str,
        completed: bool,
        crashed: bool,
        now_ms: i64,
        settings: Option<&crate::settings::SettingsStore>,
    ) -> std::io::Result<Option<AutoResumeStoppedNotice>> {
        let path = data_dir.join(BREAKER_STATE_FILE);
        if !path.exists() {
            return Ok(None);
        }
        let breaker = Self::shared(data_dir);
        let tracked = breaker
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .in_flight
            .contains_key(thread_id);
        if !tracked {
            return Ok(None);
        }
        if completed {
            breaker.record_resume_completed(thread_id)?;
            Ok(None)
        } else if crashed {
            breaker.record_crashed_resume(thread_id, now_ms, settings)
        } else {
            breaker.clear_in_flight(thread_id)?;
            Ok(None)
        }
    }
}

/// Returns `true` when a thread/run belongs to a workflow step and must be exempt from blanket
/// usage-limit auto-resume (workflow orchestration owns its own step retry policy).
pub fn is_workflow_step_exempt(has_active_workflow_work: bool, workflow_step_marker: bool) -> bool {
    has_active_workflow_work || workflow_step_marker
}

fn finalize_trip(
    crashed_resumes: u32,
    thread_id: Option<String>,
    settings: Option<&crate::settings::SettingsStore>,
) -> AutoResumeStoppedNotice {
    if let Some(store) = settings
        && let Err(err) = store.update(|s| {
            s.auto_resume_limited_threads = false;
        })
    {
        tracing::warn!(%err, "failed to persist auto_resume_limited_threads = false on breaker trip");
    }
    let scope = thread_id
        .as_deref()
        .map(|id| format!(" (last thread: {id})"))
        .unwrap_or_default();
    AutoResumeStoppedNotice {
        crashed_resumes,
        thread_id,
        message: format!(
            "{AUTO_RESUME_STOPPED_NOTICE}: disabled after {crashed_resumes} crashed resumes{scope}. Re-enable auto-resume in Settings once the failure is resolved."
        ),
    }
}

fn load_state(path: &Path) -> AutoResumeBreakerState {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return AutoResumeBreakerState::default();
        }
        Err(err) => {
            tracing::warn!(%err, "auto-resume breaker state unreadable; resetting cleanly");
            return AutoResumeBreakerState::default();
        }
    };
    match serde_json::from_slice::<AutoResumeBreakerState>(&bytes) {
        Ok(state) if state.version == STATE_VERSION => state,
        Ok(_) | Err(_) => {
            tracing::warn!("corrupt or unknown auto-resume breaker state; resetting cleanly");
            AutoResumeBreakerState::default()
        }
    }
}

fn save_state(path: &Path, state: &AutoResumeBreakerState) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?;
    crate::durable_fs::write_file_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crashed_resumes_persist_across_restarts_and_trip_at_three() {
        let dir = tempfile::tempdir().unwrap();
        let settings = crate::settings::SettingsStore::open(dir.path());
        settings
            .update(|s| s.auto_resume_limited_threads = true)
            .unwrap();
        assert!(settings.get().auto_resume_limited_threads);

        // Crash 1 before restart.
        let b1 = AutoResumeBreaker::open(dir.path());
        assert!(
            b1.record_crashed_resume("thr_a", 1_000, Some(&settings))
                .unwrap()
                .is_none()
        );
        assert_eq!(b1.crashed_resumes(), 1);
        assert!(settings.get().auto_resume_limited_threads);

        // Crash 2 via stranded in-flight resume across restart.
        b1.mark_resume_started("thr_a", Some("run_2"), 2_000)
            .unwrap();
        drop(b1);
        let b2 = AutoResumeBreaker::open(dir.path());
        assert!(
            b2.reconcile_after_restart(3_000, Some(&settings))
                .unwrap()
                .is_none()
        );
        assert_eq!(b2.crashed_resumes(), 2);
        assert!(!b2.is_stopped());
        assert!(settings.get().auto_resume_limited_threads);

        // Crash 3 across another restart flips auto_resume = false and emits visible notice.
        drop(b2);
        let b3 = AutoResumeBreaker::open(dir.path());
        let notice = b3
            .record_crashed_resume("thr_a", 4_000, Some(&settings))
            .unwrap()
            .expect("3rd crash must trip breaker");
        assert!(b3.is_stopped());
        assert_eq!(notice.crashed_resumes, 3);
        assert!(notice.message.contains(AUTO_RESUME_STOPPED_NOTICE));
        assert!(!settings.get().auto_resume_limited_threads);

        // Re-enabling resets the breaker cleanly.
        b3.reset_on_reenable().unwrap();
        assert_eq!(b3.crashed_resumes(), 0);
        assert!(!b3.is_stopped());
    }

    #[test]
    fn corrupt_breaker_file_recovers_cleanly_and_workflow_steps_are_exempt() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(BREAKER_STATE_FILE), b"{not valid json").unwrap();
        let breaker = AutoResumeBreaker::open(dir.path());
        assert_eq!(breaker.crashed_resumes(), 0);
        assert!(!breaker.is_stopped());

        assert!(is_workflow_step_exempt(true, false));
        assert!(is_workflow_step_exempt(false, true));
        assert!(!is_workflow_step_exempt(false, false));
    }
}
