//! The host's needs-you requests as the app engine's [ApprovalDesk]: one approval per thread,
//! run and app, opened in the thread's log, and its answer read back from the log. It is a
//! RequestKind::Approval so that only a person can answer it (bot::decisions::human_required;
//! E2 review P1: a decision would be answerable by the parent agent). The person's outcome maps
//! to GOAT 2's scopes (docs/parity/computer-use-approvals.md): Accept = Allow once,
//! AcceptForSession = Always allow (for this conversation), Decline = Deny; anything else
//! (cancel, withdrawn, the run's end) decides nothing. v1 asked
//! through the computer_use.request / computer_use.grant handoff (ComputerUseLeases.ts @
//! 25cd07b7ba5); GOAT 2 shows the same choice on the needs-you card.

use std::sync::OnceLock;

use async_trait::async_trait;
use goat2_contracts::{
    Actor, ComputerUseApp, CreationSource, InputSource, LogEvent, RequestId, RequestKind,
    RequestOpened, RequestOrigin, RequestOutcome, RunId, ThreadCard, ThreadId, ThreadKind,
};

use super::approvals::AppAnswer;
use super::engine::ApprovalDesk;
use super::manifest::app_key;
use crate::core::Host;

#[derive(Default)]
enum DeskAuditState {
    #[default]
    Unattached,
    Open(std::sync::Arc<super::audit_log::AuditLog>),
    /// The audit could not open. The directory lock it already took (if any) stays here, so the
    /// next attempt reuses it instead of releasing and retaking it (see `AuditDirLock`).
    Failed(std::path::PathBuf, Option<super::audit_lock::AuditDirLock>),
}

/// The desk for the host it is attached to after the host opens (the engine is built first).
/// It holds the host weakly: the host owns the engine, which owns the desk (E2 review P3).
#[derive(Default)]
pub struct HostDesk {
    host: OnceLock<std::sync::Weak<crate::core::Inner>>,
    audit: std::sync::Mutex<DeskAuditState>,
    /// Shared audit failure snapshot updated under the serialized writer/open lock and read by
    /// status/activity paths without blocking on audit I/O.
    audit_status: std::sync::Arc<std::sync::Mutex<Option<super::audit_log::AuditFailure>>>,
    #[cfg(test)]
    on_audit_enter: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
    /// Revokes since the engine last looked: (thread, app_key) -> app. The running engine drops
    /// these apps at once; the log record keeps them revoked for later runs and restarts.
    /// Deduplicated and bounded; on overflow `revoke_all` forces a fail-closed cache drop.
    revoked: std::sync::Mutex<std::collections::BTreeMap<(ThreadId, String), String>>,
    /// Set if `revoked` overflows its cap so the engine drops all cached allows fail-closed
    /// rather than silently losing a pending revocation.
    revoke_all: std::sync::atomic::AtomicBool,
    /// Optional synchronous signal registered by `CuaAppEngine` so revocations and thread mode
    /// changes immediately fence and wake `LiveFramesHub`.
    live_frames_signal: OnceLock<std::sync::Arc<super::live_frames::LiveStateSignal>>,
    /// What the desk read of each thread's log (gate_log.rs): a call reads only the lines written
    /// since the previous one, bound to the thread's incarnation (P1-03.7 (c)).
    views: std::sync::Arc<crate::gate_log::LogViews<DeskEvents>>,
}

/// What the desk keeps of a thread's log (everything `request_state_in`, `always_allowed_in`,
/// `always_allowed_apps_in`, `person_started_in`, `active_run_allowed_app` and the revoke's next
/// attempt match on, nothing else): a person's `input.accepted` (`from` is `User`; text,
/// attachments, context records and client request id dropped), every `run.started`
/// (`engineRef` dropped), and the `request.opened` (the person-facing text and payloads dropped)
/// / `request.resolved` (only id and outcome) of the desk's own requests (`is_desk_request`:
/// every desk id starts with `cua_`).
#[derive(Default)]
pub struct DeskEvents;

/// Keeps only what `DeskEvents` needs from a person's `InputAccepted`: `slim_input` plus
/// deduplicated, non-excluded `@App` / `@Window` bundle ids on person-authored messages so
/// thread-scoped mention admission (`mentioned_app_admitted_in`) survives log compaction (#4443).
fn slim_desk_input(input: &goat2_contracts::InputAccepted) -> goat2_contracts::InputAccepted {
    let mut slim = crate::gate_log::slim_input(input);
    if !is_person_authored_input(input) {
        return slim;
    }
    let mut seen = std::collections::HashSet::new();
    for record in &input.context_records {
        let bundle_id = match record {
            goat2_contracts::ComposerContextRecord::App { app_bundle_id, .. }
            | goat2_contracts::ComposerContextRecord::Window { app_bundle_id, .. } => app_bundle_id,
            _ => continue,
        };
        if bundle_id.is_empty() || super::approvals::is_excluded(bundle_id) {
            continue;
        }
        if seen.insert(app_key(bundle_id)) {
            slim.context_records
                .push(goat2_contracts::ComposerContextRecord::App {
                    mention_id: String::new(),
                    app_bundle_id: bundle_id.clone(),
                    name: None,
                });
            if slim.context_records.len() >= 64 {
                break;
            }
        }
    }
    slim
}

impl crate::gate_log::Selector for DeskEvents {
    fn keep(&mut self, event: &LogEvent) -> Option<LogEvent> {
        match event {
            LogEvent::InputAccepted(input) if input.from == InputSource::User => {
                Some(LogEvent::InputAccepted(slim_desk_input(input)))
            }
            LogEvent::RunStarted(started) => {
                let mut started = started.clone();
                started.engine_ref = None;
                Some(LogEvent::RunStarted(started))
            }
            LogEvent::RequestOpened(opened) if is_desk_request(&opened.request_id) => Some(
                LogEvent::RequestOpened(crate::gate_log::slim_opened(opened)),
            ),
            LogEvent::RequestResolved(resolved) if is_desk_request(&resolved.request_id) => Some(
                LogEvent::RequestResolved(crate::gate_log::slim_resolved(resolved)),
            ),
            _ => None,
        }
    }

    /// The desk reads a finished run through an app's Always allow, its revokes, and any
    /// person-authored `@App`/`@Window` mentions (`always_allowed_in`, `always_allowed_apps_in`,
    /// `mentioned_app_admitted_in`, the revoke's next attempt). Per app key we keep: its last
    /// Always allow (request and resolution) when no revoke took effect after it, its last
    /// person-authored `@App`/`@Window` mention input when no revoke took effect after it, and its
    /// newest revoke request, whose attempt number the next revoke follows. Every other request of
    /// a finished run decides only for that run.
    fn witnesses(&self, thread: &ThreadId, events: &[LogEvent], retirable: &[bool]) -> Vec<bool> {
        let mut asked: std::collections::HashMap<&RequestId, (usize, String)> = Default::default();
        let mut revokes: std::collections::HashMap<&RequestId, (usize, String)> =
            Default::default();
        let mut last_allow: std::collections::HashMap<String, (usize, usize)> = Default::default();
        let mut last_mention: std::collections::HashMap<String, usize> = Default::default();
        let mut last_revoke: std::collections::HashMap<String, (usize, usize)> = Default::default();
        let mut newest_revoke: std::collections::HashMap<String, (u32, usize)> = Default::default();
        for (i, event) in events.iter().enumerate() {
            match event {
                LogEvent::InputAccepted(input) if is_person_authored_input(input) => {
                    for record in &input.context_records {
                        let bundle_id = match record {
                            goat2_contracts::ComposerContextRecord::App {
                                app_bundle_id, ..
                            }
                            | goat2_contracts::ComposerContextRecord::Window {
                                app_bundle_id,
                                ..
                            } => app_bundle_id,
                            _ => continue,
                        };
                        if !bundle_id.is_empty() && !super::approvals::is_excluded(bundle_id) {
                            last_mention.insert(app_key(bundle_id), i);
                        }
                    }
                }
                LogEvent::RequestOpened(o)
                    if o.origin == Some(RequestOrigin::Engine)
                        && o.kind == RequestKind::Approval =>
                {
                    if o.code_cell_approval.is_none()
                        && let Some(app) = approval_app(o, thread)
                    {
                        asked.insert(&o.request_id, (i, app));
                    } else if let Some(app) = revoked_app(o, thread) {
                        let key = app_key(&app);
                        let n = attempt_number(&o.request_id, &revoke_request_base(thread, &app))
                            .unwrap_or(0);
                        if newest_revoke.get(&key).is_none_or(|(m, _)| n >= *m) {
                            newest_revoke.insert(key, (n, i));
                        }
                        revokes.insert(&o.request_id, (i, app));
                    }
                }
                LogEvent::RequestResolved(r) => {
                    if let Some((at, app)) = asked.remove(&r.request_id)
                        && r.outcome == RequestOutcome::AcceptForSession
                    {
                        last_allow.insert(app_key(&app), (at, i));
                    } else if let Some((rev_open, app)) = revokes.remove(&r.request_id)
                        && r.outcome == RequestOutcome::Withdrawn
                    {
                        last_revoke.insert(app_key(&app), (rev_open, i));
                    }
                }
                _ => {}
            }
        }
        let mut keep: Vec<bool> = retirable.iter().map(|retirable| !*retirable).collect();
        for (key, (opened, resolved)) in &last_allow {
            if last_revoke
                .get(key)
                .is_none_or(|(_, rev_res)| rev_res < resolved)
            {
                keep[*opened] = true;
                keep[*resolved] = true;
            }
        }
        for (key, mentioned) in &last_mention {
            if last_revoke
                .get(key)
                .is_none_or(|(_, rev_res)| rev_res < mentioned)
            {
                keep[*mentioned] = true;
            }
        }
        // Any retained person-authored input (e.g. a multi-app prompt kept for another unrevoked
        // app, or a non-retirable failed/pending run input) that mentions an app revoked later MUST
        // also keep that app's latest `Withdrawn` revoke pair so compaction can never resurrect a
        // revoked `@App`/`@Window` mention.
        let mut keep_revokes: Vec<(usize, usize)> = Vec::new();
        for (i, event) in events.iter().enumerate() {
            if !keep[i] {
                continue;
            }
            if let LogEvent::InputAccepted(input) = event
                && is_person_authored_input(input)
            {
                for record in &input.context_records {
                    let bundle_id = match record {
                        goat2_contracts::ComposerContextRecord::App { app_bundle_id, .. }
                        | goat2_contracts::ComposerContextRecord::Window {
                            app_bundle_id, ..
                        } => app_bundle_id,
                        _ => continue,
                    };
                    if !bundle_id.is_empty()
                        && !super::approvals::is_excluded(bundle_id)
                        && let Some(&(rev_open, rev_res)) = last_revoke.get(&app_key(bundle_id))
                        && rev_res > i
                    {
                        keep_revokes.push((rev_open, rev_res));
                    }
                }
            }
        }
        for (rev_open, rev_res) in keep_revokes {
            keep[rev_open] = true;
            keep[rev_res] = true;
        }
        for (_, opened) in newest_revoke.values() {
            keep[*opened] = true;
        }
        keep
    }
}

/// Why a revoke or a list could not be answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeskError {
    /// The host is gone (shutting down).
    Unavailable,
    NotFound,
    /// The log changed while the revoke was being written; nothing was written (retry).
    Conflict,
    Store(String),
}

impl HostDesk {
    pub fn attach(&self, host: &Host) {
        {
            let mut audit = self.audit.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(*audit, DeskAuditState::Unattached) {
                let mut lock = None;
                *audit = match super::audit_log::AuditLog::open_detailed_with_status(
                    &host.inner.opts.data_dir,
                    self.audit_status.clone(),
                    &mut lock,
                ) {
                    Ok(log) => DeskAuditState::Open(std::sync::Arc::new(log)),
                    Err(_) => DeskAuditState::Failed(host.inner.opts.data_dir.clone(), lock),
                };
            }
        }
        let _ = self.host.set(std::sync::Arc::downgrade(&host.inner));
    }

    #[cfg(all(test, unix))]
    pub(crate) fn open_test_audit_log(
        &self,
        dir: &std::path::Path,
        max_bytes: u64,
    ) -> std::io::Result<std::sync::Arc<super::audit_log::AuditLog>> {
        let log = std::sync::Arc::new(
            super::audit_log::AuditLog::open_with_limit_and_status(
                dir,
                max_bytes,
                self.audit_status.clone(),
                &mut None,
            )
            .map_err(|failure| failure.into_io_error())?,
        );
        *self.audit.lock().unwrap_or_else(|e| e.into_inner()) = DeskAuditState::Open(log.clone());
        Ok(log)
    }

    pub fn audit_failure(&self) -> Option<super::audit_log::AuditFailure> {
        self.audit_status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn audit_error_code(&self) -> Option<super::audit_log::AuditErrorCode> {
        self.audit_failure().map(|failure| failure.code)
    }

    pub fn audit_diagnostic(&self) -> Option<String> {
        self.audit_failure()
            .map(|failure| failure.diagnostic_message())
    }

    /// The apps a person always-allowed in `thread` and has not revoked (C5-47
    /// list_computer_use_apps). Blocking: reads the thread's log.
    pub fn always_allowed_apps(&self, thread: &ThreadId) -> Result<Vec<String>, DeskError> {
        let host = self.host().ok_or(DeskError::Unavailable)?;
        if host.store().card(thread).is_none() {
            return Err(DeskError::NotFound);
        }
        self.views
            .with_events(host.store().as_ref(), thread, |events| {
                always_allowed_apps_in(events.iter().copied(), thread)
            })
            .map_err(|e| DeskError::Store(e.to_string()))
    }

    /// A person revokes `app`'s Always allow in `thread` (C5-47 revoke_computer_use_app; UI
    /// clients only). Idempotent: an app that is not always-allowed writes nothing. Otherwise the
    /// revoke is recorded in the log (it holds across runs and restarts) and the running engine
    /// drops the app before its next call, Allow once of the current run included. Answers the
    /// list after the revoke. Blocking: reads and appends to the thread's log.
    pub fn revoke(&self, thread: &ThreadId, app: &str) -> Result<Vec<String>, DeskError> {
        // The log can move under a running thread (its run writes); try a few cursors.
        for _ in 0..5 {
            match self.revoke_at_cursor(thread, app) {
                Err(DeskError::Conflict) => continue,
                other => return other,
            }
        }
        Err(DeskError::Conflict)
    }

    /// Synchronously advances the live-frames state fence and wakes `LiveFramesHub`.
    pub fn bump_live_frames(&self) {
        if let Some(signal) = self.live_frames_signal.get() {
            signal.bump();
        }
    }

    fn queue_revocation(&self, thread: &ThreadId, app: &str) {
        let mut revoked = self.revoked.lock().unwrap_or_else(|e| e.into_inner());
        let entry_key = (thread.clone(), app_key(app));
        if revoked.len() >= 4096 && !revoked.contains_key(&entry_key) {
            revoked.clear();
            self.revoke_all
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        revoked.insert(entry_key, app.to_owned());
        drop(revoked);
        self.bump_live_frames();
    }

    fn revoke_at_cursor(&self, thread: &ThreadId, app: &str) -> Result<Vec<String>, DeskError> {
        let host = self.host().ok_or(DeskError::Unavailable)?;
        let card = host.store().card(thread).ok_or(DeskError::NotFound)?;
        let cursor = crate::store::card_cursor(&card);
        let key = app_key(app);
        // The app to revoke and its next revoke attempt, or the list when there is nothing to
        // revoke, from one read of the log.
        let (named, next_attempt, listed) = self
            .views
            .with_events(host.store().as_ref(), thread, |events| {
                let named = always_allowed_apps_in(events.iter().copied(), thread)
                    .into_iter()
                    .find(|a| app_key(a) == key)
                    .or_else(|| {
                        let active_run = host.runtime_of(thread).and_then(|rt| rt.active_run)?;
                        active_run_allowed_app(events.iter().copied(), thread, &active_run, app)
                    })
                    .or_else(|| mentioned_app_admitted_in(events.iter().copied(), thread, app));
                match named {
                    None => (
                        None,
                        0,
                        always_allowed_apps_in(events.iter().copied(), thread),
                    ),
                    Some(named) => {
                        let base = revoke_request_base(thread, &named);
                        let next = events
                            .iter()
                            .filter_map(|e| match e {
                                LogEvent::RequestOpened(o) => attempt_number(&o.request_id, &base),
                                _ => None,
                            })
                            .max()
                            .map_or(0, |n| n.saturating_add(1));
                        (Some(named), next, Vec::new())
                    }
                }
            })
            .map_err(|e| DeskError::Store(e.to_string()))?;
        let Some(named) = named else {
            self.queue_revocation(thread, app);
            return Ok(listed);
        };
        let base = revoke_request_base(thread, &named);
        let id = attempt_id(&base, next_attempt);
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: Some(ComputerUseApp { app: named.clone() }),
            opened_at: None,
            request_id: id.clone(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Approval,
            summary: clamp_summary(format!("{REVOKED_PREFIX}{named}")),
            context: Some(format!(
                "You revoked Always allow for {named} in this conversation. GOAT asks again before it uses {named}."
            )),
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        let resolved = goat2_contracts::RequestResolved {
            request_id: id,
            outcome: RequestOutcome::Withdrawn,
            option_id: None,
            text: Some(format!("Always allow revoked for {named}.")),
            answers: None,
        };
        match host.append_if(
            thread,
            &cursor,
            vec![
                LogEvent::RequestOpened(opened),
                LogEvent::RequestResolved(resolved),
            ],
        ) {
            Ok(Some(_)) => {
                // Queue AFTER the durable log append commits so a concurrent `approved()` cannot
                // drain this revocation before `append_if` lands and then re-read the pre-revoke
                // log to resurrect `AlwaysAllow` in memory.
                self.queue_revocation(thread, app);
            }
            Ok(None) => return Err(DeskError::Conflict),
            Err(e) => {
                tracing::warn!(target: "goat2_host::cua::desk", "revoke not recorded: {e}");
                return Err(DeskError::Store(e.to_string()));
            }
        }
        self.always_allowed_apps(thread)
    }

    /// Appends a resolved single-line audit record (`RequestOpened` + `RequestResolved`) to
    /// `thread`'s log when computer use is halted by an emergency stop. No open request is left
    /// behind, and the halted conversation immediately has a durable chronological history entry.
    pub fn record_emergency_stop(&self, thread: &ThreadId, reason: &str) {
        let Some(host) = self.host() else {
            return;
        };
        record_emergency_stop_on_host(&host, thread, reason);
    }
}

fn record_emergency_stop_on_host(host: &Host, thread: &ThreadId, reason: &str) {
    let normalized = if reason.trim().is_empty() {
        super::leases::EMERGENCY_STOP_ESC_REASON
    } else {
        reason.trim()
    };
    let summary = clamp_summary(normalized.to_owned());
    let id = RequestId::new(format!("cua_esc_stop_{}", uuid::Uuid::new_v4().simple()));
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        code_cell_approval: None,
        computer_use_app: None,
        opened_at: None,
        request_id: id.clone(),
        run_id: None,
        item_id: None,
        kind: RequestKind::Approval,
        summary,
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Engine),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    let resolved = goat2_contracts::RequestResolved {
        request_id: id,
        outcome: RequestOutcome::Withdrawn,
        option_id: None,
        text: Some(normalized.to_owned()),
        answers: None,
    };
    // Retry cursor conflicts briefly like `revoke` so a concurrent run append does not drop the
    // emergency-stop audit record.
    for _ in 0..5 {
        let Some(card) = host.store().card(thread) else {
            return;
        };
        let cursor = crate::store::card_cursor(&card);
        match host.append_if(
            thread,
            &cursor,
            vec![
                LogEvent::RequestOpened(opened.clone()),
                LogEvent::RequestResolved(resolved.clone()),
            ],
        ) {
            Ok(Some(_)) => return,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(
                    target: "goat2_host::cua::desk",
                    thread = %thread,
                    "emergency stop record not appended: {e}"
                );
                return;
            }
        }
    }
    tracing::warn!(
        target: "goat2_host::cua::desk",
        thread = %thread,
        "emergency stop record skipped after cursor conflicts"
    );
}

/// The requests' common id: one per thread, run and app. Attempt n, opened after an earlier
/// attempt closed without a decision, is the id with _n appended.
pub fn request_id(thread: &ThreadId, run: &RunId, app: &str) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[
            thread.as_str(),
            "cua.app_approval",
            run.as_str(),
            &app_key(app)
        ])
    ))
}

