//! Startup reconciliation of crash-interrupted Computer Use audit attempts (#5819).
//!
//! When the host crashes between writing an `attempted` row and writing its terminal row, the
//! thread store settles the owning run as `interrupted` / `unknown`, but the append-only audit log
//! would otherwise leave the attempt dangling forever. This module scans rotated generations and
//! the active audit file, finds `(thread, run, cell, call)` attempts with no terminal row whose
//! owning run has durably settled as interrupted or unknown, and appends one privacy-safe
//! `Phase::Unknown` row (never mutating prior lines, never synthesizing `window`/`bundle`, and
//! idempotent across repeated restarts).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use goat2_contracts::{LogEvent, RunOutcome, ThreadId};
use goat2_host_store::ThreadStore;
use serde::Deserialize;

use super::{ACTIVE, AuditLog, Phase, Record, generations, id};
use crate::screen::app_port::AppMethod;

const RECOVERY_PAGE_LINES: usize = 512;

#[derive(Deserialize)]
struct ScanRow {
    thread: String,
    run: String,
    cell: String,
    call: u64,
    action: AppMethod,
    outcome: String,
}

type AttemptKey = (String, String, String, u64);

fn scan_file(
    path: &Path,
    attempted: &mut BTreeMap<AttemptKey, AppMethod>,
    terminal: &mut HashSet<AttemptKey>,
) {
    let Ok(file) = File::open(path) else {
        return;
    };
    // Split on raw bytes: a line torn by a crash (cut inside a multibyte character) is skipped
    // without hiding the rows after it, so their attempts and unknown rows stay visible.
    for line in BufReader::new(file).split(b'\n') {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(row) = serde_json::from_slice::<ScanRow>(trimmed) else {
            continue;
        };
        let key = (id(&row.thread), id(&row.run), id(&row.cell), row.call);
        if key.0 == "invalid_id" || key.1 == "invalid_id" || key.2 == "invalid_id" {
            continue;
        }
        if row.outcome == "attempted" {
            attempted.entry(key).or_insert(row.action);
        } else {
            terminal.insert(key);
        }
    }
}

impl Record {
    /// Constructs a privacy-safe terminal `Phase::Unknown` row for a crash-interrupted attempt.
    /// Carries no target `window` or `bundle` attribution and uses closed refusal `"run_ended"`.
    pub(super) fn unknown_after_restart(
        thread: &str,
        run: &str,
        cell: &str,
        call: u64,
        action: AppMethod,
    ) -> Self {
        Self {
            schema: 1,
            time: crate::util::now_rfc3339(),
            thread: id(thread),
            run: id(run),
            cell: id(cell),
            call,
            action,
            outcome: Phase::Unknown,
            duration_ms: None,
            resolve_ms: None,
            window: None,
            bundle: None,
            verdict: None,
            permission: None,
            refusal: Some("run_ended".to_owned()),
            raw_code: None,
        }
    }
}

impl AuditLog {
    /// Reconciles dangling `attempted` rows across rotated generations and the active audit file.
    ///
    /// For each `(thread, run, cell, call)` with an `attempted` row and no terminal row, calls
    /// `is_run_settled(thread, run)`. When `true`, appends one privacy-safe `Phase::Unknown` row
    /// with `refusal: "run_ended"` and empty target attribution. Returns how many rows were
    /// appended. Idempotent across repeated calls/restarts.
    pub fn reconcile_interrupted_attempts<F>(&self, mut is_run_settled: F) -> io::Result<usize>
    where
        F: FnMut(&str, &str) -> bool,
    {
        let mut attempted: BTreeMap<AttemptKey, AppMethod> = BTreeMap::new();
        let mut terminal: HashSet<AttemptKey> = HashSet::new();

        // Snapshot existing files under the writer lock so rotation cannot race with scanning.
        let dangling: Vec<(AttemptKey, AppMethod)> = {
            let _guard = self
                .state
                .lock()
                .map_err(|_| io::Error::other("audit lock poisoned"))?;
            if let Ok(gens) = generations(&self.dir) {
                for (_, path) in gens {
                    scan_file(&path, &mut attempted, &mut terminal);
                }
            }
            scan_file(&self.dir.join(ACTIVE), &mut attempted, &mut terminal);
            attempted
                .into_iter()
                .filter(|(key, _)| !terminal.contains(key))
                .collect()
        };

        let mut appended = 0;
        for ((thread, run, cell, call), action) in dangling {
            if !is_run_settled(&thread, &run) {
                continue;
            }
            let record = Record::unknown_after_restart(&thread, &run, &cell, call, action);
            self.append(&record)?;
            appended += 1;
        }
        Ok(appended)
    }

