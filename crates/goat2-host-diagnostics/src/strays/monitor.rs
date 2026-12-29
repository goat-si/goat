//! Scans for strays and stops them, checking each process again right before every signal.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::json;

use super::classify::{
    classify_candidate_in_table, collect_ancestors, collect_descendants, index_by_pid,
    normalize_path_str,
};
use super::{
    ProcessInspector, StrayCleanupEntry, StrayCleanupOutcome, StrayCleanupResult, StrayProcess,
    StrayReason, StrayScanReport, SystemProcessInspector, orphaned_server_in_table, stray_reason,
};
use crate::diagnostics::host_log::{HostLogLevel, HostLogWriter};
use crate::util::now_rfc3339;

const DEFAULT_TERM_GRACE: Duration = Duration::from_secs(3);

const DEFAULT_TERM_POLL: Duration = Duration::from_millis(100);

type ClockFn = Arc<dyn Fn() -> i64 + Send + Sync>;

struct Inner {
    data_dir: PathBuf,
    self_pid: u32,
    inspector: Arc<dyn ProcessInspector>,
    term_grace: Duration,
    poll_interval: Duration,
    now_ms: ClockFn,
    temp_roots_override: Option<Vec<PathBuf>>,
    op_lock: Mutex<()>,
    latest: Mutex<Option<StrayScanReport>>,
}

/// Scans for and safely terminates orphaned stray host processes.
#[derive(Clone)]
pub struct StrayProcessMonitor {
    inner: Arc<Inner>,
}