/// Deterministic request id for a per-run whole-desktop foreground control approval (S1-12).
/// Never auto-inherited across runs.
pub fn foreground_request_id(thread: &ThreadId, run: &RunId) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[thread.as_str(), "cua.foreground_approval", run.as_str()])
    ))
}

/// The "Paused, you used the screen" request's id: one per thread, run and pause (the pause's
/// start, wall ms). The cua_ prefix makes the actor close it with its run like an approval.
pub fn resume_request_id(thread: &ThreadId, run: &RunId, paused_at: i64) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[
            thread.as_str(),
            "cua.screen_resume",
            run.as_str(),
            &paused_at.to_string()
        ])
    ))
}

/// The "allow computer use" request's id (G36): one per thread and run. Deterministic, so the
/// screen dispatcher derives the needs_human handoff from a call's thread and run when the
/// engine refuses computer_use_permission_pending (agreed with P3-S, no port change).
pub fn permission_request_id(thread: &ThreadId, run: &RunId) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[thread.as_str(), "cua.permissions", run.as_str()])
    ))
}

/// The allow-computer-use request currently open for `thread`'s `run` among `open` (the
/// thread's open requests, e.g. its fold): the base id or a later attempt `<base>_<n>` (an
/// Accept that left the grants missing closes an attempt and the next call opens n+1). The
/// screen dispatcher's needs_human handoff names this one (P3-S G36 review P2).
pub fn open_permission_request<'a>(
    open: impl IntoIterator<Item = &'a RequestId>,
    thread: &ThreadId,
    run: &RunId,
) -> Option<RequestId> {
    let base = permission_request_id(thread, run);
    open.into_iter()
        .filter_map(|id| {
            let rest = id.as_str().strip_prefix(base.as_str())?;
            let n = if rest.is_empty() {
                0
            } else {
                rest.strip_prefix('_')?.parse::<u32>().ok()?
            };
            Some((n, id))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, id)| id.clone())
}

fn attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

/// The attempt number `n` when `id` is `base` (0) or `<base>_<n>`.
fn attempt_number(id: &RequestId, base: &RequestId) -> Option<u32> {
    let rest = id.as_str().strip_prefix(base.as_str())?;
    if rest.is_empty() {
        Some(0)
    } else {
        rest.strip_prefix('_')?.parse().ok()
    }
}

/// Whether `id` is `base` or one of its attempts `<base>_<n>`.
fn is_attempt_of(id: &RequestId, base: &RequestId) -> bool {
    attempt_number(id, base).is_some()
}

/// The base id of a person's revokes of `app`'s Always allow in `thread`; revoke n is
/// `<base>_<n>`. A revoke is an engine-origin, runless Approval request opened and resolved
/// Withdrawn in one append (an audit row in the conversation); only the desk writes
/// engine-origin requests, so an agent cannot forge or remove one.
pub fn revoke_request_base(thread: &ThreadId, app: &str) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[thread.as_str(), "cua.app_revoke", &app_key(app)])
    ))
}

const ASK_PREFIX: &str = "Allow GOAT to use ";
const REVOKED_PREFIX: &str = "Always allow revoked: ";

/// Validates `app` against C5-47's `ComputerUseApp` wire constraints (trimmed, 1..=256 UTF-16
/// code units, single plain line). Fails closed if the app name cannot be represented on the wire.
fn valid_computer_use_app(app: &str) -> Option<ComputerUseApp> {
    let candidate = ComputerUseApp {
        app: app.trim().to_owned(),
    };
    serde_json::to_value(&candidate).ok()?;
    Some(candidate)
}

/// Clamps a needs-you request summary to the contract's char limit; the exact app identity travels
/// in `RequestOpened.computer_use_app`, never in the summary.
fn clamp_summary(summary: String) -> String {
    let max = goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS;
    if summary.chars().count() <= max {
        summary
    } else {
        summary.chars().take(max).collect()
    }
}

/// The app a desk approval request names: scanned strictly from the structured `computer_use_app`
/// field (never the clamped summary), accepted only when the request's id matches the desk's
/// deterministic id for that app and the app is not excluded.
fn approval_app(o: &RequestOpened, thread: &ThreadId) -> Option<String> {
    let run = o.run_id.as_ref()?;
    let app = o.computer_use_app.as_ref()?.app.as_str();
    if super::approvals::is_excluded(app) {
        return None;
    }
    is_attempt_of(&o.request_id, &request_id(thread, run, app)).then(|| app.to_owned())
}

/// The app a desk revoke audit record names: runless, scanned strictly from `computer_use_app`,
/// accepted only when the request's id matches `revoke_request_base(thread, app)`.
fn revoked_app(o: &RequestOpened, thread: &ThreadId) -> Option<String> {
    if o.run_id.is_some() {
        return None;
    }
    let app = o.computer_use_app.as_ref()?.app.as_str();
    is_attempt_of(&o.request_id, &revoke_request_base(thread, app)).then(|| app.to_owned())
}

/// The apps a person always-allowed in `thread` and has not revoked since, deduplicated by
/// driver key, each with the name the person approved, sorted by app name (C5-47 invariant).
/// Scans structured `RequestOpened.computer_use_app` (never the clamped summary); a `Withdrawn`
/// revoke supersedes earlier `AcceptForSession` for that app. At most 256 (C5-47's bound); the
/// oldest go first before sorting.
pub fn always_allowed_apps_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
) -> Vec<String> {
    let mut asked: std::collections::HashMap<RequestId, String> = Default::default();
    let mut revokes: std::collections::HashMap<RequestId, String> = Default::default();
    let mut allowed: Vec<(String, String)> = Vec::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                // Code-cell CUA approvals (`goat_run`) are strictly per-request and can never
                // escalate into session-wide `AlwaysAllow`.
                if o.code_cell_approval.is_none()
                    && let Some(app) = approval_app(o, thread)
                {
                    asked.insert(o.request_id.clone(), app);
                } else if let Some(app) = revoked_app(o, thread) {
                    revokes.insert(o.request_id.clone(), app);
                }
            }
            LogEvent::RequestResolved(r) => {
                if let Some(app) = asked.remove(&r.request_id)
                    && r.outcome == RequestOutcome::AcceptForSession
                {
                    let key = app_key(&app);
                    allowed.retain(|(k, _)| *k != key);
                    allowed.push((key, app));
                } else if let Some(app) = revokes.remove(&r.request_id)
                    && r.outcome == RequestOutcome::Withdrawn
                {
                    let key = app_key(&app);
                    allowed.retain(|(k, _)| *k != key);
                }
            }
            _ => {}
        }
    }
    let skip = allowed.len().saturating_sub(256);
    let mut apps: Vec<String> = allowed.into_iter().skip(skip).map(|(_, app)| app).collect();
    apps.sort();
    apps
}

/// Whether `card` is a thread a person talks to directly: a top-level person thread or a bot's
/// own thread (main or member), never a child, worker or a bot's channel conversation (those
/// have a parent). Owner 2026-12-06 (IMG_3251): a person who asks their bot for Computer Use is
/// treated like one asking on their own thread; whether a given run was the person's is
/// [person_started_in]'s question.
pub fn person_facing_thread(card: &ThreadCard) -> bool {
    card.parent.is_none() && matches!(card.kind, ThreadKind::User | ThreadKind::Bot)
}

/// Whether an `InputAccepted` event was authored directly by a person in the web/mobile UI.
fn is_person_authored_input(i: &goat2_contracts::InputAccepted) -> bool {
    i.from == InputSource::User
        && i.kind.is_none()
        && i.created_by.as_ref().is_none_or(|a| *a == Actor::User)
        && i.sender_thread_id.is_none()
        && i.creation_source
            .as_ref()
            .is_none_or(|s| *s == CreationSource::Web || *s == CreationSource::Mobile)
}

/// Whether `run` of the thread `card` was started by a person (owner 2026-12-01: only such runs
/// inherit Always allow). Fails closed: the thread must be one a person talks to directly
/// ([person_facing_thread]), and every input in the run's run.started (at least one) must be an
/// input the person typed (InputSource::User, kind None, not created by an agent or the system,
/// not through MCP or a provider). A mixed batch containing any non-person input, or a run the
/// log does not show, is not person-started.
pub fn person_started_in<'a>(
    card: &ThreadCard,
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
) -> bool {
    if !person_facing_thread(card) {
        return false;
    }
    let mut person_inputs = std::collections::HashSet::new();
    let mut started = None;
    for event in events {
        match event {
            LogEvent::InputAccepted(i) if is_person_authored_input(i) => {
                person_inputs.insert(i.input_id.clone());
            }
            LogEvent::RunStarted(s) if s.run_id == *run => started = Some(s.input_ids.clone()),
            _ => {}
        }
    }
    started.is_some_and(|inputs| {
        !inputs.is_empty() && inputs.iter().all(|id| person_inputs.contains(id))
    })
}

/// Whether `events` (one thread's log) hold a person-authored `@App` or `@Window` mention naming
/// `app`, with no subsequent `Withdrawn` revoke of `app` on `thread` (#4443). Excluded apps,
/// non-person inputs (system/scheduled/agent/MCP), other apps, and other threads count for
/// nothing. Returns the canonical mentioned bundle id when admitted.
pub fn mentioned_app_admitted_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    app: &str,
) -> Option<String> {
    if super::approvals::is_excluded(app) {
        return None;
    }
    let key = app_key(app);
    let mut revokes = std::collections::HashSet::new();
    let mut admitted: Option<String> = None;
    for event in events {
        match event {
            LogEvent::InputAccepted(i) if is_person_authored_input(i) => {
                for record in &i.context_records {
                    let bundle_id = match record {
                        goat2_contracts::ComposerContextRecord::App { app_bundle_id, .. }
                        | goat2_contracts::ComposerContextRecord::Window {
                            app_bundle_id, ..
                        } => app_bundle_id,
                        _ => continue,
                    };
                    if !bundle_id.is_empty()
                        && !super::approvals::is_excluded(bundle_id)
                        && app_key(bundle_id) == key
                    {
                        admitted = Some(bundle_id.clone());
                    }
                }
            }
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if let Some(found) = revoked_app(o, thread)
                    && app_key(&found) == key
                {
                    revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r)
                if revokes.remove(&r.request_id) && r.outcome == RequestOutcome::Withdrawn =>
            {
                admitted = None;
            }
            _ => {}
        }
    }
    admitted
}

/// Whether `events` (one thread's log) hold a person's Always allow for `app`: an engine-origin
/// approval request whose id is this thread's request_id for `app` in its run (any attempt) and
/// whose structured `computer_use_app` names `app`, resolved `AcceptForSession`, with no
/// `Withdrawn` revoke of `app` after it. Excluded apps, agent-origin requests, other apps, other
/// threads and every other outcome count for nothing.
pub fn always_allowed_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    app: &str,
) -> bool {
    if super::approvals::is_excluded(app) {
        return false;
    }
    let key = app_key(app);
    let mut ours = std::collections::HashSet::new();
    let mut revokes = std::collections::HashSet::new();
    let mut allowed = false;
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if o.code_cell_approval.is_none()
                    && let Some(found) = approval_app(o, thread)
                    && app_key(&found) == key
                {
                    ours.insert(o.request_id.clone());
                } else if let Some(found) = revoked_app(o, thread)
                    && app_key(&found) == key
                {
                    revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r) => {
                if ours.remove(&r.request_id) && r.outcome == RequestOutcome::AcceptForSession {
                    allowed = true;
                } else if revokes.remove(&r.request_id) && r.outcome == RequestOutcome::Withdrawn {
                    allowed = false;
                }
            }
            _ => {}
        }
    }
    allowed
}

/// Whether a request is one of the desk's app approvals (any attempt); the actor closes them
/// with their run.
pub fn is_desk_request(id: &RequestId) -> bool {
    id.as_str().starts_with("cua_")
}

/// The person's approval outcome as an app answer; None decides nothing.
pub fn answer_of(outcome: &RequestOutcome) -> Option<AppAnswer> {
    match outcome {
        RequestOutcome::Accept => Some(AppAnswer::AllowOnce),
        RequestOutcome::AcceptForSession => Some(AppAnswer::AlwaysAllow),
        RequestOutcome::Decline => Some(AppAnswer::Deny),
        _ => None,
    }
}

