//! Secret-safe, append-only audit of app-engine calls.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::audit_lock::AuditDirLock;
use crate::screen::app_port::{AppCallCtx, AppMethod, Effect, SafeRefusalCode};
use serde::Serialize;

mod failure;
mod files;
mod reconcile;
#[allow(unused_imports, reason = "the parent re-exports what failure defines")]
pub use failure::*;
#[allow(unused_imports, reason = "the parent re-exports what files defines")]
use files::*;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Attempted,
    Completed,
    NotSent,
    Started,
    Unknown,
    RefusedRecoverable,
}

#[derive(Serialize)]
pub struct Record {
    schema: u8,
    time: String,
    thread: String,
    run: String,
    cell: String,
    call: u64,
    action: AppMethod,
    outcome: Phase,
    duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolve_ms: Option<u64>,
    window: Option<u64>,
    bundle: Option<String>,
    verdict: Option<Verdict>,
    permission: Option<Permission>,
    refusal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_code: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Allowed,
    Denied,
    ApprovalRequired,
    Excluded,
}
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Missing,
    Declined,
}

// Only host-issued UUID-shaped identifiers are retained. Other text never enters the log.
fn id(s: &str) -> String {
    let suffix = s.rsplit_once('_').map_or(s, |(_, tail)| tail);
    let prefix = s.strip_suffix(suffix).unwrap_or("");
    let valid_prefix = matches!(prefix, "" | "thr_" | "thread_" | "run_" | "cell_");
    if valid_prefix
        && uuid::Uuid::parse_str(suffix).is_ok()
        && (suffix.len() == 32 || suffix.len() == 36)
    {
        s.to_owned()
    } else {
        "invalid_id".into()
    }
}

fn closed_refusal_code(code: &str) -> String {
    match code {
        "plan_mode_read_only"
        | "computer_use_disabled"
        | "computer_use_emergency_stopped"
        | "screen_locked"
        | "timeout"
        | "screen_paused"
        | "app_denied"
        | "app_needs_approval"
        | "app_excluded"
        | "self_ui_hard_excluded"
        | "self_ui_lease_refused"
        | "app_not_approved"
        | "app_busy"
        | "app_mismatch"
        | "computer_use_permission_missing"
        | "computer_use_permission_declined"
        | "computer_use_permission_pending"
        | "computer_use_driver_missing"
        | "computer_use_helper_unreachable"
        | "computer_use_identity_unverified"
        | "computer_use_bundle_unlinked"
        | "computer_use_unavailable"
        | "driver_stop_unconfirmed"
        | "driver_unavailable"
        | "driver_refused"
        | "window_not_responding"
        | "driver_crash_loop"
        | "computer_audit_unavailable"
        | "computer_audit_outcome_unknown"
        | "stale_reference"
        | "target_missing"
        | "target_closed"
        | "invalid_argument"
        | "invalid_target"
        | "permission_denied"
        | "secure_input"
        | "private_window"
        | "browser_surface_required"
        | "webapp_shim_unsupported"
        | "destructive_shortcut_requires_flag"
        | "foreground_not_approved"
        | "user_in_control"
        | "screenshot_required"
        | "tree_limit"
        | "run_ended"
        | "not_run"
        | "downstream_failure"
        | "unsupported"
        | "unknown_outcome" => code.to_owned(),
        _ => "other_refusal".to_owned(),
    }
}

impl Record {
    fn suppresses_target(&self) -> bool {
        matches!(self.outcome, Phase::Attempted | Phase::Unknown)
    }