impl StrayProcessMonitor {
    /// Create a monitor using the default OS process inspector.
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_inspector(
            data_dir,
            Arc::new(SystemProcessInspector),
            std::process::id(),
            DEFAULT_TERM_GRACE,
            DEFAULT_TERM_POLL,
        )
    }

    /// Create a monitor with a custom [`ProcessInspector`], self PID, and termination grace period.
    pub fn with_inspector(
        data_dir: PathBuf,
        inspector: Arc<dyn ProcessInspector>,
        self_pid: u32,
        term_grace: Duration,
        poll_interval: Duration,
    ) -> Self {
        Self::with_inspector_and_clock(
            data_dir,
            inspector,
            self_pid,
            term_grace,
            poll_interval,
            Arc::new(|| Utc::now().timestamp_millis()),
            None,
        )
    }

    /// Create a monitor with injectable inspector, clock, and optional temporary-root overrides.
    pub fn with_inspector_and_clock(
        data_dir: PathBuf,
        inspector: Arc<dyn ProcessInspector>,
        self_pid: u32,
        term_grace: Duration,
        poll_interval: Duration,
        now_ms: ClockFn,
        temp_roots_override: Option<Vec<PathBuf>>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                data_dir,
                self_pid,
                inspector,
                term_grace,
                poll_interval,
                now_ms,
                temp_roots_override,
                op_lock: Mutex::new(()),
                latest: Mutex::new(None),
            }),
        }
    }

    /// Return the most recent cached scan report, if any.
    pub fn latest(&self) -> Option<StrayScanReport> {
        self.inner
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Perform a fresh scan and update the cached report.
    pub fn scan(&self) -> StrayScanReport {
        let _guard = self.inner.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.scan_locked()
    }

    fn scan_locked(&self) -> StrayScanReport {
        let scanned_at = now_rfc3339();
        let self_pid = self.inner.self_pid;

        if !self.inner.inspector.supported() {
            return self.publish(StrayScanReport {
                scanned_at,
                supported: false,
                self_pid,
                strays: Vec::new(),
                error: None,
            });
        }

        let Some(self_uid) = self.inner.inspector.self_uid() else {
            return self.publish(StrayScanReport {
                scanned_at,
                supported: false,
                self_pid,
                strays: Vec::new(),
                error: Some("current user id is unavailable".to_owned()),
            });
        };

        let rows = match self.inner.inspector.list_processes() {
            Ok(rows) => rows,
            Err(err) => {
                return self.publish(StrayScanReport {
                    scanned_at,
                    supported: true,
                    self_pid,
                    strays: Vec::new(),
                    error: Some(err),
                });
            }
        };

        let temp_roots = self.temp_roots();
        let now_ms = (self.inner.now_ms)();
        let by_pid = index_by_pid(&rows);
        let self_ancestors = collect_ancestors(self_pid, &by_pid);
        let self_descendants = collect_descendants(self_pid, &rows);
        let mut strays = Vec::new();

        for row in &rows {
            let Some(base_dir) = classify_candidate_in_table(
                row,
                &by_pid,
                &self_ancestors,
                &self_descendants,
                self_pid,
                self_uid,
                self.inner.data_dir.as_path(),
            ) else {
                continue;
            };
            let age_ms = now_ms.saturating_sub(row.started_at_ms).max(0) as u64;
            let Some(reason) = reason_of(&base_dir, &temp_roots, age_ms) else {
                continue;
            };
            strays.push(StrayProcess {
                pid: row.pid,
                ppid: row.ppid,
                uid: row.uid,
                started_at: format_epoch_ms(row.started_at_ms),
                started_at_ms: row.started_at_ms,
                base_dir,
                age_ms,
                reason,
            });
        }

        strays.sort_by(|a, b| {
            a.started_at_ms
                .cmp(&b.started_at_ms)
                .then(a.pid.cmp(&b.pid))
        });

        self.publish(StrayScanReport {
            scanned_at,
            supported: true,
            self_pid,
            strays,
            error: None,
        })
    }

    /// Keeps `report` as the latest and answers it.
    fn publish(&self, report: StrayScanReport) -> StrayScanReport {
        *self.inner.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
        report
    }

    fn temp_roots(&self) -> Vec<PathBuf> {
        let raw_roots: Vec<PathBuf> = if let Some(ref custom) = self.inner.temp_roots_override {
            custom.clone()
        } else {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut roots = vec![std::env::temp_dir()];
            #[cfg(unix)]
            {
                roots.push(PathBuf::from("/tmp"));
                roots.push(PathBuf::from("/private/tmp"));
            }
            roots
        };

        let mut canonical = Vec::new();
        for root in raw_roots {
            let resolved = fs::canonicalize(&root).unwrap_or(root);
            if !canonical.contains(&resolved) {
                canonical.push(resolved);
            }
        }
        canonical
    }

    /// Clean up detected stray processes, or preview cleanup without signaling when `dry_run` is true.
    pub fn cleanup(&self, dry_run: bool, host_log: Option<&HostLogWriter>) -> StrayCleanupResult {
        let _guard = self.inner.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        let report = self.scan_locked();
        let cleaned_at = now_rfc3339();
        let nothing_done = |cleaned_at| StrayCleanupResult {
            cleaned_at,
            dry_run,
            attempted: 0,
            stopped: 0,
            skipped: 0,
            failed: 0,
            entries: Vec::new(),
        };

        if !report.supported || report.error.is_some() {
            return nothing_done(cleaned_at);
        }

        let Some(self_uid) = self.inner.inspector.self_uid() else {
            return nothing_done(cleaned_at);
        };

        let mut entries = Vec::with_capacity(report.strays.len());
        let mut stopped = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;

        for stray in &report.strays {
            let entry = if dry_run {
                StrayCleanupEntry {
                    pid: stray.pid,
                    base_dir: stray.base_dir.clone(),
                    reason: stray.reason,
                    outcome: StrayCleanupOutcome::DryRun,
                    message: Some("dry_run: would stop stray process".to_owned()),
                }
            } else {
                self.stop_verified_stray(stray, self_uid)
            };

            match entry.outcome {
                StrayCleanupOutcome::StoppedTerm | StrayCleanupOutcome::StoppedKill => stopped += 1,
                StrayCleanupOutcome::AlreadyExited
                | StrayCleanupOutcome::DryRun
                | StrayCleanupOutcome::SkippedIdentityChanged
                | StrayCleanupOutcome::SkippedProtected => skipped += 1,
                StrayCleanupOutcome::Failed => failed += 1,
            }

            if let Some(log) = host_log {
                let level = match entry.outcome {
                    StrayCleanupOutcome::Failed => HostLogLevel::Warn,
                    _ => HostLogLevel::Info,
                };
                log.record(
                    level,
                    "diagnostics.strays",
                    format!(
                        "stray process cleanup pid={} outcome={}",
                        entry.pid,
                        entry.outcome.as_str()
                    ),
                    Some(json!({
                        "pid": entry.pid,
                        "baseDir": entry.base_dir,
                        "reason": entry.reason.as_str(),
                        "outcome": entry.outcome.as_str(),
                        "dryRun": dry_run,
                    })),
                );
            }

            entries.push(entry);
        }

        if !dry_run && !report.strays.is_empty() {
            let _ = self.scan_locked();
        }

        StrayCleanupResult {
            cleaned_at,
            dry_run,
            attempted: entries.len(),
            stopped,
            skipped,
            failed,
            entries,
        }
    }

    fn verify_live_candidate(&self, stray: &StrayProcess, self_uid: u32) -> CandidateCheck {
        let rows = match self.inner.inspector.list_processes() {
            Ok(rows) => rows,
            Err(err) => return CandidateCheck::Error(err),
        };
        let Some(row) = rows.iter().find(|r| r.pid == stray.pid) else {
            return CandidateCheck::Exited;
        };
        if row.started_at_ms != stray.started_at_ms {
            return CandidateCheck::IdentityChanged;
        }
        let Some(base_dir) = orphaned_server_in_table(
            row,
            &rows,
            self.inner.self_pid,
            self_uid,
            self.inner.data_dir.as_path(),
        ) else {
            return CandidateCheck::Protected;
        };
        if normalize_path_str(&base_dir) != normalize_path_str(&stray.base_dir) {
            return CandidateCheck::IdentityChanged;
        }
        let age_ms = (self.inner.now_ms)()
            .saturating_sub(row.started_at_ms)
            .max(0) as u64;
        if reason_of(&base_dir, &self.temp_roots(), age_ms).is_none() {
            return CandidateCheck::Protected;
        }
        CandidateCheck::Verified
    }

    fn stop_verified_stray(&self, stray: &StrayProcess, self_uid: u32) -> StrayCleanupEntry {
        let make_entry =
            |outcome: StrayCleanupOutcome, message: Option<String>| StrayCleanupEntry {
                pid: stray.pid,
                base_dir: stray.base_dir.clone(),
                reason: stray.reason,
                outcome,
                message,
            };

        match self.verify_live_candidate(stray, self_uid) {
            CandidateCheck::Verified => {}
            CandidateCheck::Exited => {
                return make_entry(StrayCleanupOutcome::AlreadyExited, None);
            }
            CandidateCheck::IdentityChanged => {
                return make_entry(
                    StrayCleanupOutcome::SkippedIdentityChanged,
                    Some("process identity changed before SIGTERM".to_owned()),
                );
            }
            CandidateCheck::Protected => {
                return make_entry(
                    StrayCleanupOutcome::SkippedProtected,
                    Some("process no longer qualifies as an unprotected stray".to_owned()),
                );
            }
            CandidateCheck::Error(err) => {
                return make_entry(StrayCleanupOutcome::Failed, Some(err));
            }
        }

        if let Err(err) = self.inner.inspector.send_term(stray.pid) {
            if !self.inner.inspector.is_alive(stray.pid) {
                return make_entry(StrayCleanupOutcome::AlreadyExited, None);
            }
            return make_entry(StrayCleanupOutcome::Failed, Some(err));
        }

        let deadline = Instant::now() + self.inner.term_grace;
        let poll = self.inner.poll_interval.max(Duration::from_millis(5));
        loop {
            if !self.inner.inspector.is_alive(stray.pid) {
                return make_entry(StrayCleanupOutcome::StoppedTerm, None);
            }
            match self.verify_live_candidate(stray, self_uid) {
                CandidateCheck::Exited | CandidateCheck::IdentityChanged => {
                    return make_entry(StrayCleanupOutcome::StoppedTerm, None);
                }
                CandidateCheck::Protected => {
                    return make_entry(
                        StrayCleanupOutcome::SkippedProtected,
                        Some("process became protected during SIGTERM grace period".to_owned()),
                    );
                }
                CandidateCheck::Error(_) | CandidateCheck::Verified => {}
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            std::thread::sleep(poll.min(deadline.saturating_duration_since(now)));
        }

        // Re-verify process identity right before SIGKILL so a reused PID is never killed.
        match self.verify_live_candidate(stray, self_uid) {
            CandidateCheck::Exited => {
                return make_entry(StrayCleanupOutcome::StoppedTerm, None);
            }
            CandidateCheck::IdentityChanged => {
                return make_entry(
                    StrayCleanupOutcome::SkippedIdentityChanged,
                    Some("pid was reused before SIGKILL".to_owned()),
                );
            }
            CandidateCheck::Protected => {
                return make_entry(
                    StrayCleanupOutcome::SkippedProtected,
                    Some("process is protected before SIGKILL".to_owned()),
                );
            }
            CandidateCheck::Error(err) => {
                return make_entry(StrayCleanupOutcome::Failed, Some(err));
            }
            CandidateCheck::Verified => {}
        }

        match self.inner.inspector.send_kill(stray.pid) {
            Ok(()) => make_entry(StrayCleanupOutcome::StoppedKill, None),
            Err(err) => {
                if !self.inner.inspector.is_alive(stray.pid) {
                    make_entry(StrayCleanupOutcome::StoppedTerm, None)
                } else {
                    make_entry(StrayCleanupOutcome::Failed, Some(err))
                }
            }
        }
    }
}

enum CandidateCheck {
    Verified,
    Exited,
    IdentityChanged,
    Protected,
    Error(String),
}

/// Why a server with this home is a stray, or None when its home or age protects it.
fn reason_of(base_dir: &str, temp_roots: &[PathBuf], age_ms: u64) -> Option<StrayReason> {
    let base_path = Path::new(base_dir);
    // Defense-in-depth: never resolve relative paths against the scanner's CWD, or a live
    // server running from another working directory would be misclassified as `home_deleted`.
    if !base_path.is_absolute() {
        return None;
    }
    // Fail closed on EACCES / IO errors: treat an unreadable home as present so a live
    // server whose directory cannot be probed is never classified as `home_deleted`.
    let home_exists = base_path.try_exists().unwrap_or(true);
    let resolved_home = if home_exists {
        fs::canonicalize(base_path).unwrap_or_else(|_| base_path.to_path_buf())
    } else {
        base_path.to_path_buf()
    };
    let home_is_temp = is_under_any_root(&resolved_home, temp_roots);
    stray_reason(home_exists, home_is_temp, age_ms)
}

fn is_under_any_root(candidate: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| candidate == root.as_path() || candidate.starts_with(root))
}

fn format_epoch_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}