    /// Opens the audit log with status tracking and reconciles any crash-interrupted attempts
    /// against `store` (#5819).
    pub fn open_detailed_reconciled(
        dir: &Path,
        status: std::sync::Arc<std::sync::Mutex<Option<super::AuditFailure>>>,
        held: &mut Option<super::AuditDirLock>,
        store: &dyn ThreadStore,
    ) -> Result<Self, super::AuditFailure> {
        let log = Self::open_detailed_with_status(dir, status, held)?;
        let _ = log.reconcile_interrupted_attempts_from_store(store);
        Ok(log)
    }

    /// Reconciles dangling `attempted` rows against durable run outcomes in `store` (#5819).
    ///
    /// Only appends `Phase::Unknown` when the owning run is no longer active and durably finished
    /// with `RunOutcome::Interrupted` or `RunOutcome::KnownUnknown`, so a second crash between
    /// store settlement and audit append still recovers on the next startup.
    pub fn reconcile_interrupted_attempts_from_store(
        &self,
        store: &dyn ThreadStore,
    ) -> io::Result<usize> {
        let mut cache: HashMap<String, HashSet<String>> = HashMap::new();
        let res = self.reconcile_interrupted_attempts(|thread, run| {
            let tid = ThreadId::new(thread);
            let Some(fold) = store.fold(&tid) else {
                return false;
            };
            if fold.active_run_id.as_ref().map(|r| r.as_str()) == Some(run) {
                return false;
            }
            let interrupted = cache.entry(thread.to_owned()).or_insert_with(|| {
                let mut runs = HashSet::new();
                let mut before = u64::MAX;
                for _ in 0..16 {
                    let Ok((page, more, first)) =
                        store.read_page_cursor(&tid, before, RECOVERY_PAGE_LINES)
                    else {
                        break;
                    };
                    for line in page {
                        if let LogEvent::RunFinished(fin) = line.event
                            && matches!(
                                fin.outcome,
                                RunOutcome::Interrupted | RunOutcome::KnownUnknown
                            )
                        {
                            runs.insert(fin.run_id.as_str().to_owned());
                        }
                    }
                    let Some(next) = first.filter(|n| *n < before) else {
                        break;
                    };
                    if !more {
                        break;
                    }
                    before = next;
                }
                runs
            });
            interrupted.contains(run)
        });
        if let Err(ref err) = res {
            tracing::warn!(
                io_kind = ?err.kind(),
                "computer-use audit restart reconciliation failed"
            );
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::app_port::{AppBinding, AppCallCtx, Effect};
    use goat2_contracts::{RunId, ThreadId};

    fn ctx(thread: &str, run: &str, cell: &str, call_id: u64) -> AppCallCtx {
        AppCallCtx {
            thread: ThreadId::new(thread),
            run_id: RunId::new(run),
            turn_id: "turn-1".into(),
            cell_id: cell.into(),
            call_id,
            binding: Some(AppBinding {
                pid: 100,
                window_id: 42,
            }),
            binding_hints: Default::default(),
            target_ref: None,
            secret_requests: None,
            limits: Default::default(),
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        }
    }

    #[test]
    fn reconciles_dangling_interrupted_attempt_once_and_preserves_live_and_terminal_rows() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::open(dir.path()).unwrap();

        let t_int = "thr_11111111-1111-1111-1111-111111111111";
        let r_int = "run_22222222-2222-2222-2222-222222222222";
        let c_int = "cell_33333333-3333-3333-3333-333333333333";

        let t_live = "thr_44444444-4444-4444-4444-444444444444";
        let r_live = "run_55555555-5555-5555-5555-555555555555";
        let c_live = "cell_66666666-6666-6666-6666-666666666666";

        let t_done = "thr_77777777-7777-7777-7777-777777777777";
        let r_done = "run_88888888-8888-8888-8888-888888888888";
        let c_done = "cell_99999999-9999-9999-9999-999999999999";

        // 1. Interrupted run: attempted only.
        let a1 = Record::new(
            &ctx(t_int, r_int, c_int, 1),
            AppMethod::ListApps,
            None,
            false,
            None,
        );
        log.append(&a1).unwrap();
        // 2. Live run: attempted only, should NOT be reconciled.
        let a2 = Record::new(
            &ctx(t_live, r_live, c_live, 2),
            AppMethod::ListApps,
            None,
            false,
            None,
        );
        log.append(&a2).unwrap();
        // 3. Already terminal run: attempted + completed, should NOT be reconciled.
        let a3 = Record::new(
            &ctx(t_done, r_done, c_done, 3),
            AppMethod::ListApps,
            None,
            false,
            None,
        );
        let d3 = Record::new(
            &ctx(t_done, r_done, c_done, 3),
            AppMethod::ListApps,
            Some(Effect::NotSent),
            true,
            Some(5),
        );
        log.append(&a3).unwrap();
        log.append(&d3).unwrap();

        // First startup reconciliation: appends exactly 1 unknown row for (t_int, r_int).
        let n1 = log
            .reconcile_interrupted_attempts(|t, r| t == t_int && r == r_int)
            .unwrap();
        assert_eq!(n1, 1);

        // Second startup reconciliation: idempotent -> appends 0 rows.
        let n2 = log
            .reconcile_interrupted_attempts(|t, r| t == t_int && r == r_int)
            .unwrap();
        assert_eq!(n2, 0);

        // Verify the appended row is privacy-safe (no window/bundle) and preserves prior lines.
        let raw = std::fs::read_to_string(dir.path().join(ACTIVE)).unwrap();
        let rows: Vec<serde_json::Value> = raw
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0]["outcome"], "attempted");
        let closing = &rows[4];
        assert_eq!(closing["thread"], t_int);
        assert_eq!(closing["run"], r_int);
        assert_eq!(closing["cell"], c_int);
        assert_eq!(closing["call"], 1);
        assert_eq!(closing["action"], "list_apps");
        assert_eq!(closing["outcome"], "unknown");
        assert_eq!(closing["refusal"], "run_ended");
        assert!(closing["window"].is_null());
        assert!(closing["bundle"].is_null());
        assert!(closing["duration_ms"].is_null());
    }

    #[test]
    fn a_torn_non_utf8_line_does_not_hide_later_attempts_or_their_unknown_rows() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::open(dir.path()).unwrap();
        let t = "thr_11111111-1111-1111-1111-111111111111";
        let r = "run_22222222-2222-2222-2222-222222222222";
        let c = "cell_33333333-3333-3333-3333-333333333333";
        let attempt =
            |call| Record::new(&ctx(t, r, c, call), AppMethod::ListApps, None, false, None);

        log.append(&attempt(1)).unwrap();
        // A crash cut this line inside a multibyte character (the first two bytes of "가").
        let mut active = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(ACTIVE))
            .unwrap();
        active.write_all(b"{\"thread\":\"\xea\xb0\n").unwrap();
        drop(active);
        log.append(&attempt(2)).unwrap();

        let settled = |thread: &str, run: &str| thread == t && run == r;
        assert_eq!(log.reconcile_interrupted_attempts(settled).unwrap(), 2);
        // The unknown rows appended after the torn line are seen on the next restart.
        assert_eq!(log.reconcile_interrupted_attempts(settled).unwrap(), 0);
    }
}