    pub fn new(
        ctx: &AppCallCtx,
        method: AppMethod,
        effect: Option<Effect>,
        succeeded: bool,
        duration_ms: Option<u64>,
    ) -> Self {
        let outcome = match effect {
            None => Phase::Attempted,
            Some(Effect::NotSent) if succeeded => Phase::Completed,
            Some(Effect::NotSent) => Phase::NotSent,
            Some(Effect::Started) => Phase::Started,
            Some(Effect::Unknown) => Phase::Unknown,
        };
        let suppress_target = matches!(outcome, Phase::Attempted | Phase::Unknown);
        Self {
            schema: 1,
            time: crate::util::now_rfc3339(),
            thread: id(ctx.thread.as_str()),
            run: id(ctx.run_id.as_str()),
            cell: id(&ctx.cell_id),
            call: ctx.call_id,
            action: method,
            outcome,
            duration_ms: duration_ms.map(|n| n.min(86_400_000)),
            resolve_ms: None,
            // Attempts and `Phase::Unknown` (`Effect::Unknown`) outcomes keep target identifiers
            // empty for privacy; terminal successes and refusals/errors retain host-resolved
            // window/bundle attribution (`DF-805`).
            window: (!suppress_target)
                .then(|| ctx.binding.map(|b| b.window_id))
                .flatten(),
            bundle: None,
            verdict: None,
            permission: None,
            refusal: None,
            raw_code: None,
        }
    }

    pub fn set_window(&mut self, window: Option<u64>) {
        if self.suppresses_target() {
            return;
        }
        self.window = window.filter(|id| *id > 0);
    }

    pub fn set_resolve_ms(&mut self, resolve_ms: Option<u64>) {
        self.resolve_ms = resolve_ms.map(|n| n.min(86_400_000));
    }

    /// Marks a confirmed mutating action as `completed` rather than merely `started`.
    pub fn mark_completed(&mut self) {
        self.outcome = Phase::Completed;
    }

    /// Marks a Tier 2 recoverable pass-through refusal (`outcome = "refused_recoverable"`)
    /// with a closed refusal reason and strictly sanitized `raw_code`.
    pub fn mark_refused_recoverable(&mut self, code: &str, raw_code: Option<&str>) {
        self.outcome = Phase::RefusedRecoverable;
        self.verdict = None;
        self.refusal = Some(closed_refusal_code(code));
        self.set_raw_code(raw_code);
    }

    /// Stores a strictly sanitized snake_case driver refusal code (`^[a-z][a-z0-9_]{1,63}$`).
    /// Arbitrary or PII-bearing text is normalized to `driver_refused_unknown`.
    pub fn set_raw_code(&mut self, raw_code: Option<&str>) {
        self.raw_code = raw_code
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| SafeRefusalCode::parse_or_unknown(s).as_str().to_owned());
    }

    // Only host-resolved bundle/app identifiers are eligible. Paths, URLs, labels and arbitrary
    // free-form text are omitted rather than copied. Attempt and Unknown outcomes suppress target
    // identifiers for privacy.
    pub fn set_bundle(&mut self, bundle: Option<&str>) {
        if self.suppresses_target() {
            return;
        }
        self.bundle = bundle
            .filter(|bundle| {
                (3..=200).contains(&bundle.len())
                    && bundle
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            })
            .map(str::to_owned);
    }

    pub fn classify(&mut self, error: Option<&crate::screen::app_port::AppError>) {
        match error {
            None => self.verdict = Some(Verdict::Allowed),
            Some(error) => {
                let reason = error
                    .detail()
                    .map(|detail| detail.as_str())
                    .filter(|detail| {
                        matches!(
                            *detail,
                            "destructive_shortcut_requires_flag" | "webapp_shim_unsupported"
                        )
                    })
                    .unwrap_or_else(|| error.code());
                self.refusal = Some(closed_refusal_code(reason));
                if let Some(raw) = error.raw_code() {
                    self.set_raw_code(Some(raw.as_str()));
                }
                match error.code() {
                    "app_denied" => self.verdict = Some(Verdict::Denied),
                    "app_needs_approval" => self.verdict = Some(Verdict::ApprovalRequired),
                    "app_excluded" | "self_ui_hard_excluded" | "self_ui_lease_refused" => {
                        self.verdict = Some(Verdict::Excluded)
                    }
                    "computer_use_permission_missing" => {
                        self.permission = Some(Permission::Missing)
                    }
                    "computer_use_permission_declined" => {
                        self.permission = Some(Permission::Declined)
                    }
                    _ => {}
                }
            }
        }
    }
}