impl HostDesk {
    /// Opens the request `base` (or its next attempt after one closed undecided, or after a
    /// same-run revoke when `revoke_base` is set) in the thread's active run, once.
    #[allow(clippy::too_many_arguments)]
    async fn open(
        &self,
        thread: &ThreadId,
        run: &RunId,
        base: &RequestId,
        revoke_base: Option<&RequestId>,
        computer_use_app: Option<ComputerUseApp>,
        summary: String,
        context: String,
    ) -> Result<(), ()> {
        self.open_with(
            thread,
            run,
            base,
            revoke_base,
            computer_use_app,
            summary,
            context,
            true,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn open_with(
        &self,
        thread: &ThreadId,
        run: &RunId,
        base: &RequestId,
        revoke_base: Option<&RequestId>,
        computer_use_app: Option<ComputerUseApp>,
        summary: String,
        context: String,
        accept_decides: bool,
    ) -> Result<(), ()> {
        let base = base.clone();
        let id = match self
            .state_with(thread, &base, revoke_base, accept_decides)
            .await?
        {
            RequestState::Open | RequestState::Decided(_) => return Ok(()),
            RequestState::None | RequestState::Closed => attempt_id(&base, 0),
            RequestState::ClosedAt(n) => attempt_id(&base, n + 1),
        };
        let host = self.host().ok_or(())?;
        // Only for the thread's active run (E2 P3): a request opened after the run ended would
        // outlive it. Engine calls come from screen cells, which run under the thread's run
        // fence, and finish_run takes that fence before closing the run's desk requests, so the
        // run cannot end between this check and the append on that path; the fence is not taken
        // here (the cell holds it).
        if host
            .runtime_of(thread)
            .and_then(|rt| rt.active_run)
            .as_ref()
            != Some(run)
        {
            return Err(());
        }
        let active_code_cell = if computer_use_app.is_some() {
            crate::mcp::code_run::current_active_code_cell()
        } else {
            None
        };
        let summary = clamp_summary(summary);
        let code_cell_approval = active_code_cell
            .as_ref()
            .map(|ctx| Box::new(host.code_cell_approval_for_request(thread, &id, ctx)));
        let (context, item) = if code_cell_approval.is_some() {
            let app_label = computer_use_app
                .as_ref()
                .map(|a| a.app.as_str())
                .unwrap_or("this app");
            let scoped_context = format!(
                "GOAT's computer use wants to read and control {app_label} for this conversation. Approve: this exact single call only. Decline: not in this run. Nothing is sent to {app_label} until you answer."
            );
            let now = crate::util::now_rfc3339();
            let item = goat2_contracts::TurnItem {
                id: goat2_contracts::ItemId::new(id.to_string()),
                thread_id: thread.clone(),
                run_id: Some(run.clone()),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 0,
                status: goat2_contracts::TurnItemStatus::Waiting,
                title: Some(summary.clone()),
                started_at: Some(now.clone()),
                completed_at: None,
                updated_at: now,
                body: goat2_contracts::TurnItemBody::ApprovalRequest {
                    request_id: id.clone(),
                    request_kind: goat2_contracts::ProviderRequestKind::Permission,
                    prompt: Some(summary.clone()),
                    reason: Some(scoped_context.clone()),
                    options: Some(vec![
                        goat2_contracts::ApprovalOption {
                            decision: goat2_contracts::ApprovalDecision::Accept,
                            label: "Approve".to_owned(),
                            warning: None,
                        },
                        goat2_contracts::ApprovalOption {
                            decision: goat2_contracts::ApprovalDecision::Decline,
                            label: "Decline".to_owned(),
                            warning: None,
                        },
                    ]),
                },
            };
            (scoped_context, Some(Box::new(item)))
        } else {
            (context, None)
        };
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app,
            opened_at: None,
            request_id: id,
            run_id: Some(run.clone()),
            item_id: None,
            kind: RequestKind::Approval,
            summary,
            context: Some(context),
            options: None,
            recommended: None,
            item,
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval,
        };
        host.append(thread, vec![LogEvent::RequestOpened(opened)])
            .map(|_| ())
            .map_err(|e| {
                tracing::warn!(target: "goat2_host::cua::desk", "app approval request not opened: {e}");
            })
    }

    fn host(&self) -> Option<Host> {
        let inner = self.host.get()?.upgrade()?;
        Some(Host { inner })
    }

    /// The latest attempt's state in the thread. Only a decision counts as an answer (a cancel,
    /// expiry or withdrawal decides nothing, whatever option it carries: 5a review P1); a closed
    /// attempt without one (or an app approval superseded by a revoke) lets the next call open
    /// attempt n+1.
    async fn state(
        &self,
        thread: &ThreadId,
        base: &RequestId,
        revoke_base: Option<&RequestId>,
    ) -> Result<RequestState, ()> {
        self.state_with(thread, base, revoke_base, true).await
    }

    /// [HostDesk::state]; with `accept_decides` false an Accept closes the attempt without a
    /// decision (G36 permission request: "done, check again"; the next call asks again while the
    /// grants are still missing; H2+H3 review P2-1), and only a Decline decides.
    async fn state_with(
        &self,
        thread: &ThreadId,
        base: &RequestId,
        revoke_base: Option<&RequestId>,
        accept_decides: bool,
    ) -> Result<RequestState, ()> {
        let host = self.host().ok_or(())?;
        let thread = thread.clone();
        let base = base.clone();
        let revoke_base = revoke_base.cloned();
        let views = self.views.clone();
        tokio::task::spawn_blocking(move || {
            views
                .with_events(host.store().as_ref(), &thread, |events| {
                    request_state_in(
                        events.iter().copied(),
                        &base,
                        revoke_base.as_ref(),
                        accept_decides,
                    )
                })
                .map_err(|_| ())
        })
        .await
        .map_err(|_| ())?
    }
}

/// The latest attempt's state for `base` in `events`. Only engine-origin approval requests count.
/// When `revoke_base` is given (app approvals), an engine-origin runless revoke resolved
/// `Withdrawn` after an `AllowOnce` or `AlwaysAllow` decision invalidates that decision (yielding
/// `ClosedAt(n)` so `answer` returns `None` and `ask` opens attempt `n + 1`). A `Deny` holds for
/// the rest of the run even after a revoke.
fn request_state_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    base: &RequestId,
    revoke_base: Option<&RequestId>,
    accept_decides: bool,
) -> RequestState {
    let mut latest: Option<(u32, RequestState, bool)> = None;
    let mut open_revokes = std::collections::HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if let Some(n) = attempt_number(&o.request_id, base)
                    && latest.as_ref().is_none_or(|(m, _, _)| n >= *m)
                {
                    latest = Some((n, RequestState::Open, o.code_cell_approval.is_some()));
                } else if let Some(revoke) = revoke_base
                    && o.run_id.is_none()
                    && o.computer_use_app.is_some()
                    && is_attempt_of(&o.request_id, revoke)
                {
                    open_revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r) => {
                if let Some(n) = attempt_number(&r.request_id, base)
                    && let Some((_, _, is_code_cell)) = latest
                        .as_ref()
                        .filter(|(m, state, _)| *m == n && matches!(state, RequestState::Open))
                {
                    let is_code_cell = *is_code_cell;
                    // Disallow `AcceptForSession` escalation on `goat_run` code-cell approvals.
                    let decided = if is_code_cell && r.outcome == RequestOutcome::AcceptForSession {
                        None
                    } else {
                        answer_of(&r.outcome).filter(|a| accept_decides || *a == AppAnswer::Deny)
                    };
                    latest = Some((
                        n,
                        match decided {
                            Some(answer) => RequestState::Decided(answer),
                            None => RequestState::Closed,
                        },
                        is_code_cell,
                    ));
                } else if open_revokes.remove(&r.request_id)
                    && r.outcome == RequestOutcome::Withdrawn
                    && let Some((
                        n,
                        RequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow),
                        is_code_cell,
                    )) = &latest
                {
                    latest = Some((*n, RequestState::Closed, *is_code_cell));
                }
            }
            _ => {}
        }
    }
    match latest {
        None => RequestState::None,
        Some((n, state, _)) => match state {
            RequestState::Closed => RequestState::ClosedAt(n),
            other => other,
        },
    }
}

