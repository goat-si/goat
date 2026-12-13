//! Attaching the desk to its host (audit log, engine signal) and the emergency stop record.

use super::*;

impl HostDesk {
    pub fn attach(&self, host: &Host) {
        {
            let mut audit = self.audit.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(*audit, DeskAuditState::Unattached) {
                let mut lock = None;
                *audit = match crate::cua::audit_log::AuditLog::open_detailed_with_status(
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
    ) -> std::io::Result<std::sync::Arc<crate::cua::audit_log::AuditLog>> {
        let log = std::sync::Arc::new(
            crate::cua::audit_log::AuditLog::open_with_limit_and_status(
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

    pub fn audit_failure(&self) -> Option<crate::cua::audit_log::AuditFailure> {
        self.audit_status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn audit_error_code(&self) -> Option<crate::cua::audit_log::AuditErrorCode> {
        self.audit_failure().map(|failure| failure.code)
    }

    pub fn audit_diagnostic(&self) -> Option<String> {
        self.audit_failure()
            .map(|failure| failure.diagnostic_message())
    }

    pub fn reconcile_interrupted_audit(
        &self,
        store: &dyn crate::store::ThreadStore,
    ) -> std::io::Result<usize> {
        let log = match &*self.audit.lock().unwrap_or_else(|e| e.into_inner()) {
            DeskAuditState::Open(log) => std::sync::Arc::clone(log),
            _ => return Ok(0),
        };
        log.reconcile_interrupted_attempts_from_store(store)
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

    pub(super) fn queue_revocation(&self, thread: &ThreadId, app: &str) {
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

    pub(super) fn revoke_at_cursor(
        &self,
        thread: &ThreadId,
        app: &str,
    ) -> Result<Vec<String>, DeskError> {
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

pub(super) fn record_emergency_stop_on_host(host: &Host, thread: &ThreadId, reason: &str) {
    let normalized = if reason.trim().is_empty() {
        crate::cua::leases::EMERGENCY_STOP_ESC_REASON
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