// Four 8 MiB generations plus the active file bound normal storage to 40 MiB.
// Retention is volume based: a busy installation can expire records sooner than 30 days.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const GENERATIONS: usize = 4;
const ACTIVE: &str = "computer-audit.jsonl";
const PREFIX: &str = "computer-audit.jsonl.";

// Moved down to goat2-host-screen (PART_HOT Wave 1c) so the app port names it without screen
// depending on cua; `crate::cua::audit_log::AuditErrorCode` keeps resolving.
pub use crate::screen::audit_error::AuditErrorCode;

struct WriterState {
    file: Option<File>,
    pending_dir_sync: bool,
    pending_prune: bool,
    pending_rotation: bool,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestFault {
    PartialWrite,
    RenameFull,
    SyncDirFail,
    CreateActiveFull,
    CreateActiveAndRestoreFail,
    PostRotatePruneFail,
}

#[cfg(test)]
fn take_fault(slot: &Mutex<Option<TestFault>>, expected: TestFault) -> bool {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if *guard == Some(expected) {
        *guard = None;
        true
    } else {
        false
    }
}

pub struct AuditLog {
    state: Mutex<WriterState>,
    last_failure: Arc<Mutex<Option<AuditFailure>>>,
    dir: PathBuf,
    // The separate stable inode stays locked across renames and until the writer is dropped.
    _lock: AuditDirLock,
    max_bytes: u64,
    #[cfg(test)]
    fault: Mutex<Option<TestFault>>,
}

impl AuditLog {
    pub fn open(dir: &Path) -> io::Result<Self> {
        Self::open_detailed(dir).map_err(|failure| failure.into_io_error())
    }

    pub fn open_detailed(dir: &Path) -> Result<Self, AuditFailure> {
        Self::open_with_limit_and_status(dir, MAX_BYTES, Arc::new(Mutex::new(None)), &mut None)
    }

    pub fn open_detailed_with_status(
        dir: &Path,
        status: Arc<Mutex<Option<AuditFailure>>>,
        held: &mut Option<AuditDirLock>,
    ) -> Result<Self, AuditFailure> {
        Self::open_with_limit_and_status(dir, MAX_BYTES, status, held)
    }

    #[cfg(test)]
    pub fn open_with_limit(dir: &Path, max_bytes: u64) -> io::Result<Self> {
        Self::open_with_limit_detailed(dir, max_bytes).map_err(|failure| failure.into_io_error())
    }

    #[cfg(test)]
    pub fn open_with_limit_detailed(dir: &Path, max_bytes: u64) -> Result<Self, AuditFailure> {
        Self::open_with_limit_and_status(dir, max_bytes, Arc::new(Mutex::new(None)), &mut None)
    }