/// If `run` currently has an unrevoked `AllowOnce` or `AlwaysAllow` decision for `app` in
/// `events`, returns the exact card-approved app name from that run's approval request. Used by
/// `revoke_at_cursor` so revoking a same-run `AllowOnce` (even without an earlier `AlwaysAllow`)
/// writes a durable `Withdrawn` revoke record instead of allowing `desk.answer()` to resurrect it.
fn active_run_allowed_app<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    run: &RunId,
    app: &str,
) -> Option<String> {
    let base = request_id(thread, run, app);
    let revoke_base = revoke_request_base(thread, app);
    let mut latest_name: Option<(u32, String)> = None;
    let collected: Vec<&'a LogEvent> = events.into_iter().collect();
    if !matches!(
        request_state_in(collected.iter().copied(), &base, Some(&revoke_base), true),
        RequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow)
    ) {
        return None;
    }
    for event in collected {
        if let LogEvent::RequestOpened(o) = event
            && o.origin == Some(RequestOrigin::Engine)
            && o.kind == RequestKind::Approval
            && let Some(n) = attempt_number(&o.request_id, &base)
            && let Some(found) = approval_app(o, thread)
            && latest_name.as_ref().is_none_or(|(m, _)| n >= *m)
        {
            latest_name = Some((n, found));
        }
    }
    latest_name.map(|(_, name)| name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestState {
    None,
    Open,
    Decided(AppAnswer),
    Closed,
    /// The latest attempt (n) closed without a decision (or was invalidated by a revoke).
    ClosedAt(u32),
}

#[async_trait]
impl ApprovalDesk for HostDesk {
    fn audit(&self, record: &super::audit_log::Record) -> std::io::Result<()> {
        #[cfg(test)]
        if let Some(tx) = self
            .on_audit_enter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = tx.send(());
        }
        let log = {
            let mut audit = self.audit.lock().unwrap_or_else(|e| e.into_inner());
            match &mut *audit {
                DeskAuditState::Unattached => return Ok(()),
                DeskAuditState::Open(log) => log.clone(),
                DeskAuditState::Failed(dir, lock) => {
                    let dir = dir.clone();
                    let mut lock = lock.take();
                    match super::audit_log::AuditLog::open_detailed_with_status(
                        &dir,
                        self.audit_status.clone(),
                        &mut lock,
                    ) {
                        Ok(log) => {
                            let log = std::sync::Arc::new(log);
                            *audit = DeskAuditState::Open(log.clone());
                            log
                        }
                        Err(failure) => {
                            *audit = DeskAuditState::Failed(dir, lock);
                            return Err(failure.into_io_error());
                        }
                    }
                }
            }
        };
        log.append(record)
    }

    fn audit_error_code(&self) -> Option<super::audit_log::AuditErrorCode> {
        HostDesk::audit_error_code(self)
    }

    async fn plan_mode(&self, thread: &ThreadId) -> bool {
        self.host()
            .is_some_and(|host| host.is_thread_in_plan_mode(thread))
    }

    async fn full_access(&self, thread: &ThreadId) -> bool {
        self.host().is_some_and(|host| {
            !host.is_thread_in_plan_mode(thread)
                && host.store().card(thread).is_some_and(|card| {
                    card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
                        && person_facing_thread(&card)
                })
        })
    }

    async fn ask(&self, thread: &ThreadId, run: &RunId, app: &str) -> Result<(), ()> {
        let Some(cua_app) = valid_computer_use_app(app) else {
            return Err(());
        };
        let app_name = cua_app.app.clone();
        let revoke_base = revoke_request_base(thread, &app_name);
        self.open(
            thread,
            run,
            &request_id(thread, run, &app_name),
            Some(&revoke_base),
            Some(cua_app),
            format!("{ASK_PREFIX}{app_name}?"),
            format!(
                "GOAT's computer use wants to read and control {app_name} for this conversation. Approve: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run. Nothing is sent to {app_name} until you answer."
            ),
        )
        .await
    }

    async fn answer(&self, thread: &ThreadId, run: &RunId, app: &str) -> Option<AppAnswer> {
        let revoke_base = revoke_request_base(thread, app);
        match self
            .state(thread, &request_id(thread, run, app), Some(&revoke_base))
            .await
        {
            Ok(RequestState::Decided(answer)) => Some(answer),
            _ => None,
        }
    }

    async fn foreground_allowed(&self, thread: &ThreadId, run: &RunId) -> bool {
        matches!(
            self.state(thread, &foreground_request_id(thread, run), None)
                .await,
            Ok(RequestState::Decided(
                AppAnswer::AllowOnce | AppAnswer::AlwaysAllow
            ))
        )
    }

    async fn foreground_denied(&self, thread: &ThreadId, run: &RunId) -> bool {
        matches!(
            self.state(thread, &foreground_request_id(thread, run), None)
                .await,
            Ok(RequestState::Decided(AppAnswer::Deny))
        )
    }

    async fn thread_mentioned_app(&self, thread: &ThreadId, app: &str) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        let thread = thread.clone();
        let app = app.to_owned();
        let views = self.views.clone();
        tokio::task::spawn_blocking(move || {
            views
                .with_events(host.store().as_ref(), &thread, |events| {
                    mentioned_app_admitted_in(events.iter().copied(), &thread, &app).is_some()
                })
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false)
    }

    /// Stop or the run's end: the thread has no active run (a host that is gone counts as none).
    async fn run_active(&self, thread: &ThreadId) -> bool {
        self.host()
            .and_then(|host| host.runtime_of(thread))
            .and_then(|rt| rt.active_run)
            .is_some()
    }

    async fn always_allowed(&self, thread: &ThreadId, app: &str) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        let thread = thread.clone();
        let app = app.to_owned();
        let views = self.views.clone();
        tokio::task::spawn_blocking(move || {
            views
                .with_events(host.store().as_ref(), &thread, |events| {
                    always_allowed_in(events.iter().copied(), &thread, &app)
                })
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false)
    }

    async fn person_started(&self, thread: &ThreadId, run: &RunId) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        let thread = thread.clone();
        let run = run.clone();
        let views = self.views.clone();
        tokio::task::spawn_blocking(move || {
            let Some(card) = host.store().card(&thread) else {
                return false;
            };
            views
                .with_events(host.store().as_ref(), &thread, |events| {
                    person_started_in(&card, events.iter().copied(), &run)
                })
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false)
    }

    fn take_revocations(&self) -> Vec<(ThreadId, String)> {
        std::mem::take(&mut *self.revoked.lock().unwrap_or_else(|e| e.into_inner()))
            .into_iter()
            .map(|((thread, _), app)| (thread, app))
            .collect()
    }

    fn take_revoke_all(&self) -> bool {
        self.revoke_all
            .swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    fn is_revoked_pending(&self, thread: &ThreadId, app: &str) -> bool {
        if self.revoke_all.load(std::sync::atomic::Ordering::SeqCst) {
            return true;
        }
        let key = (thread.clone(), app_key(app));
        self.revoked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&key)
    }

    fn set_live_frames_signal(&self, signal: std::sync::Arc<super::live_frames::LiveStateSignal>) {
        let _ = self.live_frames_signal.set(signal);
    }

    async fn ask_permissions(
        &self,
        thread: &ThreadId,
        run: &RunId,
        grantee: &str,
        missing: &[&'static str],
    ) -> Result<(), ()> {
        let names: Vec<&str> = missing
            .iter()
            .map(|m| match *m {
                "accessibility" => "Accessibility",
                _ => "Screen & System Audio Recording",
            })
            .collect();
        self.open_with(
            thread,
            run,
            &permission_request_id(thread, run),
            None,
            None,
            format!("Allow {grantee} to control apps"),
            format!(
                "GOAT's computer use needs {} for {grantee}. macOS shows its own prompt; or open System Settings > Privacy & Security > {}, turn on {grantee} (drag it into the list with + if it is not there). If it is already on but GOAT still asks, remove it with - and add it again (a rebuilt Dev helper is a new app to macOS). GOAT goes on by itself once it is allowed. Decline: no computer use in this run.",
                names.join(" and "),
                names.join(" and "),
            ),
            false,
        )
        .await
    }

    async fn permissions_declined(&self, thread: &ThreadId, run: &RunId) -> bool {
        matches!(
            self.state_with(thread, &permission_request_id(thread, run), None, false)
                .await,
            Ok(RequestState::Decided(AppAnswer::Deny))
        )
    }

    async fn close_permissions(&self, thread: &ThreadId, run: &RunId) {
        let base = permission_request_id(thread, run);
        let Some(host) = self.host() else {
            return;
        };
        // Only while it is still open, and only if nothing was written in between (a person's
        // Decline landing first must stand: H2+H3 review P2-2): the card cursor first, then the
        // fold's open requests, then an append that holds only at that cursor.
        let Some(card) = host.store().card(thread) else {
            return;
        };
        let cursor = crate::store::card_cursor(&card);
        let attempt = |id: &RequestId| {
            id.as_str() == base.as_str()
                || id
                    .as_str()
                    .strip_prefix(base.as_str())
                    .and_then(|rest| rest.strip_prefix('_'))
                    .is_some_and(|n| n.parse::<u32>().is_ok())
        };
        let Some(open) = host
            .store()
            .fold(thread)
            .and_then(|f| f.open_requests.into_iter().find(|r| attempt(&r.request_id)))
        else {
            return;
        };
        let resolved = goat2_contracts::RequestResolved {
            request_id: open.request_id,
            outcome: RequestOutcome::Withdrawn,
            option_id: None,
            text: Some("Computer use is allowed now.".into()),
            answers: None,
        };
        if let Err(e) = host.append_if(thread, &cursor, vec![LogEvent::RequestResolved(resolved)]) {
            tracing::warn!(target: "goat2_host::cua::desk", "permission request not closed: {e}");
        }
    }

    async fn ask_resume(&self, thread: &ThreadId, run: &RunId, paused_at: i64) -> Result<(), ()> {
        self.open(
            thread,
            run,
            &resume_request_id(thread, run, paused_at),
            None,
            None,
            "Paused, you used the screen".to_owned(),
            "GOAT's computer use stopped sending input to apps when you used the mouse or keyboard. Approve to resume it (for every conversation using the screen); Decline keeps it paused.".to_owned(),
        )
        .await
    }

    /// Resume is the person's Approve (or Always allow) on that request; Decline keeps the pause.
    async fn resumed(&self, thread: &ThreadId, run: &RunId, paused_at: i64) -> bool {
        matches!(
            self.state(thread, &resume_request_id(thread, run, paused_at), None)
                .await,
            Ok(RequestState::Decided(
                AppAnswer::AllowOnce | AppAnswer::AlwaysAllow
            ))
        )
    }

    async fn record_emergency_stop(&self, thread: &ThreadId, reason: &str) {
        let Some(host) = self.host() else {
            return;
        };
        let thread = thread.clone();
        let reason = reason.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            record_emergency_stop_on_host(&host, &thread, &reason);
        })
        .await;
    }

    fn thread_label(&self, thread: &ThreadId) -> Option<String> {
        let card = self.host()?.store().card(thread)?;
        let title = card.title.trim();
        (!title.is_empty()).then(|| title.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person_input(id: &str) -> LogEvent {
        LogEvent::InputAccepted(
            serde_json::from_value(serde_json::json!({
                "inputId": id, "from": InputSource::User, "mode": "followup", "text": "x", "clientRequestId": id,
            }))
            .unwrap(),
        )
    }

    fn run_started(run: &str, input: &str) -> LogEvent {
        LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: RunId::new(run),
            input_ids: vec![goat2_contracts::InputId::new(input)],
            generation: 1,
            engine_ref: None,
        })
    }

    fn run_finished(run: &str) -> LogEvent {
        LogEvent::RunFinished(goat2_contracts::RunFinished {
            run_id: RunId::new(run),
            outcome: goat2_contracts::RunOutcome::Completed,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        })
    }

    /// One finished person run that asked for `app` and got `outcome`.
    fn app_run(t: &ThreadId, n: usize, app: &str, outcome: RequestOutcome) -> Vec<LogEvent> {
        let (run, input) = (format!("run_{n}"), format!("in_{n}"));
        let ask = request_id(t, &RunId::new(run.as_str()), app);
        vec![
            person_input(&input),
            run_started(&run, &input),
            opened_app(ask.clone(), Some(run.as_str()), RequestOrigin::Engine, app),
            resolved(ask, outcome),
            run_finished(&run),
        ]
    }

    const APPS: [&str; 4] = [
        "com.apple.Keynote",
        "com.apple.Pages",
        "com.apple.Numbers",
        "com.apple.Notes",
    ];

    /// P1-03.7 (c) review P2: thousands of finished runs asking for apps (with Always allow and
    /// revokes among them) keep a bounded desk view (it used to keep every run start and request).
    #[tokio::test]
    async fn a_long_thread_keeps_the_desk_view_bounded() {
        use crate::store::ThreadStore;
        use crate::test_store::created;
        let dir = tempfile::tempdir().unwrap();
        let (_host, counting, desk) = counted_desk(dir.path());
        let t = ThreadId::new("thr_desk_bounded");
        counting.create(&t, created()).unwrap();
        for chunk in 0..12 {
            let mut events = Vec::new();
            for n in chunk * 250..(chunk + 1) * 250 {
                let outcome = if n % 50 == 0 {
                    RequestOutcome::AcceptForSession
                } else {
                    RequestOutcome::Accept
                };
                events.extend(app_run(&t, n, APPS[n % APPS.len()], outcome));
            }
            counting.append(&t, events).unwrap();
            let app = APPS[chunk % APPS.len()];
            if desk.always_allowed(&t, app).await {
                desk.revoke(&t, app).unwrap();
            }
        }
        let (held, room) = desk.views.retained(&t);
        assert!(
            held <= 2 * crate::gate_log::COMPACT_AT && room <= 4 * crate::gate_log::COMPACT_AT,
            "the desk view holds {held} entries in room for {room} after 3,000 runs"
        );
    }

    /// Review P2: Always allow for thousands of distinct apps (some revoked) is more state than a
    /// desk view may keep; the view stays within [crate::gate_log::MAX_HELD] between calls and
    /// every answer is the whole log's.
    #[tokio::test]
    async fn a_desk_view_with_thousands_of_apps_stays_bounded_and_answers_as_the_whole_log() {
        use crate::store::ThreadStore;
        use crate::test_store::created;
        let dir = tempfile::tempdir().unwrap();
        let (_host, counting, desk) = counted_desk(dir.path());
        let t = ThreadId::new("thr_desk_apps");
        counting.create(&t, created()).unwrap();
        let app = |n: usize| format!("com.example.app{n}");
        for chunk in 0..12 {
            let mut events = Vec::new();
            for n in chunk * 250..(chunk + 1) * 250 {
                events.extend(app_run(&t, n, &app(n), RequestOutcome::AcceptForSession));
            }
            counting.append(&t, events).unwrap();
            desk.revoke(&t, &app(chunk * 250)).unwrap();
            let (held, room) = desk.views.retained(&t);
            assert!(
                held <= crate::gate_log::MAX_HELD && room <= 2 * crate::gate_log::MAX_HELD,
                "after {} runs the desk view holds {held} entries in room for {room}",
                (chunk + 1) * 250
            );
        }
        let whole = counting.read_after(&t, 0).unwrap();
        let events = || whole.iter().map(|l| &l.event);
        let listed = desk.always_allowed_apps(&t).unwrap();
        assert_eq!(listed, always_allowed_apps_in(events(), &t));
        assert_eq!(listed.len(), 256, "the list keeps C5-47's bound");
        for n in [0, 1, 250, 251, 2_999] {
            assert_eq!(
                desk.always_allowed(&t, &app(n)).await,
                always_allowed_in(events(), &t, &app(n)),
                "{}",
                app(n)
            );
        }
        assert!(!desk.always_allowed(&t, &app(250)).await, "revoked");
        assert!(desk.always_allowed(&t, &app(251)).await);
        let (held, _) = desk.views.retained(&t);
        assert!(held <= crate::gate_log::MAX_HELD);
    }

    /// The compacted desk view answers as the whole log: the apps list, each app's Always allow,
    /// the live run's answers and the next revoke's attempt number.
    #[tokio::test]
    async fn a_compacted_desk_view_decides_as_the_whole_log() {
        use crate::store::ThreadStore;
        use crate::test_store::created;
        let dir = tempfile::tempdir().unwrap();
        let (_host, counting, desk) = counted_desk(dir.path());
        let t = ThreadId::new("thr_desk_same");
        counting.create(&t, created()).unwrap();
        let mut n = 0usize;
        let mut runs = |count: usize, outcome: &dyn Fn(usize) -> (usize, RequestOutcome)| {
            let mut events = Vec::new();
            for _ in 0..count {
                let (app, result) = outcome(n);
                events.extend(app_run(&t, n, APPS[app], result));
                n += 1;
            }
            events
        };
        // Keynote: allowed, revoked, allowed again; Pages: allowed; Numbers: allowed then revoked.
        counting
            .append(&t, runs(1, &|_| (0, RequestOutcome::AcceptForSession)))
            .unwrap();
        counting
            .append(&t, runs(1, &|_| (1, RequestOutcome::AcceptForSession)))
            .unwrap();
        counting
            .append(&t, runs(1, &|_| (2, RequestOutcome::AcceptForSession)))
            .unwrap();
        desk.revoke(&t, APPS[0]).unwrap();
        desk.revoke(&t, APPS[2]).unwrap();
        for _ in 0..4 {
            let events = runs(300, &|n| {
                (
                    n % APPS.len(),
                    if n % 2 == 0 {
                        RequestOutcome::Accept
                    } else {
                        RequestOutcome::Decline
                    },
                )
            });
            counting.append(&t, events).unwrap();
            let _ = desk.always_allowed(&t, APPS[3]).await;
        }
        counting
            .append(&t, runs(1, &|_| (0, RequestOutcome::AcceptForSession)))
            .unwrap();
        let live = RunId::new("run_live");
        let denied = request_id(&t, &live, APPS[3]);
        counting
            .append(
                &t,
                vec![
                    person_input("in_live"),
                    run_started("run_live", "in_live"),
                    opened_app(
                        denied.clone(),
                        Some("run_live"),
                        RequestOrigin::Engine,
                        APPS[3],
                    ),
                    resolved(denied, RequestOutcome::Decline),
                ],
            )
            .unwrap();

        let whole = counting.read_after(&t, 0).unwrap();
        let events = || whole.iter().map(|l| &l.event);
        assert_eq!(
            desk.always_allowed_apps(&t).unwrap(),
            always_allowed_apps_in(events(), &t)
        );
        assert_eq!(
            always_allowed_apps_in(events(), &t),
            vec![APPS[0].to_owned(), APPS[1].to_owned()]
        );
        for app in APPS {
            assert_eq!(
                desk.always_allowed(&t, app).await,
                always_allowed_in(events(), &t, app),
                "{app}"
            );
            let expected = match request_state_in(
                events(),
                &request_id(&t, &live, app),
                Some(&revoke_request_base(&t, app)),
                true,
            ) {
                RequestState::Decided(answer) => Some(answer),
                _ => None,
            };
            assert_eq!(desk.answer(&t, &live, app).await, expected, "{app}");
        }
        assert_eq!(desk.answer(&t, &live, APPS[3]).await, Some(AppAnswer::Deny));
        let (held, _) = desk.views.retained(&t);
        assert!(
            held < whole.len() / 4,
            "the desk view holds {held} of {} lines",
            whole.len()
        );

        // The next revoke follows the newest revoke attempt the whole log holds.
        let base = revoke_request_base(&t, APPS[0]);
        let next = events()
            .filter_map(|e| match e {
                LogEvent::RequestOpened(o) => attempt_number(&o.request_id, &base),
                _ => None,
            })
            .max()
            .map_or(0, |n| n + 1);
        desk.revoke(&t, APPS[0]).unwrap();
        let after = counting.read_after(&t, 0).unwrap();
        let written = after.iter().rev().find_map(|l| match &l.event {
            LogEvent::RequestOpened(o) if is_attempt_of(&o.request_id, &base) => {
                Some(o.request_id.clone())
            }
            _ => None,
        });
        assert_eq!(written, Some(attempt_id(&base, next)));
    }

    /// A host with lane A's counting store and the desk attached.
    fn counted_desk(
        dir: &std::path::Path,
    ) -> (Host, std::sync::Arc<crate::test_store::Counting>, HostDesk) {
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        let counting = std::sync::Arc::new(crate::test_store::Counting::open(dir));
        let host = Host::open(
            HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
            counting.clone(),
            std::sync::Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        let desk = HostDesk::default();
        desk.attach(&host);
        (host, counting, desk)
    }

    fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }

    /// P1-03.7 (c): a computer-use call (desk.answer runs on every app call in full-access mode)
    /// reads the lines written since the previous call, never the whole log again.
    #[tokio::test]
    async fn a_repeated_desk_answer_reads_only_the_new_lines() {
        use crate::store::ThreadStore;
        use crate::test_store::{created, filler};
        let dir = tempfile::tempdir().unwrap();
        let (_host, counting, desk) = counted_desk(dir.path());
        let t = ThreadId::new("thr_desk_lines");
        let run = RunId::new("run_desk_lines");
        let app = "com.apple.TextEdit";
        counting.create(&t, created()).unwrap();
        for chunk in filler(2_000).chunks(200) {
            counting.append(&t, chunk.to_vec()).unwrap();
        }
        let ask = request_id(&t, &run, app);
        counting
            .append(
                &t,
                vec![
                    opened_app(ask.clone(), Some(run.as_str()), RequestOrigin::Engine, app),
                    resolved(ask, RequestOutcome::Accept),
                ],
            )
            .unwrap();
        assert_eq!(desk.answer(&t, &run, app).await, Some(AppAnswer::AllowOnce));
        for round in 0..3 {
            counting.append(&t, filler(2)).unwrap();
            counting.take_read();
            assert_eq!(desk.answer(&t, &run, app).await, Some(AppAnswer::AllowOnce));
            assert!(!desk.always_allowed(&t, app).await);
            let read = counting.take_read();
            assert!(
                read <= 16,
                "call {round} after the first read {read} log lines of a 2,000-line thread"
            );
        }
    }

    /// Coordinator condition for the desk view: the thread deleted and restored from a snapshot
    /// without the person's Always allow between the read and the decision; the decision must come
    /// from the restored log.
    #[tokio::test]
    async fn a_restore_between_the_desk_read_and_its_decision_is_read_again() {
        use crate::store::{LaneAStore, ThreadStore};
        use crate::test_store::{created, filler};
        let dir = tempfile::tempdir().unwrap();
        let (_host, counting, desk) = counted_desk(dir.path());
        let t = ThreadId::new("thr_desk_restore");
        let run = RunId::new("run_desk_restore");
        let app = "com.apple.Keynote";
        counting.create(&t, created()).unwrap();
        counting.append(&t, filler(20)).unwrap();
        let ask = request_id(&t, &run, app);
        counting
            .append(
                &t,
                vec![opened_app(
                    ask.clone(),
                    Some(run.as_str()),
                    RequestOrigin::Engine,
                    app,
                )],
            )
            .unwrap();
        let threads = dir.path().join("threads");
        let staged = threads.join(".restore-staging-desk");
        copy_tree(&threads.join(t.as_str()), &staged);
        counting
            .append(&t, vec![resolved(ask, RequestOutcome::AcceptForSession)])
            .unwrap();
        assert!(desk.always_allowed(&t, app).await);
        assert_eq!(
            desk.answer(&t, &run, app).await,
            Some(AppAnswer::AlwaysAllow)
        );

        let (id, staged_dir) = (t.clone(), staged.clone());
        *counting.after_read.lock().unwrap() = Some(Box::new(move |inner: &LaneAStore| {
            inner.delete(&id).unwrap();
            inner.restore_from_staged_dir(&id, &staged_dir).unwrap();
        }));
        assert!(
            !desk.always_allowed(&t, app).await,
            "an Always allow read before a restore is never used"
        );
        assert!(
            counting.after_read.lock().unwrap().is_none(),
            "the restore ran"
        );
        assert_eq!(desk.answer(&t, &run, app).await, None);
    }

    /// The desk view widens access only from what it read, and a revoke or a deny written after
    /// its last read counts at once.
    #[tokio::test]
    async fn a_revoke_and_a_deny_after_the_desk_view_is_warm_count() {
        use crate::store::ThreadStore;
        use crate::test_store::{created, filler};
        let dir = tempfile::tempdir().unwrap();
        let (_host, counting, desk) = counted_desk(dir.path());
        let t = ThreadId::new("thr_desk_revoke");
        let run = RunId::new("run_desk_revoke");
        let app = "com.apple.Numbers";
        counting.create(&t, created()).unwrap();
        counting.append(&t, filler(20)).unwrap();
        let ask = request_id(&t, &run, app);
        counting
            .append(
                &t,
                vec![
                    opened_app(ask.clone(), Some(run.as_str()), RequestOrigin::Engine, app),
                    resolved(ask, RequestOutcome::AcceptForSession),
                ],
            )
            .unwrap();
        assert!(desk.always_allowed(&t, app).await);
        assert_eq!(desk.always_allowed_apps(&t).unwrap(), vec![app.to_owned()]);
        assert_eq!(desk.revoke(&t, app).unwrap(), Vec::<String>::new());
        assert!(!desk.always_allowed(&t, app).await);
        assert_eq!(desk.answer(&t, &run, app).await, None);

        let later = RunId::new("run_desk_revoke_2");
        assert_eq!(desk.answer(&t, &later, app).await, None);
        let ask = request_id(&t, &later, app);
        counting
            .append(
                &t,
                vec![
                    opened_app(
                        ask.clone(),
                        Some(later.as_str()),
                        RequestOrigin::Engine,
                        app,
                    ),
                    resolved(ask, RequestOutcome::Decline),
                ],
            )
            .unwrap();
        assert_eq!(desk.answer(&t, &later, app).await, Some(AppAnswer::Deny));
    }

    #[tokio::test]
    async fn attach_with_unopenable_audit_fails_closed() {
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("computer-audit.jsonl")).unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let desk = Arc::new(HostDesk::default());
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.cua_desk = Some(desk.clone());
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let engine = super::super::engine::CuaAppEngine::new(None, None, desk.clone());
        assert_eq!(
            host.cua_activity_state().audit_error,
            Some(super::super::audit_log::AuditErrorCode::AuditOpenFailed)
        );
        assert_eq!(
            engine.cua_activity_state().audit_error,
            Some(super::super::audit_log::AuditErrorCode::AuditOpenFailed)
        );
        let perms = host.read_computer_use_permissions().await;
        let diag = perms
            .diagnostic_reason
            .as_deref()
            .expect("audit open failure must surface in computer-use status");
        assert!(diag.contains("audit_open_failed"), "diag: {diag}");
        let ctx = AppCallCtx {
            thread: ThreadId::new("thread"),
            run_id: RunId::new("run"),
            turn_id: "turn".into(),
            cell_id: "cell".into(),
            call_id: 1,
            binding: None,
            target_ref: None,
            binding_hints: Default::default(),
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(1),
        };
        let error = engine
            .call(ctx.clone(), AppMethod::LaunchApp, serde_json::json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "computer_audit_unavailable");
        assert!(error.nothing_sent());
        // The failed desk still owns the audit directory: its retry reuses the lock it holds, so a
        // child process that inherited a released lock can never block the host's own reopen.
        let other = super::super::audit_log::AuditLog::open_detailed(dir.path())
            .err()
            .expect("a second writer must be refused while the desk owns the audit directory");
        assert_eq!(
            (other.operation, other.io_kind),
            ("lock", std::io::ErrorKind::WouldBlock)
        );

        // Repairing the directory lets the next audited call open the log without a host restart
        // and clears both CUA status surfaces.
        let mut events = engine.watch_cua_activity();
        assert_eq!(
            events.borrow_and_update().audit_error,
            Some(super::super::audit_log::AuditErrorCode::AuditOpenFailed)
        );
        std::fs::remove_dir(dir.path().join("computer-audit.jsonl")).unwrap();
        let recovered = engine
            .call(ctx, AppMethod::LaunchApp, serde_json::json!({}))
            .await
            .unwrap_err();
        assert_eq!(recovered.code(), "invalid_argument");
        assert!(events.has_changed().unwrap());
        assert_eq!(events.borrow_and_update().audit_error, None);
        assert_eq!(host.cua_activity_state().audit_error, None);
        assert_eq!(engine.cua_activity_state().audit_error, None);
        let perms_after = host.read_computer_use_permissions().await;
        if let Some(diag) = perms_after.diagnostic_reason.as_deref() {
            assert!(
                !diag.contains("audit_open_failed") && !diag.contains("computer_audit_unavailable"),
                "stale startup audit diagnostic remained after recovery: {diag}"
            );
        }
        let written = std::fs::read_to_string(dir.path().join("computer-audit.jsonl")).unwrap();
        assert_eq!(written.lines().count(), 2);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn emergency_stop_and_session_lock_do_not_block_on_stalled_audit_reopen() {
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, mpsc};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("computer-audit.jsonl")).unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let desk = Arc::new(HostDesk::default());
        let engine = Arc::new(super::super::engine::CuaAppEngine::new(
            None,
            None,
            desk.clone(),
        ));
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.cua_desk = Some(desk.clone());
        opts.app_engine = Some(engine.clone());
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();

        // Hold the desk's audit open/retry mutex on an OS thread with an independent watchdog
        // timeout so any deadlock regression fails within 10s rather than hanging forever.
        let (locked_tx, locked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let watchdog_fired = Arc::new(AtomicBool::new(false));
        let stalled_desk = desk.clone();
        let watchdog_flag = watchdog_fired.clone();
        let stall_thread = std::thread::spawn(move || {
            let _guard = stalled_desk.audit.lock().unwrap();
            locked_tx.send(()).unwrap();
            if release_rx.recv_timeout(Duration::from_secs(10)).is_err() {
                watchdog_flag.store(true, Ordering::SeqCst);
            }
        });
        locked_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // Start a real CuaAppEngine::call on this single-worker current_thread runtime and wait
        // until it enters HostDesk::audit() and stalls on the audit mutex.
        let (entered_tx, entered_rx) = mpsc::channel();
        *desk.on_audit_enter.lock().unwrap() = Some(entered_tx);
        let ctx = AppCallCtx {
            thread: ThreadId::new("thread"),
            run_id: RunId::new("run"),
            turn_id: "turn".into(),
            cell_id: "cell".into(),
            call_id: 1,
            binding: None,
            target_ref: None,
            binding_hints: Default::default(),
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        };
        let call_engine = engine.clone();
        let call_task = tokio::spawn(async move {
            call_engine
                .call(ctx, AppMethod::LaunchApp, serde_json::json!({}))
                .await
        });
        // Yield once so the spawned task dispatches spawn_blocking on this single-worker runtime.
        tokio::task::yield_now().await;
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("call must enter HostDesk::audit on the blocking pool");

        // While the real call is stalled inside audit I/O on a single-worker runtime, status
        // reads, emergency stop, and session lock must still complete promptly.
        let status = host.cua_activity_state();
        assert_eq!(
            status.audit_error,
            Some(super::super::audit_log::AuditErrorCode::AuditOpenFailed)
        );
        tokio::time::timeout(
            Duration::from_secs(2),
            engine.emergency_stop_all("stall test"),
        )
        .await
        .expect("emergency_stop_all must not block on stalled audit I/O");
        tokio::time::timeout(
            Duration::from_secs(2),
            engine.on_session_lock(true, &["screen_locked".into()]),
        )
        .await
        .expect("on_session_lock must not block on stalled audit I/O");
        assert!(engine.is_emergency_stopped());
        assert!(engine.is_session_locked());
        assert!(
            !call_task.is_finished(),
            "call should still be stalled until lock release"
        );
        assert!(
            !watchdog_fired.load(Ordering::SeqCst),
            "independent watchdog fired before safety paths completed"
        );

        let _ = release_tx.send(());
        stall_thread.join().unwrap();
        let err = call_task.await.unwrap().unwrap_err();
        assert_eq!(err.code(), "computer_audit_unavailable");
        assert!(err.nothing_sent());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runtime_rotation_failure_surfaces_in_cua_status_and_recovers() {
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;

        // SAFETY: geteuid has no preconditions or memory side effects.
        if unsafe { libc::geteuid() == 0 } {
            return;
        }
        struct RestorePerms(std::path::PathBuf);
        impl Drop for RestorePerms {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let audit_dir = dir.path().join("audit");
        let ctx = AppCallCtx {
            thread: ThreadId::new("thread"),
            run_id: RunId::new("run"),
            turn_id: "turn".into(),
            cell_id: "cell".into(),
            call_id: 1,
            binding: None,
            target_ref: None,
            binding_hints: Default::default(),
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(1),
        };
        let sample =
            super::super::audit_log::Record::new(&ctx, AppMethod::LaunchApp, None, false, None);
        let sample_len = serde_json::to_vec(&sample).unwrap().len() as u64 + 1;
        // Large enough for a single attempt or terminal record, small enough that a second record rotates.
        let limit = sample_len + 128;
        let desk = Arc::new(HostDesk::default());
        let log = desk.open_test_audit_log(&audit_dir, limit).unwrap();
        log.append(&sample).unwrap();
        let engine = Arc::new(super::super::engine::CuaAppEngine::new(
            None,
            None,
            desk.clone(),
        ));
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.cua_desk = Some(desk.clone());
        opts.app_engine = Some(engine.clone());
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();

        let mut events = engine.watch_cua_activity();
        assert_eq!(host.cua_activity_state().audit_error, None);

        // Make audit dir unwritable so the next effecting call's rotation fails closed.
        let (
            error,
            active_len,
            status_during_failure,
            event_changed,
            event_state,
            perms_during_failure,
        ) = {
            std::fs::set_permissions(&audit_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
            let _restore = RestorePerms(audit_dir.clone());
            let error = engine
                .call(ctx.clone(), AppMethod::LaunchApp, serde_json::json!({}))
                .await
                .unwrap_err();
            let event_changed = events.has_changed().unwrap();
            let event_state = *events.borrow_and_update();
            let active_len = std::fs::metadata(audit_dir.join("computer-audit.jsonl"))
                .unwrap()
                .len();
            let status_during_failure = host.cua_activity_state();
            let perms_during_failure = host.read_computer_use_permissions().await;
            (
                error,
                active_len,
                status_during_failure,
                event_changed,
                event_state,
                perms_during_failure,
            )
        };

        assert_eq!(error.code(), "computer_audit_unavailable");
        assert!(error.nothing_sent());
        assert!(active_len <= limit);
        assert_eq!(
            status_during_failure.audit_error,
            Some(super::super::audit_log::AuditErrorCode::AuditRotationFailed)
        );
        assert!(event_changed);
        assert_eq!(
            event_state.audit_error,
            Some(super::super::audit_log::AuditErrorCode::AuditRotationFailed)
        );
        let diag = perms_during_failure
            .diagnostic_reason
            .as_deref()
            .expect("rotation failure must surface in computer_use_permissions");
        assert!(diag.contains("audit_rotation_failed"), "diag: {diag}");
        assert!(diag.contains("permission denied"), "diag: {diag}");
        assert!(
            !diag.contains(&audit_dir.to_string_lossy().to_string()),
            "diagnostic must not leak audit directory path"
        );

        // Restoring write permissions lets the next audit write rotate and clear the status error.
        let _ = engine
            .call(ctx, AppMethod::ListApps, serde_json::json!({}))
            .await;
        assert!(events.has_changed().unwrap());
        assert_eq!(events.borrow_and_update().audit_error, None);
        assert_eq!(host.cua_activity_state().audit_error, None);
        let perms_after_recovery = host.read_computer_use_permissions().await;
        if let Some(diag) = perms_after_recovery.diagnostic_reason.as_deref() {
            assert!(
                !diag.contains("audit_rotation_failed")
                    && !diag.contains("computer_audit_unavailable"),
                "stale audit diagnostic remained after recovery: {diag}"
            );
        }
    }

    /// Owner 2026-12-01 on a real host: a person's send starts a person run (and a thread no
    /// person owns, or an input no person typed, does not); a revoke supersedes Always allow,
    /// reaches the running engine, leaves no open request and is idempotent.
    #[tokio::test]
    async fn person_runs_and_a_revoke_on_a_real_host() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            // The run stays active to the end, so its end cannot write to the log between the
            // counts below or close the desk requests the last checks look at.
            Arc::new(FakeEngine::new(FakeScript {
                auto_finish: false,
                ..FakeScript::default()
            })),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let command = |v: serde_json::Value| serde_json::from_value(v).unwrap();
        let t = host
            .command(command(serde_json::json!({
                "type":"start_thread",
                "reqId":"a",
                "clientRequestId":"desk-start",
                "kind":"user",
                "title":"t",
                "modelSelection":{"instanceId":"codex","model":"m"}
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        host.command(command(
            serde_json::json!({"type":"send_input", "reqId":"b",
            "clientRequestId":"desk-send", "threadId":t, "text":"hi", "mode":"followup"}),
        ))
        .await
        .unwrap();
        let run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let lines = host.store().read_after(&t, 0).unwrap();
                if let Some(run) = lines.iter().find_map(|l| match &l.event {
                    LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                    _ => None,
                }) {
                    return run;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the send started a run");
        let desk = HostDesk::default();
        desk.attach(&host);
        assert!(desk.person_started(&t, &run).await);
        assert!(!desk.person_started(&t, &RunId::new("unseen")).await);

        let card = host.store().card(&t).unwrap();
        let lines = host.store().read_after(&t, 0).unwrap();
        let events: Vec<LogEvent> = lines.iter().map(|l| l.event.clone()).collect();
        assert!(person_started_in(&card, events.iter(), &run));
        // Owner 2026-12-06 (IMG_3251): a person's own message on a bot's top-level thread is
        // person-started like one on their own thread; a bot thread under a parent (a Slack
        // conversation) and a worker never are.
        let mut bot = card.clone();
        bot.kind = ThreadKind::Bot;
        bot.bot_id = Some(goat2_contracts::BotId::new("bot_goat"));
        assert!(person_started_in(&bot, events.iter(), &run));
        let mut bot_child = bot.clone();
        bot_child.parent = Some(goat2_contracts::ParentRef {
            thread_id: ThreadId::new("bot-session"),
            by_item_id: goat2_contracts::ItemId::new("slack-1"),
        });
        assert!(!person_started_in(&bot_child, events.iter(), &run));
        let mut worker = card.clone();
        worker.kind = ThreadKind::Worker;
        assert!(!person_started_in(&worker, events.iter(), &run));
        let not_typed_on =
            |card: &ThreadCard, change: &dyn Fn(&mut goat2_contracts::InputAccepted)| {
                let events: Vec<LogEvent> = events
                    .iter()
                    .cloned()
                    .map(|e| match e {
                        LogEvent::InputAccepted(mut i) => {
                            change(&mut i);
                            LogEvent::InputAccepted(i)
                        }
                        other => other,
                    })
                    .collect();
                person_started_in(card, events.iter(), &run)
            };
        let not_typed =
            |change: &dyn Fn(&mut goat2_contracts::InputAccepted)| not_typed_on(&card, change);
        // The same non-person inputs on the bot's thread (a schedule or wake, an agent's send,
        // a child's report, a merge-back, an MCP send) are not person-started either.
        assert!(!not_typed_on(&bot, &|i| i.from = InputSource::System));
        assert!(!not_typed_on(&bot, &|i| i.from = InputSource::Child {
            thread_id: ThreadId::new("child")
        }));
        assert!(!not_typed_on(&bot, &|i| i.created_by = Some(Actor::Agent)));
        assert!(!not_typed_on(&bot, &|i| i.creation_source = Some(CreationSource::Mcp)));
        assert!(!not_typed_on(&bot, &|i| i.sender_thread_id =
            Some(ThreadId::new("parent"))));
        assert!(!not_typed_on(&bot, &|i| i.kind =
            Some(goat2_contracts::InputKind::MergeBack)));
        // IMG_3251: the person typed to their bot from the phone.
        assert!(not_typed_on(&bot, &|i| i.creation_source = Some(CreationSource::Mobile)));
        assert!(!not_typed(&|i| i.from = InputSource::System));
        assert!(!not_typed(&|i| i.created_by = Some(Actor::Agent)));
        assert!(!not_typed(
            &|i| i.creation_source = Some(CreationSource::Mcp)
        ));
        assert!(!not_typed(
            &|i| i.sender_thread_id = Some(ThreadId::new("parent"))
        ));
        assert!(not_typed(&|i| i.creation_source = Some(CreationSource::Web)));

        // The person's Always allow, then a revoke.
        let app = "com.apple.Keynote";
        let ask = request_id(&t, &run, app);
        let asked = opened_app(ask.clone(), Some(run.as_str()), RequestOrigin::Engine, app);
        host.append(
            &t,
            vec![asked, resolved(ask, RequestOutcome::AcceptForSession)],
        )
        .unwrap();
        assert_eq!(desk.always_allowed_apps(&t).unwrap(), vec![app.to_owned()]);
        assert!(desk.always_allowed(&t, app).await);
        assert_eq!(
            desk.revoke(&t, "COM.APPLE.KEYNOTE").unwrap(),
            Vec::<String>::new()
        );
        assert!(!desk.always_allowed(&t, app).await);
        assert_eq!(
            desk.take_revocations(),
            vec![(t.clone(), "COM.APPLE.KEYNOTE".to_owned())]
        );
        // Same-run revoke supersedes the earlier AcceptForSession on desk.answer() too!
        assert_eq!(desk.answer(&t, &run, app).await, None);
        let count = || host.store().read_after(&t, 0).unwrap().len();
        let before = count();
        assert_eq!(desk.revoke(&t, app).unwrap(), Vec::<String>::new());
        assert_eq!(count(), before, "a second revoke writes nothing");
        let _ = desk.take_revocations();
        assert!(
            host.store().fold(&t).is_none_or(|f| f
                .open_requests
                .iter()
                .all(|r| !is_desk_request(&r.request_id))),
            "the revoke leaves no open request"
        );
        assert_eq!(
            desk.revoke(&ThreadId::new("missing"), app),
            Err(DeskError::NotFound)
        );
        assert!(
            desk.take_revocations().is_empty(),
            "NotFound revoke must not queue a revocation"
        );
    }

    /// C5-47 host command wiring: list_computer_use_apps (reserved read), revoke_computer_use_app
    /// (keyed write, idempotent on absent grant), unknown thread -> not_found / thread_not_found,
    /// host_status.computerUseApps (serves_computer_use_apps), and same-run revoke immediately
    /// blocking and opening the next approval attempt on the running engine.
    #[tokio::test]
    async fn c547_commands_and_same_run_revoke_end_to_end() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::cua::engine::CuaAppEngine;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppBinding, AppCallCtx, AppEngine, AppLimits, AppMethod};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::AgentSurfaceErrorCode;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let desk = Arc::new(HostDesk::default());
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.cua_desk = Some(desk.clone());
        let host = Host::open(
            opts,
            Arc::new(store),
            // The run this test starts must stay active to the end: an auto-finishing fake turn
            // ends it at a time that depends on scheduling (under --test-threads it landed
            // mid-test), clearing the active run and closing the open desk requests.
            Arc::new(FakeEngine::new(FakeScript {
                auto_finish: false,
                ..FakeScript::default()
            })),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        assert!(host.serves_computer_use_apps());
        host.start(&[]).await.unwrap();
        let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();
        let t = host
            .command(cmd(serde_json::json!({
                "type": "start_thread",
                "reqId": "s1",
                "clientRequestId": "c547-start",
                "kind": "user",
                "title": "c547",
                "runtimeMode": "approval-required",
                "modelSelection": {"instanceId": "codex", "model": "m"}
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        host.command(cmd(serde_json::json!({
            "type": "send_input",
            "reqId": "s2",
            "clientRequestId": "c547-send",
            "threadId": t,
            "text": "hi",
            "mode": "followup"
        })))
        .await
        .unwrap();
        let run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let lines = host.store().read_after(&t, 0).unwrap();
                if let Some(run) = lines.iter().find_map(|l| match &l.event {
                    LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                    _ => None,
                }) {
                    return run;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("run started");
        // The desk reads the active run from the host's runtime; wait until the host publishes it.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while host.runtime_of(&t).and_then(|rt| rt.active_run).as_ref() != Some(&run) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the run is published as active");

        // Approve two apps (out of alphabetical order, including one with a long name whose
        // summary gets clamped while computer_use_app keeps the exact identity).
        let long_app = format!("com.example.{}", "a".repeat(200));
        let keynote = "com.apple.Keynote";
        let ask_long = request_id(&t, &run, &long_app);
        let ask_keynote = request_id(&t, &run, keynote);
        host.append(
            &t,
            vec![
                opened_app(
                    ask_long.clone(),
                    Some(run.as_str()),
                    RequestOrigin::Engine,
                    &long_app,
                ),
                resolved(ask_long, RequestOutcome::AcceptForSession),
                opened_app(
                    ask_keynote.clone(),
                    Some(run.as_str()),
                    RequestOrigin::Engine,
                    keynote,
                ),
                resolved(ask_keynote.clone(), RequestOutcome::AcceptForSession),
            ],
        )
        .unwrap();

        // list_computer_use_apps returns sorted unique ComputerUseApps and reruns on repeat key.
        let list_frame = serde_json::json!({
            "type": "list_computer_use_apps",
            "reqId": "l1",
            "clientRequestId": "c547-list-1",
            "threadId": t
        });
        let listed = host
            .command(cmd(list_frame.clone()))
            .await
            .unwrap()
            .computer_use_apps
            .expect("computerUseApps");
        assert_eq!(listed.thread_id, t);
        let names: Vec<&str> = listed.apps.iter().map(|a| a.app.as_str()).collect();
        assert_eq!(names, vec![keynote, long_app.as_str()]);

        // Conflicting args under the same read key -> idempotency_conflict.
        let conflict = host
            .command(cmd(serde_json::json!({
                "type": "list_computer_use_apps",
                "reqId": "l2",
                "clientRequestId": "c547-list-1",
                "threadId": "other-thread"
            })))
            .await
            .unwrap_err();
        assert_eq!(conflict.reason, "idempotency_conflict");

        // Unknown thread returns not_found / thread_not_found for both list and revoke.
        for (req_id, key, frame) in [
            (
                "nf1",
                "c547-nf-list",
                serde_json::json!({
                    "type": "list_computer_use_apps",
                    "reqId": "nf1",
                    "clientRequestId": "c547-nf-list",
                    "threadId": "missing-thread"
                }),
            ),
            (
                "nf2",
                "c547-nf-revoke",
                serde_json::json!({
                    "type": "revoke_computer_use_app",
                    "reqId": "nf2",
                    "clientRequestId": "c547-nf-revoke",
                    "threadId": "missing-thread",
                    "app": keynote
                }),
            ),
        ] {
            let err = host.command(cmd(frame)).await.unwrap_err();
            assert_eq!(err.code, AgentSurfaceErrorCode::NotFound, "{req_id} {key}");
            assert_eq!(err.reason, "thread_not_found", "{req_id} {key}");
        }

        // Revoke Keynote via the command dispatcher; response lists remaining apps.
        let revoked = host
            .command(cmd(serde_json::json!({
                "type": "revoke_computer_use_app",
                "reqId": "r1",
                "clientRequestId": "c547-revoke-1",
                "threadId": t,
                "app": keynote
            })))
            .await
            .unwrap()
            .computer_use_apps
            .expect("computerUseApps");
        assert_eq!(
            revoked
                .apps
                .iter()
                .map(|a| a.app.as_str())
                .collect::<Vec<_>>(),
            vec![long_app.as_str()]
        );

        // Identical list key reruns and sees the updated list!
        let listed_after = host
            .command(cmd(list_frame))
            .await
            .unwrap()
            .computer_use_apps
            .expect("computerUseApps");
        assert_eq!(
            listed_after
                .apps
                .iter()
                .map(|a| a.app.as_str())
                .collect::<Vec<_>>(),
            vec![long_app.as_str()]
        );

        // Idempotent revoke of an absent grant succeeds without writing new log lines.
        let lines_before = host.store().read_after(&t, 0).unwrap().len();
        let absent = host
            .command(cmd(serde_json::json!({
                "type": "revoke_computer_use_app",
                "reqId": "r2",
                "clientRequestId": "c547-revoke-absent",
                "threadId": t,
                "app": "com.apple.NeverAllowed"
            })))
            .await
            .unwrap()
            .computer_use_apps
            .expect("computerUseApps");
        assert_eq!(
            absent
                .apps
                .iter()
                .map(|a| a.app.as_str())
                .collect::<Vec<_>>(),
            vec![long_app.as_str()]
        );
        assert_eq!(host.store().read_after(&t, 0).unwrap().len(), lines_before);

        // Revoke the long-named app (proving clamped summary does not break revoke!).
        let empty = host
            .command(cmd(serde_json::json!({
                "type": "revoke_computer_use_app",
                "reqId": "r3",
                "clientRequestId": "c547-revoke-long",
                "threadId": t,
                "app": long_app
            })))
            .await
            .unwrap()
            .computer_use_apps
            .expect("computerUseApps");
        assert!(empty.apps.is_empty());

        // Same-run revoke on a running CuaAppEngine backed by the real HostDesk:
        // must NOT re-grant from the pre-revoke AcceptForSession in the log, and MUST open attempt _1.
        assert_eq!(
            host.runtime_of(&t).and_then(|rt| rt.active_run),
            Some(run.clone()),
            "the run is still active"
        );
        let engine = CuaAppEngine::new(None, None, desk.clone());
        let target = serde_json::json!({
            "id": "k1",
            "kind": "app",
            "environmentId": "e",
            "runId": run.as_str(),
            "turnId": "turn-1",
            "generation": 1
        });
        let ctx = AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: t.clone(),
            run_id: run.clone(),
            turn_id: "turn-1".into(),
            cell_id: "c1".into(),
            call_id: 1,
            binding: Some(AppBinding {
                pid: 42,
                window_id: 100,
            }),
            target_ref: Some(target),
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            limits: AppLimits::default(),
        };
        // Pre-bind Keynote on the engine via LaunchApp (LaunchApp checks approved() first!).
        let asked = engine
            .call(
                ctx.clone(),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": keynote}),
            )
            .await
            .unwrap_err();
        assert_eq!(
            asked.code(),
            "app_needs_approval",
            "same-run revoke must invalidate the earlier AcceptForSession on desk.answer()"
        );
        assert!(asked.nothing_sent());
        let attempt_1 = attempt_id(&ask_keynote, 1);
        let opened_attempt_1 = host
            .store()
            .read_after(&t, 0)
            .unwrap()
            .into_iter()
            .any(|l| {
                matches!(
                    l.event,
                    LogEvent::RequestOpened(o)
                        if o.request_id == attempt_1
                            && o.computer_use_app
                                .as_ref()
                                .is_some_and(|a| a.app == keynote)
                )
            });
        assert!(
            opened_attempt_1,
            "same-run revoke must let ask() open attempt _1 with computer_use_app set"
        );
        // Answering attempt _1 with AllowOnce restores access for this run (fails on missing driver
        // rather than app_needs_approval).
        host.append(&t, vec![resolved(attempt_1, RequestOutcome::Accept)])
            .unwrap();
        let after_reapprove = engine
            .call(
                ctx.clone(),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": keynote}),
            )
            .await
            .unwrap_err();
        assert_eq!(
            after_reapprove.code(),
            "computer_use_driver_missing",
            "post-revoke AllowOnce on attempt _1 must pass the approval gate"
        );

        // P1-2 regression: revoking a same-run AllowOnce (with NO AlwaysAllow in the log) MUST
        // write a Withdrawn revoke record so `desk.answer()` cannot resurrect AllowOnce and
        // `desk.ask()` opens attempt _2; a second revoke is then idempotent (writes nothing).
        let revoked_allow_once = host
            .command(cmd(serde_json::json!({
                "type": "revoke_computer_use_app",
                "reqId": "r4",
                "clientRequestId": "c547-revoke-allow-once",
                "threadId": t,
                "app": keynote
            })))
            .await
            .unwrap()
            .computer_use_apps
            .expect("computerUseApps");
        assert!(revoked_allow_once.apps.is_empty());
        let asked_again = engine
            .call(
                ctx,
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": keynote}),
            )
            .await
            .unwrap_err();
        assert_eq!(
            asked_again.code(),
            "app_needs_approval",
            "revoking a same-run AllowOnce without AlwaysAllow must block the next call"
        );
        assert!(asked_again.nothing_sent());
        let attempt_2 = attempt_id(&ask_keynote, 2);
        assert!(
            host.store().read_after(&t, 0).unwrap().into_iter().any(
                |l| matches!(l.event, LogEvent::RequestOpened(o) if o.request_id == attempt_2)
            ),
            "revoking AllowOnce must allow ask() to open attempt _2"
        );
        let count_before_repeat = host.store().read_after(&t, 0).unwrap().len();
        host.command(cmd(serde_json::json!({
            "type": "revoke_computer_use_app",
            "reqId": "r5",
            "clientRequestId": "c547-revoke-allow-once-repeat",
            "threadId": t,
            "app": keynote
        })))
        .await
        .unwrap();
        assert_eq!(
            host.store().read_after(&t, 0).unwrap().len(),
            count_before_repeat,
            "second revoke after AllowOnce was revoked writes nothing"
        );

        // P1-1 overflow regression: overflowing HostDesk's pending revocation queue sets
        // `take_revoke_all()` fail-closed instead of silently dropping pending revocations.
        for i in 0..4100 {
            desk.queue_revocation(&t, &format!("com.example.app{i}"));
        }
        assert!(
            desk.take_revoke_all(),
            "queue overflow must signal fail-closed cache reset"
        );
        assert!(!desk.take_revoke_all(), "take_revoke_all resets once read");
    }

    #[test]
    fn a_revoke_supersedes_earlier_always_allow_and_a_later_one_grants_again() {
        let t = ThreadId::new("t");
        let app = "com.apple.TextEdit";
        let ask = |run: &str| request_id(&t, &RunId::new(run), app);
        let named = |id: RequestId, run: Option<&str>, summary: String, cua_app: Option<&str>| {
            let mut e = opened(id, run.unwrap_or("x"), RequestOrigin::Engine);
            if let LogEvent::RequestOpened(o) = &mut e {
                o.run_id = run.map(RunId::new);
                o.summary = summary;
                o.computer_use_app = cua_app.map(|a| ComputerUseApp { app: a.to_owned() });
            }
            e
        };
        let grant = |run: &str| {
            vec![
                named(
                    ask(run),
                    Some(run),
                    format!("{ASK_PREFIX}{app}?"),
                    Some(app),
                ),
                resolved(ask(run), RequestOutcome::AcceptForSession),
            ]
        };
        let revoke = |n: u32| {
            let id = attempt_id(&revoke_request_base(&t, app), n);
            vec![
                named(
                    id.clone(),
                    None,
                    format!("{REVOKED_PREFIX}{app}"),
                    Some(app),
                ),
                resolved(id, RequestOutcome::Withdrawn),
            ]
        };
        let check = |events: Vec<LogEvent>| {
            (
                always_allowed_in(events.iter(), &t, app),
                always_allowed_apps_in(events.iter(), &t),
            )
        };
        assert_eq!(check(grant("r1")), (true, vec![app.to_owned()]));
        assert_eq!(check([grant("r1"), revoke(0)].concat()), (false, vec![]));
        assert_eq!(
            check([grant("r1"), revoke(0), grant("r2")].concat()),
            (true, vec![app.to_owned()])
        );
        assert_eq!(
            check([grant("r1"), revoke(0), grant("r2"), revoke(1)].concat()),
            (false, vec![])
        );
        // A revoke whose summary was clamped still revokes because scans use computer_use_app.
        let mut clamped_revoke = revoke(0);
        if let LogEvent::RequestOpened(o) = &mut clamped_revoke[0] {
            o.summary = "clamped".into();
        }
        assert_eq!(
            check([grant("r1"), clamped_revoke].concat()),
            (false, vec![])
        );
        // A revoke not resolved Withdrawn does not revoke.
        let mut non_withdrawn = revoke(0);
        if let LogEvent::RequestResolved(r) = &mut non_withdrawn[1] {
            r.outcome = RequestOutcome::Cancel;
        }
        assert_eq!(
            check([grant("r1"), non_withdrawn].concat()),
            (true, vec![app.to_owned()])
        );
        // A revoke opened by an agent, under a run, or of another thread counts for nothing.
        let mut agent = revoke(0);
        if let LogEvent::RequestOpened(o) = &mut agent[0] {
            o.origin = Some(RequestOrigin::Agent);
        }
        assert!(check([grant("r1"), agent].concat()).0);
        let mut in_run = revoke(0);
        if let LogEvent::RequestOpened(o) = &mut in_run[0] {
            o.run_id = Some(RunId::new("r1"));
        }
        assert!(check([grant("r1"), in_run].concat()).0);
        let other = ThreadId::new("t2");
        let id = revoke_request_base(&other, app);
        let foreign = vec![
            named(
                id.clone(),
                None,
                format!("{REVOKED_PREFIX}{app}"),
                Some(app),
            ),
            resolved(id, RequestOutcome::Withdrawn),
        ];
        assert!(check([grant("r1"), foreign].concat()).0);
        // A computer_use_app naming another app than the id's, or absent computer_use_app, is ignored.
        let forged = [
            named(
                ask("r3"),
                Some("r3"),
                format!("{ASK_PREFIX}com.apple.Notes?"),
                Some("com.apple.Notes"),
            ),
            resolved(ask("r3"), RequestOutcome::AcceptForSession),
        ];
        assert_eq!(
            always_allowed_apps_in(forged.iter(), &t),
            Vec::<String>::new()
        );
        let missing_identity = vec![
            named(ask("r4"), Some("r4"), format!("{ASK_PREFIX}{app}?"), None),
            resolved(ask("r4"), RequestOutcome::AcceptForSession),
        ];
        assert_eq!(check(missing_identity), (false, vec![]));
        // Excluded apps can never be reported as always-allowed even from a hand-edited log.
        let excluded_app = "com.1password.1password";
        let excluded_id = request_id(&t, &RunId::new("r5"), excluded_app);
        let excluded_events = [
            named(
                excluded_id.clone(),
                Some("r5"),
                format!("{ASK_PREFIX}{excluded_app}?"),
                Some(excluded_app),
            ),
            resolved(excluded_id, RequestOutcome::AcceptForSession),
        ];
        assert!(!always_allowed_in(excluded_events.iter(), &t, excluded_app));
        assert!(always_allowed_apps_in(excluded_events.iter(), &t).is_empty());
    }

    #[test]
    fn request_state_in_invalidates_allow_on_revoke_but_preserves_deny() {
        let t = ThreadId::new("t");
        let r = RunId::new("r1");
        let app = "com.apple.Keynote";
        let base = request_id(&t, &r, app);
        let rev_base = revoke_request_base(&t, app);
        let ask0 = opened_app(base.clone(), Some(r.as_str()), RequestOrigin::Engine, app);
        let rev0 = opened_app(rev_base.clone(), None, RequestOrigin::Engine, app);
        // AlwaysAllow then Withdrawn revoke -> ClosedAt(0) so answer() is None and ask() opens _1.
        let events = [
            ask0.clone(),
            resolved(base.clone(), RequestOutcome::AcceptForSession),
            rev0.clone(),
            resolved(rev_base.clone(), RequestOutcome::Withdrawn),
        ];
        assert_eq!(
            request_state_in(events.iter(), &base, Some(&rev_base), true),
            RequestState::ClosedAt(0)
        );
        // Deny then Withdrawn revoke -> stays Decided(Deny).
        let deny_events = [
            ask0,
            resolved(base.clone(), RequestOutcome::Decline),
            rev0,
            resolved(rev_base.clone(), RequestOutcome::Withdrawn),
        ];
        assert_eq!(
            request_state_in(deny_events.iter(), &base, Some(&rev_base), true),
            RequestState::Decided(AppAnswer::Deny)
        );
    }

    #[test]
    fn mixed_batch_and_merge_back_inputs_are_not_person_started() {
        use crate::store::{LaneAStore, ThreadStore};
        use goat2_contracts::{
            EngineConfig, FollowUpMode, InputAccepted, InputId, InputKind, InputMode,
            ModelSelection, RunStarted, RuntimeMode, ThreadCreated,
        };
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let t = ThreadId::new("t");
        let run = RunId::new("r1");
        let created = ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "t".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: EngineConfig {
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        };
        store.create(&t, created).unwrap();
        let card = store.card(&t).unwrap();
        let mk_input = |id: &str, from: InputSource, kind: Option<InputKind>| {
            LogEvent::InputAccepted(InputAccepted {
                context_records: Vec::new(),
                input_id: InputId::new(id),
                from,
                mode: InputMode::Collect,
                text: "hi".into(),
                attachments: Vec::new(),
                client_request_id: id.into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
            })
        };
        let started = |ids: &[&str]| {
            LogEvent::RunStarted(RunStarted {
                run_id: run.clone(),
                input_ids: ids.iter().map(|s| InputId::new(*s)).collect(),
                generation: 1,
                engine_ref: None,
            })
        };
        // Mixed user + system batch -> false (fails closed).
        let mixed = [
            mk_input("u1", InputSource::User, None),
            mk_input("s1", InputSource::System, None),
            started(&["u1", "s1"]),
        ];
        assert!(!person_started_in(&card, mixed.iter(), &run));
        // Empty input_ids -> false.
        assert!(!person_started_in(&card, [started(&[])].iter(), &run));
        // InputKind::MergeBack even with User source -> false.
        let merge_kind = [
            mk_input("m1", InputSource::User, Some(InputKind::MergeBack)),
            started(&["m1"]),
        ];
        assert!(!person_started_in(&card, merge_kind.iter(), &run));
        // Two pure user inputs -> true.
        let pure_user = [
            mk_input("u1", InputSource::User, None),
            mk_input("u2", InputSource::User, None),
            started(&["u1", "u2"]),
        ];
        assert!(person_started_in(&card, pure_user.iter(), &run));
    }

    fn opened_app(id: RequestId, run: Option<&str>, origin: RequestOrigin, app: &str) -> LogEvent {
        let mut e = opened(id, run.unwrap_or("x"), origin);
        if let LogEvent::RequestOpened(o) = &mut e {
            o.run_id = run.map(RunId::new);
            o.summary = clamp_summary(match run {
                Some(_) => format!("{ASK_PREFIX}{app}?"),
                None => format!("{REVOKED_PREFIX}{app}"),
            });
            o.computer_use_app = Some(ComputerUseApp {
                app: app.to_owned(),
            });
        }
        e
    }

    fn opened(id: RequestId, run: &str, origin: RequestOrigin) -> LogEvent {
        LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: id,
            run_id: Some(RunId::new(run)),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "s".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(origin),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        })
    }

    fn resolved(id: RequestId, outcome: RequestOutcome) -> LogEvent {
        LogEvent::RequestResolved(goat2_contracts::RequestResolved {
            request_id: id,
            outcome,
            option_id: None,
            text: None,
            answers: None,
        })
    }

    /// 5f review P2: the log scan behind a persisted Always allow.
    #[test]
    fn only_a_persons_always_allow_on_this_threads_request_for_the_app_counts() {
        let t = ThreadId::new("t");
        let app = "com.apple.TextEdit";
        let id =
            |thread: &ThreadId, run: &str, app: &str| request_id(thread, &RunId::new(run), app);
        let check = |events: Vec<LogEvent>| always_allowed_in(events.iter(), &t, app);
        // The person's AcceptForSession in an earlier run, also on a later attempt.
        assert!(check(vec![
            opened_app(id(&t, "r1", app), Some("r1"), RequestOrigin::Engine, app),
            resolved(id(&t, "r1", app), RequestOutcome::AcceptForSession),
        ]));
        let second = RequestId::new(format!("{}_1", id(&t, "r1", app)));
        assert!(check(vec![
            opened_app(second.clone(), Some("r1"), RequestOrigin::Engine, app),
            resolved(second, RequestOutcome::AcceptForSession),
        ]));
        // Any other outcome decides nothing lasting.
        for outcome in [
            RequestOutcome::Accept,
            RequestOutcome::Decline,
            RequestOutcome::Cancel,
            RequestOutcome::Withdrawn,
            RequestOutcome::AcceptAlways,
        ] {
            assert!(
                !check(vec![
                    opened_app(id(&t, "r1", app), Some("r1"), RequestOrigin::Engine, app),
                    resolved(id(&t, "r1", app), outcome.clone()),
                ]),
                "{outcome:?}"
            );
        }
        // An agent-origin request with the same id, another app's, another thread's.
        assert!(!check(vec![
            opened_app(id(&t, "r1", app), Some("r1"), RequestOrigin::Agent, app),
            resolved(id(&t, "r1", app), RequestOutcome::AcceptForSession),
        ]));
        assert!(!check(vec![
            opened_app(
                id(&t, "r1", "com.apple.Notes"),
                Some("r1"),
                RequestOrigin::Engine,
                "com.apple.Notes",
            ),
            resolved(
                id(&t, "r1", "com.apple.Notes"),
                RequestOutcome::AcceptForSession
            ),
        ]));
        let other = ThreadId::new("t2");
        assert!(!check(vec![
            opened_app(
                id(&other, "r1", app),
                Some("r1"),
                RequestOrigin::Engine,
                app,
            ),
            resolved(id(&other, "r1", app), RequestOutcome::AcceptForSession),
        ]));
        // A resolution with no matching engine request, and a request opened under another run.
        assert!(!check(vec![resolved(
            id(&t, "r1", app),
            RequestOutcome::AcceptForSession
        )]));
        assert!(!check(vec![
            opened_app(id(&t, "r1", app), Some("r2"), RequestOrigin::Engine, app),
            resolved(id(&t, "r1", app), RequestOutcome::AcceptForSession),
        ]));
    }

    #[test]
    fn the_open_permission_request_is_its_latest_attempt() {
        let t = ThreadId::new("t");
        let r = RunId::new("r");
        let base = permission_request_id(&t, &r);
        let later = RequestId::new(format!("{base}_2"));
        let other = permission_request_id(&t, &RunId::new("r2"));
        let unrelated = RequestId::new("ask_1");
        assert_eq!(open_permission_request([&base], &t, &r), Some(base.clone()));
        assert_eq!(
            open_permission_request([&other, &later, &unrelated], &t, &r),
            Some(later)
        );
        assert_eq!(open_permission_request([&other, &unrelated], &t, &r), None);
        let forged = RequestId::new(format!("{base}_x"));
        assert_eq!(open_permission_request([&forged], &t, &r), None);
    }

    #[test]
    fn one_permission_request_per_thread_and_run() {
        let t = ThreadId::new("t");
        let r = RunId::new("r");
        let id = permission_request_id(&t, &r);
        assert!(is_desk_request(&id));
        assert_eq!(id, permission_request_id(&t, &r));
        assert_ne!(id, permission_request_id(&t, &RunId::new("r2")));
        assert_ne!(id, permission_request_id(&ThreadId::new("t2"), &r));
        assert_ne!(id, request_id(&t, &r, "cua.permissions"));
    }

    #[test]
    fn one_resume_request_per_thread_run_and_pause() {
        let t = ThreadId::new("t");
        let r = RunId::new("r");
        let id = resume_request_id(&t, &r, 1_000);
        assert!(is_desk_request(&id), "closed with its run like an approval");
        assert_eq!(id, resume_request_id(&t, &r, 1_000));
        assert_ne!(id, resume_request_id(&t, &r, 2_000));
        assert_ne!(id, resume_request_id(&t, &RunId::new("r2"), 1_000));
        assert_ne!(id, request_id(&t, &r, "1000"));
    }

    #[test]
    fn one_request_per_thread_run_and_app() {
        let t = ThreadId::new("t");
        let r = RunId::new("r");
        assert_eq!(
            request_id(&t, &r, "com.apple.TextEdit"),
            request_id(&t, &r, "com.apple.TextEdit")
        );
        assert_ne!(
            request_id(&t, &r, "com.apple.TextEdit"),
            request_id(&t, &RunId::new("r2"), "com.apple.TextEdit")
        );
        assert_ne!(
            request_id(&t, &r, "com.apple.TextEdit"),
            request_id(&t, &r, "com.apple.Keynote")
        );
    }

    #[test]
    fn attempts_follow_the_first_request() {
        let base = request_id(&ThreadId::new("t"), &RunId::new("r"), "Keynote");
        assert_eq!(attempt_id(&base, 0), base);
        assert_eq!(attempt_id(&base, 2).as_str(), format!("{base}_2"));
    }

    #[test]
    fn only_a_persons_three_approval_outcomes_decide() {
        assert_eq!(
            answer_of(&RequestOutcome::Accept),
            Some(AppAnswer::AllowOnce)
        );
        assert_eq!(
            answer_of(&RequestOutcome::AcceptForSession),
            Some(AppAnswer::AlwaysAllow)
        );
        assert_eq!(answer_of(&RequestOutcome::Decline), Some(AppAnswer::Deny));
        for other in [
            RequestOutcome::Cancel,
            RequestOutcome::Withdrawn,
            RequestOutcome::Expired,
            RequestOutcome::Decided,
            RequestOutcome::AcceptAlways,
        ] {
            assert_eq!(answer_of(&other), None, "{other:?}");
        }
    }

    #[test]
    fn the_request_is_one_only_a_person_answers() {
        assert!(crate::bot::decisions::human_required(
            &RequestKind::Approval
        ));
    }

    #[tokio::test]
    async fn emergency_stop_computer_use_writes_resolved_stop_record_to_active_thread_log() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::cua::engine::CuaAppEngine;
        use crate::cua::leases::EMERGENCY_STOP_ESC_REASON;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let desk = Arc::new(HostDesk::default());
        let engine = Arc::new(CuaAppEngine::new(None, None, desk.clone()));
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            "/tmp".into(),
        );
        opts.app_engine = Some(engine.clone());
        opts.cua_desk = Some(desk.clone());
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        desk.attach(&host);
        host.start(&[]).await.unwrap();

        let thread = host
            .command(
                serde_json::from_value(serde_json::json!({
                    "type": "start_thread",
                    "reqId": "req-esc-1",
                    "clientRequestId": "esc-start-thread",
                    "kind": "user",
                    "title": "Active computer use thread",
                    "modelSelection": {"instanceId": "codex", "model": "m"}
                }))
                .unwrap(),
            )
            .await
            .unwrap()
            .thread_id
            .unwrap();

        engine.record_test_lease(&thread).await;

        let halted = host
            .emergency_stop_computer_use(EMERGENCY_STOP_ESC_REASON)
            .await;
        assert_eq!(halted, vec![thread.clone()]);

        let lines = host.store().read_after(&thread, 0).unwrap();
        let opened: Vec<&RequestOpened> = lines
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::RequestOpened(o)
                    if o.request_id.as_str().starts_with("cua_esc_stop_") =>
                {
                    Some(o)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            opened.len(),
            1,
            "expected exactly one cua_esc_stop_ opened record"
        );
        let stop_open = opened[0];
        assert_eq!(stop_open.kind, RequestKind::Approval);
        assert_eq!(stop_open.origin, Some(RequestOrigin::Engine));
        assert_eq!(stop_open.summary, EMERGENCY_STOP_ESC_REASON);

        let resolved: Vec<&goat2_contracts::RequestResolved> = lines
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::RequestResolved(r) if r.request_id == stop_open.request_id => Some(r),
                _ => None,
            })
            .collect();
        assert_eq!(
            resolved.len(),
            1,
            "expected matching RequestResolved record"
        );
        assert_eq!(resolved[0].outcome, RequestOutcome::Withdrawn);
        assert_eq!(resolved[0].text.as_deref(), Some(EMERGENCY_STOP_ESC_REASON));

        let fold = host.store().fold(&thread).unwrap();
        assert!(
            fold.open_requests.is_empty(),
            "emergency stop audit record must leave no open requests: {:?}",
            fold.open_requests
        );
    }

    #[tokio::test]
    async fn full_access_auto_admits_cua_apps_while_non_full_access_asks_and_emergency_stop_holds()
    {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::cua::engine::CuaAppEngine;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let desk = Arc::new(HostDesk::default());
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.cua_desk = Some(desk.clone());
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript {
                auto_finish: false,
                ..FakeScript::default()
            })),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();

        let start_and_get_run = |client_id: &str, mode: &str| {
            let host = host.clone();
            let client_id = client_id.to_owned();
            let mode = mode.to_owned();
            async move {
                let t = host
                    .command(cmd(serde_json::json!({
                        "type": "start_thread",
                        "reqId": format!("s-{client_id}"),
                        "clientRequestId": format!("start-{client_id}"),
                        "kind": "user",
                        "title": client_id,
                        "runtimeMode": mode,
                        "modelSelection": {"instanceId": "codex", "model": "m"}
                    })))
                    .await
                    .unwrap()
                    .thread_id
                    .unwrap();
                host.command(cmd(serde_json::json!({
                    "type": "send_input",
                    "reqId": format!("in-{client_id}"),
                    "clientRequestId": format!("send-{client_id}"),
                    "threadId": t,
                    "text": "run calculator",
                    "mode": "followup"
                })))
                .await
                .unwrap();
                let run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    loop {
                        let lines = host.store().read_after(&t, 0).unwrap();
                        // Wait until the actor reports the run active too (RunStarted is logged first).
                        if let Some(run) = lines.iter().find_map(|l| match &l.event {
                            LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                            _ => None,
                        }) && host.runtime_of(&t).and_then(|rt| rt.active_run).is_some()
                        {
                            return run;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("run started");
                (t, run)
            }
        };

        let (fa_thread, fa_run) = start_and_get_run("fa", "full-access").await;
        let (ask_thread, ask_run) = start_and_get_run("ask", "approval-required").await;
        let (auto_thread, auto_run) = start_and_get_run("auto", "auto").await;

        let engine = CuaAppEngine::new(None, None, desk.clone());
        let mk_ctx = |thread: &ThreadId, run: &RunId| AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: thread.clone(),
            run_id: run.clone(),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id: 1,
            binding: None,
            target_ref: None,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        };

        // FullAccess skips app approval completely (progresses past approved() to driver check
        // with 0 open approval requests).
        let fa_err = engine
            .call(
                mk_ctx(&fa_thread, &fa_run),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": "com.apple.calculator"}),
            )
            .await
            .expect_err("no driver attached");
        assert_eq!(
            fa_err.code(),
            "computer_use_driver_missing",
            "FullAccess must bypass app_needs_approval: {fa_err:?}"
        );
        assert!(
            host.store()
                .fold(&fa_thread)
                .unwrap()
                .open_requests
                .is_empty(),
            "FullAccess must open 0 approval cards"
        );

        // Excluded password managers remain blocked even in FullAccess.
        let excluded_err = engine
            .call(
                mk_ctx(&fa_thread, &fa_run),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": "com.1password.1password"}),
            )
            .await
            .expect_err("excluded app");
        assert_eq!(excluded_err.code(), "app_excluded");

        // ApprovalRequired and Auto still require human approval.
        for (thread, run, label) in [
            (&ask_thread, &ask_run, "approval-required"),
            (&auto_thread, &auto_run, "auto"),
        ] {
            let err = engine
                .call(
                    mk_ctx(thread, run),
                    AppMethod::LaunchApp,
                    serde_json::json!({"bundle_id": "com.apple.calculator"}),
                )
                .await
                .expect_err("needs approval");
            assert_eq!(
                err.code(),
                "app_needs_approval",
                "{label} must still require human app approval"
            );
            assert_eq!(
                host.store().fold(thread).unwrap().open_requests.len(),
                1,
                "{label} must open one approval card"
            );
        }

        // Human emergency stop still halts FullAccess immediately.
        let _ = engine.emergency_stop_esc().await;
        let stopped_err = engine
            .call(
                mk_ctx(&fa_thread, &fa_run),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": "com.apple.calculator"}),
            )
            .await
            .expect_err("emergency stopped");
        assert_eq!(stopped_err.code(), "computer_use_emergency_stopped");
    }

    #[tokio::test]
    async fn full_access_desk_denies_child_threads_and_honors_same_run_decline() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::cua::engine::CuaAppEngine;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let desk = Arc::new(HostDesk::default());
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.cua_desk = Some(desk.clone());
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript {
                auto_finish: false,
                ..FakeScript::default()
            })),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();

        // Top-level FullAccess user thread.
        let user_thread = host
            .command(cmd(serde_json::json!({
                "type": "start_thread",
                "reqId": "s-user",
                "clientRequestId": "start-user-fa",
                "kind": "user",
                "title": "user-fa",
                "runtimeMode": "full-access",
                "modelSelection": {"instanceId": "codex", "model": "m"}
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        host.command(cmd(serde_json::json!({
            "type": "send_input",
            "reqId": "in-user",
            "clientRequestId": "send-user-fa",
            "threadId": user_thread,
            "text": "open textedit",
            "mode": "followup"
        })))
        .await
        .unwrap();
        let user_run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let lines = host.store().read_after(&user_thread, 0).unwrap();
                if let Some(run) = lines.iter().find_map(|l| match &l.event {
                    LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                    _ => None,
                }) && host
                    .runtime_of(&user_thread)
                    .and_then(|rt| rt.active_run)
                    .is_some()
                {
                    return run;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("user run started");

        // Child/worker thread in FullAccess must NOT qualify for HostDesk::full_access().
        let worker_thread = host
            .command(cmd(serde_json::json!({
                "type": "start_thread",
                "reqId": "s-worker",
                "clientRequestId": "start-worker-fa",
                "kind": "worker",
                "parent": user_thread,
                "title": "worker-fa",
                "runtimeMode": "full-access",
                "modelSelection": {"instanceId": "codex", "model": "m"}
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        host.command(cmd(serde_json::json!({
            "type": "send_input",
            "reqId": "in-worker",
            "clientRequestId": "send-worker-fa",
            "threadId": worker_thread,
            "text": "do background task",
            "mode": "followup"
        })))
        .await
        .unwrap();
        let worker_run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let lines = host.store().read_after(&worker_thread, 0).unwrap();
                if let Some(run) = lines.iter().find_map(|l| match &l.event {
                    LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                    _ => None,
                }) && host
                    .runtime_of(&worker_thread)
                    .and_then(|rt| rt.active_run)
                    .is_some()
                {
                    return run;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("worker run started");

        assert!(desk.full_access(&user_thread).await);
        assert!(!desk.full_access(&worker_thread).await);

        let engine = CuaAppEngine::new(None, None, desk.clone());
        let mk_ctx = |thread: &ThreadId, run: &RunId| AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: thread.clone(),
            run_id: run.clone(),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id: 1,
            binding: None,
            target_ref: None,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        };

        // Worker thread in FullAccess must ask for human approval, never silently auto-admit.
        let worker_err = engine
            .call(
                mk_ctx(&worker_thread, &worker_run),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": "com.apple.TextEdit"}),
            )
            .await
            .expect_err("worker must require approval");
        assert_eq!(worker_err.code(), "app_needs_approval");

        // Record an explicit same-run Decline on the FullAccess user thread -> engine must return
        // app_denied instead of auto-admitting.
        desk.ask(&user_thread, &user_run, "com.apple.TextEdit")
            .await
            .unwrap();
        let req_id = request_id(&user_thread, &user_run, "com.apple.TextEdit");
        host.command(cmd(serde_json::json!({
            "type": "resolve_request",
            "reqId": "res-deny-fa",
            "clientRequestId": "res-deny-fa-key",
            "threadId": user_thread,
            "requestId": req_id,
            "outcome": "decline"
        })))
        .await
        .unwrap();

        let denied_err = engine
            .call(
                mk_ctx(&user_thread, &user_run),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": "com.apple.TextEdit"}),
            )
            .await
            .expect_err("same-run decline must beat FullAccess");
        assert_eq!(denied_err.code(), "app_denied");
    }

    /// Owner 2026-12-06 (IMG_3251): a person who messages their bot (main or member) and asks
    /// for Computer Use gets the full-access auto-admit a top-level person thread gets. A run on
    /// that same bot thread that no person started (a schedule, a wake, an agent's send, a
    /// child's report), a worker under the bot, Plan mode, an excluded app and a same-run
    /// Decline still stop.
    #[tokio::test]
    async fn full_access_bot_thread_auto_admits_person_runs_only() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::core::actor::{Msg, NewInput};
        use crate::cua::engine::CuaAppEngine;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::RuntimeMode;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let desk = Arc::new(HostDesk::default());
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.cua_desk = Some(desk.clone());
        opts.plan_mode_enabled = true;
        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex.set_supports_plan_mode(true);
        codex.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(codex),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();
        host.command(cmd(
            serde_json::json!({"type":"refresh_providers","reqId":"r","clientRequestId":"refresh"}),
        ))
        .await
        .unwrap();

        let new_bot = |key: &'static str| {
            let host = host.clone();
            async move {
                let reply = host
                    .command(goat2_contracts::ClientFrame::CreateBot {
                        runtime_mode: None,
                        machine: None,
                        req_id: format!("req-{key}"),
                        client_request_id: format!("cid-{key}"),
                        name: format!("Bot {key}"),
                        purpose: "CUA test".into(),
                        face: goat2_contracts::BotFace {
                            shape: "circle".into(),
                            color: "#225588".into(),
                            goat: false,
                        },
                        model_selection: goat2_contracts::ModelSelection {
                            instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
                            model: "m".into(),
                            options: None,
                        },
                        approved_fallbacks: None,
                    })
                    .await
                    .expect("create bot");
                let bot = host
                    .bot(&reply.bot_id.expect("bot id"))
                    .expect("bot exists");
                let card = host.store().card(&bot.session_thread_id).unwrap();
                // A bot's thread is top-level and starts in full access (docs/DECISIONS.md).
                assert_eq!(card.kind, ThreadKind::Bot);
                assert!(card.parent.is_none());
                assert_eq!(card.engine.runtime_mode, RuntimeMode::FullAccess);
                bot.session_thread_id
            }
        };
        let wait_run = |tid: ThreadId| {
            let host = host.clone();
            async move {
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    loop {
                        let lines = host.store().read_after(&tid, 0).unwrap();
                        if let Some(run) = lines.iter().find_map(|l| match &l.event {
                            LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                            _ => None,
                        }) && host.runtime_of(&tid).and_then(|rt| rt.active_run).is_some()
                        {
                            return run;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("run started")
            }
        };
        let person_send = |tid: ThreadId, key: &'static str| {
            let host = host.clone();
            async move {
                host.command(cmd(serde_json::json!({
                    "type": "send_input",
                    "reqId": format!("in-{key}"),
                    "clientRequestId": format!("send-{key}"),
                    "threadId": tid,
                    "text": "open Calendar and find 493",
                    "mode": "followup"
                })))
                .await
                .unwrap();
            }
        };
        let engine = CuaAppEngine::new(None, None, desk.clone());
        let mk_ctx = |thread: &ThreadId, run: &RunId| AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: thread.clone(),
            run_id: run.clone(),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id: 1,
            binding: None,
            target_ref: None,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        };
        let launch = |thread: &ThreadId, run: &RunId, app: &str| {
            engine.call(
                mk_ctx(thread, run),
                AppMethod::LaunchApp,
                serde_json::json!({ "bundle_id": app }),
            )
        };

        // 1) The person's message on the bot's thread: Calendar is admitted with 0 approvals.
        let bot = new_bot("person").await;
        person_send(bot.clone(), "person").await;
        let run = wait_run(bot.clone()).await;
        assert!(desk.person_started(&bot, &run).await);
        assert!(desk.full_access(&bot).await);
        let err = launch(&bot, &run, "com.apple.iCal")
            .await
            .expect_err("no driver attached");
        assert_eq!(
            err.code(),
            "computer_use_driver_missing",
            "a person's full-access bot run must skip app approval: {err:?}"
        );
        assert!(host.store().fold(&bot).unwrap().open_requests.is_empty());

        // Excluded apps stay refused on the bot's thread.
        let err = launch(&bot, &run, "com.1password.1password")
            .await
            .expect_err("excluded app");
        assert_eq!(err.code(), "app_excluded");

        // A same-run Decline beats full access on the bot's thread.
        desk.ask(&bot, &run, "com.apple.TextEdit").await.unwrap();
        host.command(cmd(serde_json::json!({
            "type": "resolve_request",
            "reqId": "res-bot-deny",
            "clientRequestId": "res-bot-deny-key",
            "threadId": bot,
            "requestId": request_id(&bot, &run, "com.apple.TextEdit"),
            "outcome": "decline"
        })))
        .await
        .unwrap();
        let err = launch(&bot, &run, "com.apple.TextEdit")
            .await
            .expect_err("declined");
        assert_eq!(err.code(), "app_denied");

        // 2) Runs on a bot's thread that no person started still ask.
        let not_person: [(&'static str, NewInput); 3] = [
            (
                "scheduled",
                NewInput {
                    caller_run: None,
                    from: InputSource::System,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: "scheduled: open Calendar".into(),
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    mode: None,
                    client_request_id: "wake-scheduled".into(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    model_override: None,
                },
            ),
            (
                "agent",
                NewInput {
                    caller_run: None,
                    from: InputSource::System,
                    created_by: Some(Actor::Agent),
                    sender_thread_id: Some(ThreadId::new("other-agent")),
                    creation_source: Some(CreationSource::Mcp),
                    text: "agent: open Calendar".into(),
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    mode: None,
                    client_request_id: "wake-agent".into(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    model_override: None,
                },
            ),
            (
                "child",
                NewInput {
                    caller_run: None,
                    from: InputSource::Child {
                        thread_id: ThreadId::new("child-of-bot"),
                    },
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: "child reported".into(),
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    mode: None,
                    client_request_id: "wake-child".into(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    model_override: None,
                },
            ),
        ];
        for (key, input) in not_person {
            let tid = new_bot(key).await;
            crate::core::commands::ask(&host, &tid, |tx| Msg::Input(input, tx))
                .await
                .expect("input accepted");
            let run = wait_run(tid.clone()).await;
            assert!(
                !desk.person_started(&tid, &run).await,
                "{key} run must not be person-started"
            );
            let err = launch(&tid, &run, "com.apple.iCal")
                .await
                .expect_err("needs approval");
            assert_eq!(err.code(), "app_needs_approval", "{key} run must ask");
        }

        // 3) A full-access worker under the bot's thread still asks.
        let worker = host
            .command(cmd(serde_json::json!({
                "type": "start_thread",
                "reqId": "s-bot-worker",
                "clientRequestId": "start-bot-worker",
                "kind": "worker",
                "parent": bot,
                "title": "bot-worker",
                "runtimeMode": "full-access",
                "modelSelection": {"instanceId": "codex", "model": "m"}
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        person_send(worker.clone(), "bot-worker").await;
        let worker_run = wait_run(worker.clone()).await;
        assert!(!desk.full_access(&worker).await);
        let err = launch(&worker, &worker_run, "com.apple.iCal")
            .await
            .expect_err("needs approval");
        assert_eq!(err.code(), "app_needs_approval");

        // 4) Plan mode on a full-access bot thread refuses Computer Use.
        let mut engine_cfg = host.store().card(&bot).unwrap().engine;
        engine_cfg.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Plan);
        let plan = crate::core::commands::create_thread(
            &host,
            None,
            crate::core::commands::NewThread {
                kind: ThreadKind::Bot,
                title: "plan bot".into(),
                bot_id: Some(goat2_contracts::BotId::new("bot_plan_probe")),
                parent: None,
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                engine: engine_cfg,
                project_id: None,
            },
        )
        .unwrap()
        .id;
        person_send(plan.clone(), "plan-bot").await;
        let plan_run = wait_run(plan.clone()).await;
        assert!(!desk.full_access(&plan).await);
        let err = launch(&plan, &plan_run, "com.apple.iCal")
            .await
            .expect_err("plan mode");
        assert_eq!(err.code(), "plan_mode_read_only");
    }

    #[test]
    fn code_cell_cua_approval_never_escalates_to_always_allowed_in_desk() {
        let t = ThreadId::new("t-cc");
        let run = RunId::new("r1");
        let app = "com.apple.TextEdit";
        let base = request_id(&t, &run, app);
        let revoke_base = revoke_request_base(&t, app);

        let mut open_ev = opened_app(base.clone(), Some("r1"), RequestOrigin::Engine, app);
        if let LogEvent::RequestOpened(ref mut o) = open_ev {
            o.code_cell_approval = Some(Box::new(goat2_contracts::CodeCellApprovalMeta {
                cell_id: "cell-0".to_owned(),
                lineage_id: "lin-1".to_owned(),
                blocked_step: 0,
                blocked_path: "computer_use.request".to_owned(),
                blocked_line: Some(1),
                blocked_args_summary: Some("{}".to_owned()),
                completed_steps: Vec::new(),
                script_blob_id: None,
            }));
        }
        let events = [
            open_ev,
            resolved(base.clone(), RequestOutcome::AcceptForSession),
        ];

        assert!(
            always_allowed_apps_in(events.iter(), &t).is_empty(),
            "code_cell_approval CUA request must never enter always_allowed_apps_in"
        );
        assert!(
            !always_allowed_in(events.iter(), &t, app),
            "code_cell_approval CUA request must never satisfy always_allowed_in"
        );
        assert_eq!(
            request_state_in(events.iter(), &base, Some(&revoke_base), true),
            RequestState::ClosedAt(0),
            "AcceptForSession on code_cell_approval CUA request must not decide AllowOnce/AlwaysAllow"
        );
    }

    #[tokio::test]
    async fn cua_engine_refuses_plan_mode_and_respects_deny_and_person_started_under_full_access() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::cua::engine::CuaAppEngine;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let desk = Arc::new(HostDesk::default());
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.cua_desk = Some(desk.clone());
        opts.plan_mode_enabled = true;
        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex.set_supports_plan_mode(true);
        codex.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(codex),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();
        host.command(cmd(
            serde_json::json!({"type":"refresh_providers","reqId":"r","clientRequestId":"refresh"}),
        ))
        .await
        .unwrap();

        let wait_run = |tid: ThreadId| {
            let host = host.clone();
            async move {
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    loop {
                        let lines = host.store().read_after(&tid, 0).unwrap();
                        if let Some(run) = lines.iter().find_map(|l| match &l.event {
                            LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                            _ => None,
                        }) && host.runtime_of(&tid).and_then(|rt| rt.active_run).is_some()
                        {
                            return run;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("run started")
            }
        };

        // 1) Plan mode under FullAccess -> hard-refused with plan_mode_read_only.
        let plan_tid = host
            .command(cmd(serde_json::json!({
                "type": "start_thread",
                "reqId": "p1",
                "clientRequestId": "plan-start",
                "kind": "user",
                "title": "plan",
                "runtimeMode": "full-access",
                "interactionMode": "plan",
                "modelSelection": {
                    "instanceId": "codex",
                    "model": "m",
                    "options": [{"id": "interactionMode", "value": "plan"}]
                }
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        host.command(cmd(serde_json::json!({
            "type": "send_input",
            "reqId": "p2",
            "clientRequestId": "plan-send",
            "threadId": plan_tid,
            "text": "plan work",
            "mode": "followup"
        })))
        .await
        .unwrap();
        let plan_run = wait_run(plan_tid.clone()).await;

        let engine = CuaAppEngine::new(None, None, desk.clone());
        let mk_ctx = |thread: &ThreadId, run: &RunId| AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: thread.clone(),
            run_id: run.clone(),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id: 1,
            binding: None,
            target_ref: None,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        };
        let plan_err = engine
            .call(
                mk_ctx(&plan_tid, &plan_run),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": "com.apple.calculator"}),
            )
            .await
            .expect_err("plan mode must refuse CUA");
        assert_eq!(plan_err.code(), "plan_mode_read_only");

        // 2) FullAccess person run with explicit Decline -> app_denied.
        let fa_tid = host
            .command(cmd(serde_json::json!({
                "type": "start_thread",
                "reqId": "fa1",
                "clientRequestId": "fa-deny-start",
                "kind": "user",
                "title": "fa-deny",
                "runtimeMode": "full-access",
                "modelSelection": {"instanceId": "codex", "model": "m"}
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        host.command(cmd(serde_json::json!({
            "type": "send_input",
            "reqId": "fa2",
            "clientRequestId": "fa-deny-send",
            "threadId": fa_tid,
            "text": "use calc",
            "mode": "followup"
        })))
        .await
        .unwrap();
        let fa_run = wait_run(fa_tid.clone()).await;
        let deny_id = request_id(&fa_tid, &fa_run, "com.apple.calculator");
        host.append(
            &fa_tid,
            vec![
                opened_app(
                    deny_id.clone(),
                    Some(fa_run.as_str()),
                    RequestOrigin::Engine,
                    "com.apple.calculator",
                ),
                resolved(deny_id, RequestOutcome::Decline),
            ],
        )
        .unwrap();
        let denied_err = engine
            .call(
                mk_ctx(&fa_tid, &fa_run),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": "com.apple.calculator"}),
            )
            .await
            .expect_err("explicit deny must hold in FullAccess");
        assert_eq!(denied_err.code(), "app_denied");

        // 3) FullAccess worker thread (!person_started) -> app_needs_approval (no auto-admit).
        let worker_tid = host
            .command(cmd(serde_json::json!({
                "type": "start_thread",
                "reqId": "w1",
                "clientRequestId": "worker-fa-start",
                "kind": "worker",
                "parent": fa_tid,
                "title": "worker-fa",
                "runtimeMode": "full-access",
                "modelSelection": {"instanceId": "codex", "model": "m"}
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        host.command(cmd(serde_json::json!({
            "type": "send_input",
            "reqId": "w2",
            "clientRequestId": "worker-fa-send",
            "threadId": worker_tid,
            "text": "worker calc",
            "mode": "followup"
        })))
        .await
        .unwrap();
        let worker_run = wait_run(worker_tid.clone()).await;
        let worker_err = engine
            .call(
                mk_ctx(&worker_tid, &worker_run),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": "com.apple.calculator"}),
            )
            .await
            .expect_err("non-person-started FullAccess run must ask approval");
        assert_eq!(worker_err.code(), "app_needs_approval");
    }

    include!("desk_mention_tests.rs");
}