    /// `held` carries the directory lock between attempts (see `AuditDirLock`).
    pub fn open_with_limit_and_status(
        dir: &Path,
        max_bytes: u64,
        last_failure: Arc<Mutex<Option<AuditFailure>>>,
        held: &mut Option<AuditDirLock>,
    ) -> Result<Self, AuditFailure> {
        let fail = |failure: AuditFailure| {
            failure.log_error();
            *last_failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(failure.clone());
            failure
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|err| fail(AuditFailure::open("create_dir", &err)))?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(dir).map_err(|err| fail(AuditFailure::open("create_dir", &err)))?;
        AuditDirLock::keep_or_acquire(held, &dir.join("computer-audit.lock"), open_file)
            .map_err(|(op, err)| fail(AuditFailure::open(op, &err)))?;
        prune_to(dir, GENERATIONS)
            .map_err(|prune_err| fail(AuditFailure::prune("open_prune", &prune_err.err)))?;
        let file = open_file(&dir.join(ACTIVE))
            .and_then(recover)
            .map_err(|err| fail(AuditFailure::open("open_active", &err)))?;
        sync_dir(dir).map_err(|err| fail(AuditFailure::open("sync_dir", &err)))?;
        let oversized = file
            .metadata()
            .map_err(|err| fail(AuditFailure::open("stat_active", &err)))?
            .len()
            > max_bytes;
        let mut state = WriterState {
            file: Some(file),
            pending_dir_sync: false,
            pending_prune: false,
            pending_rotation: false,
        };
        #[cfg(test)]
        let fault = Mutex::new(None);
        if oversized {
            rotate_files(
                dir,
                &mut state,
                #[cfg(test)]
                &fault,
            )
            .map_err(fail)?;
        }
        if state.file.is_none() {
            return Err(fail(AuditFailure::open(
                "open_active",
                &io::Error::other("audit unavailable"),
            )));
        }
        // keep_or_acquire above leaves the directory lock in `held`.
        let Some(lock) = held.take() else {
            return Err(fail(AuditFailure::open(
                "lock",
                &io::Error::other("the audit directory lock is not held"),
            )));
        };
        *last_failure.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(Self {
            state: Mutex::new(state),
            last_failure,
            dir: dir.to_owned(),
            _lock: lock,
            max_bytes,
            #[cfg(test)]
            fault,
        })
    }

    pub fn last_failure(&self) -> Option<AuditFailure> {
        self.last_failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn error_code(&self) -> Option<AuditErrorCode> {
        self.last_failure().map(|failure| failure.code)
    }

    pub fn diagnostic(&self) -> Option<String> {
        self.last_failure()
            .map(|failure| failure.diagnostic_message())
    }

    fn record_failure(&self, failure: AuditFailure) -> io::Error {
        failure.log_error();
        let err = failure.into_io_error();
        *self.last_failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(failure);
        err
    }

    fn clear_failure(&self) {
        *self.last_failure.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn rotate(&self, state: &mut WriterState) -> Result<(), AuditFailure> {
        rotate_files(
            &self.dir,
            state,
            #[cfg(test)]
            &self.fault,
        )
    }

    pub fn append(&self, record: &Record) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
        bytes.push(b'\n');
        if bytes.len() as u64 > self.max_bytes {
            return Err(io::Error::other("audit record exceeds generation limit"));
        }
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(_) => {
                return Err(self.record_failure(AuditFailure::write(
                    "lock_poisoned",
                    &io::Error::other("audit lock poisoned"),
                )));
            }
        };
        if state.file.is_none() {
            match open_file(&self.dir.join(ACTIVE)).and_then(recover) {
                Ok(file) => {
                    let len = match file.metadata() {
                        Ok(meta) => meta.len(),
                        Err(err) => {
                            return Err(
                                self.record_failure(AuditFailure::open("stat_active", &err))
                            );
                        }
                    };
                    state.file = Some(file);
                    state.pending_dir_sync = true;
                    state.pending_prune = true;
                    if len == 0 {
                        state.pending_rotation = false;
                    } else if len > self.max_bytes {
                        state.pending_rotation = true;
                    }
                }
                Err(err) => {
                    return Err(self.record_failure(AuditFailure::open("reopen_active", &err)));
                }
            }
        }
        if state.pending_dir_sync {
            #[cfg(test)]
            let sync_res = if take_fault(&self.fault, TestFault::SyncDirFail) {
                Err(io::Error::new(
                    io::ErrorKind::ReadOnlyFilesystem,
                    "injected directory sync failure on retry",
                ))
            } else {
                sync_dir(&self.dir)
            };
            #[cfg(not(test))]
            let sync_res = sync_dir(&self.dir);
            if let Err(err) = sync_res {
                return Err(self.record_failure(AuditFailure::rotation("sync_dir", &err)));
            }
            state.pending_dir_sync = false;
        }
        if state.pending_prune {
            if let Err(prune_err) = prune_to(&self.dir, GENERATIONS) {
                if prune_err.dir_sync_failed {
                    state.pending_dir_sync = true;
                }
                return Err(self.record_failure(AuditFailure::prune("retry_prune", &prune_err.err)));
            }
            state.pending_prune = false;
        }
        let Some(active_ref) = state.file.as_ref() else {
            return Err(self.last_failure().map_or_else(
                || io::Error::other("audit unavailable"),
                |failure| failure.into_io_error(),
            ));
        };
        let offset = match active_ref.metadata() {
            Ok(meta) => meta.len(),
            Err(err) => return Err(self.record_failure(AuditFailure::write("stat_active", &err))),
        };
        let needs_rotation = state.pending_rotation
            || (offset > 0 && offset.saturating_add(bytes.len() as u64) > self.max_bytes);
        if needs_rotation {
            // Keep rotation pending if a pre-swap failure occurs so a later shorter record cannot
            // bypass the obstructed/failed maintenance step and clear the diagnostic.
            state.pending_rotation = true;
            if let Err(failure) = self.rotate(&mut state) {
                return Err(self.record_failure(failure));
            }
            state.pending_rotation = false;
        }
        let Some(file) = state.file.as_mut() else {
            return Err(self.last_failure().map_or_else(
                || io::Error::other("audit unavailable"),
                |failure| failure.into_io_error(),
            ));
        };
        let offset = match file.metadata() {
            Ok(meta) => meta.len(),
            Err(err) => return Err(self.record_failure(AuditFailure::write("stat_active", &err))),
        };
        if offset.saturating_add(bytes.len() as u64) > self.max_bytes {
            state.pending_rotation = true;
            return Err(self.record_failure(AuditFailure::rotation(
                "cap_exceeded",
                &io::Error::other("active audit file exceeds generation limit"),
            )));
        }
        #[cfg(not(unix))]
        if let Err(err) = file.seek(SeekFrom::End(0)) {
            return Err(self.record_failure(AuditFailure::write("seek", &err)));
        }
        #[cfg(test)]
        let write = if take_fault(&self.fault, TestFault::PartialWrite) {
            file.write_all(&bytes[..bytes.len() / 2])
                .and_then(|()| Err(io::Error::other("injected partial write")))
        } else {
            file.write_all(&bytes).and_then(|()| file.sync_all())
        };
        #[cfg(not(test))]
        let write = file.write_all(&bytes).and_then(|()| file.sync_all());
        if let Err(error) = write {
            if let Err(rollback_err) = file.set_len(offset).and_then(|()| file.sync_all()) {
                tracing::error!(
                    target: "goat2_host::cua::audit",
                    io_kind = ?rollback_err.kind(),
                    "computer-use audit rollback failed after write error; writer closed"
                );
                state.file = None;
            }
            return Err(self.record_failure(AuditFailure::write("write", &error)));
        }
        self.clear_failure();
        Ok(())
    }
}

#[cfg(test)]
fn rotation_test_handshake() {
    if let Some(path) = std::env::var_os("GOAT2_AUDIT_ROTATION_READY") {
        std::fs::write(path, b"ready").unwrap();
        loop {
            std::thread::park();
        }
    }
}

// A crash may have left an incomplete final row. Keep complete preceding records.
fn recover(mut file: File) -> io::Result<File> {
    let len = file.metadata()?.len();
    if len > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut byte = [0];
        file.read_exact(&mut byte)?;
        if byte[0] != b'\n' {
            let mut pos = len;
            while pos > 0 {
                pos -= 1;
                file.seek(SeekFrom::Start(pos))?;
                file.read_exact(&mut byte)?;
                if byte[0] == b'\n' {
                    pos += 1;
                    break;
                }
            }
            file.set_len(pos)?;
            file.sync_all()?;
        }
    }
    Ok(file)
}

#[cfg(test)]
#[path = "audit_log_tests.rs"]
mod tests;
