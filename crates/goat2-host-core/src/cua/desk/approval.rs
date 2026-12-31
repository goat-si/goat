//! The host desk as the app engine's [ApprovalDesk].

use super::*;

#[async_trait]
impl CuaProvenanceHost for Host {
    fn store(&self) -> std::sync::Arc<dyn crate::store::ThreadStore> {
        Host::store(self).clone()
    }

    fn card_in_plan_mode(&self, card: &goat2_contracts::ThreadCard) -> bool {
        Host::card_in_plan_mode(self, card)
    }

    fn bot_lineage_is_local_owner(
        &self,
        thread_id: &ThreadId,
        card: &goat2_contracts::ThreadCard,
    ) -> bool {
        let bot = card
            .bot_id
            .as_ref()
            .and_then(|id| self.bot(id))
            .or_else(|| crate::bot::registry::bot_of_thread(self, thread_id));
        if let Some(bot) = bot {
            bot.trust_origin == goat2_contracts::BotTrustOrigin::LocalOwner
        } else {
            card.bot_id.is_none() && card.kind != goat2_contracts::ThreadKind::Bot
        }
    }

    async fn is_scheduled_task_origin(&self, thread_id: &ThreadId, run_id: &RunId) -> bool {
        !matches!(
            self.inner
                .bot
                .scheduled_tasks()
                .is_scheduled_task_origin(self, thread_id, run_id)
                .await,
            Ok(false)
        )
    }

    fn vouched_remote_launcher(&self, thread_id: &ThreadId) -> Option<ThreadId> {
        let dispatch = self.inner.mesh.remote_dispatch();
        let state = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        let binding = state.persisted.origin_bindings.get(thread_id.as_str())?;
        binding
            .inside_origin
            .then(|| binding.origin_thread_id.clone())
    }

    fn clean_runs(&self) -> &crate::cua::desk_log::CleanRuns {
        &self.inner.screen.clean_runs
    }

    fn are_owner_words(&self, thread_id: &ThreadId, what: &str) -> bool {
        self.inner.screen.are_owner_words(thread_id, what)
    }

    fn agent_answered(&self, thread_id: &ThreadId, run_id: &RunId) -> bool {
        let runtime = self.runtime_of(thread_id);
        runtime.is_some_and(|rt| rt.agent_answered_run.as_ref() == Some(run_id))
    }

    fn vouched_remote_input(&self, thread_id: &ThreadId, key: &str) -> bool {
        let dispatch = self.inner.mesh.remote_dispatch();
        let state = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        let binding = state.persisted.origin_bindings.get(thread_id.as_str());
        binding.is_some_and(|b| b.vouches_for_launch(key))
            || state.vouched_sends.has(thread_id, key)
    }

    fn lookup_dispatched_input(
        &self,
        thread_id: &ThreadId,
        input_id: &goat2_contracts::InputId,
    ) -> Option<DispatchedSender> {
        self.inner
            .screen
            .lookup_dispatched_input(thread_id, input_id)
    }
}

pub async fn is_full_access_cua_run(host: &Host, thread_id: &ThreadId, run_id: &RunId) -> bool {
    let views = host.cua_desk().map(|desk| &desk.views);
    is_full_access_cua_run_with_views(host, views, thread_id, run_id).await
}

/// Whether the run may use `app` without the per-app card ([is_full_access_app_run_with_views]).
pub async fn is_full_access_app_run(
    host: &Host,
    thread_id: &ThreadId,
    run_id: &RunId,
    app: Option<&str>,
) -> bool {
    let views = host.cua_desk().map(|desk| &desk.views);
    is_full_access_app_run_with_views(host, views, thread_id, run_id, app).await
}

/// Whether nobody from outside stands behind the run ([is_inside_run_with_views]).
pub async fn is_inside_run(host: &Host, thread_id: &ThreadId, run_id: &RunId) -> bool {
    let views = host.cua_desk().map(|desk| &desk.views);
    is_inside_run_with_views(host, views, thread_id, run_id).await
}

#[async_trait]
impl ApprovalDesk for HostDesk {
    fn audit(&self, record: &crate::cua::audit_log::Record) -> std::io::Result<()> {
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
                    match crate::cua::audit_log::AuditLog::open_detailed_with_status(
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

    fn audit_error_code(&self) -> Option<crate::cua::audit_log::AuditErrorCode> {
        HostDesk::audit_error_code(self)
    }

    async fn plan_mode(&self, thread: &ThreadId) -> bool {
        self.host()
            .is_some_and(|host| host.is_thread_in_plan_mode(thread))
    }

    async fn full_access(&self, thread: &ThreadId) -> bool {
        self.host()
            .is_some_and(|host| is_full_access_cua_thread(&host, thread))
    }

    async fn ask(&self, thread: &ThreadId, run: &RunId, app: &str) -> Result<(), ()> {
        let Some(cua_app) = valid_computer_use_app(app) else {
            return Err(());
        };
        let app_name = cua_app.app.clone();
        let title = crate::cua::app_names::app_name(&app_name);
        let described = crate::cua::app_names::app_name_with_id(&app_name);
        let revoke_base = revoke_request_base(thread, &app_name);
        self.open(
            thread,
            run,
            &request_id(thread, run, &app_name),
            Some(&revoke_base),
            Some(cua_app),
            format!("{ASK_PREFIX}{title}?"),
            format!(
                "GOAT's computer use wants to read and control {described} for this conversation. Approve: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run. Nothing is sent to {title} until you answer."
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
            Ok(RequestState::Decided(AppAnswer::AllowOnce))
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
        if !is_top_level_full_access_person_facing_thread(&host, thread) {
            return false;
        }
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

    async fn full_access_run(&self, thread: &ThreadId, run: &RunId) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        is_full_access_cua_run_with_views(&host, Some(&self.views), thread, run).await
    }

    async fn full_access_app_run(&self, thread: &ThreadId, run: &RunId, app: &str) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        is_full_access_app_run_with_views(&host, Some(&self.views), thread, run, Some(app)).await
    }

    async fn full_access_foreground_run(&self, thread: &ThreadId, run: &RunId) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        is_full_access_app_run_with_views(&host, Some(&self.views), thread, run, None).await
    }

    async fn ask_foreground(&self, thread: &ThreadId, run: &RunId, why: &str) -> Result<(), ()> {
        // The card of `computer_use.request({ foreground: true })`, under the same ids.
        let base = foreground_request_id(thread, run);
        let Some(attempt) = self.state(thread, &base, None).await?.next_attempt() else {
            return Ok(());
        };
        let host = self.host().ok_or(())?;
        if self.active_run(thread).as_ref() != Some(run) {
            return Err(());
        }
        let id = attempt_id(&base, attempt);
        let (card, _) = foreground_card(thread, run, id, why, None, None);
        let opened = host.append(thread, vec![LogEvent::RequestOpened(card)]);
        opened.map(|_| ()).map_err(|_| ())
    }

    async fn active_run_full_access_app(&self, thread: &ThreadId, app: &str) -> Option<bool> {
        let Some(run) = self.active_run(thread) else {
            return Some(false);
        };
        Some(self.full_access_app_run(thread, &run, app).await)
    }

    async fn active_run_full_access(&self, thread: &ThreadId) -> Option<bool> {
        let Some(run) = self.active_run(thread) else {
            return Some(false);
        };
        Some(self.full_access_run(thread, &run).await)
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

    fn set_live_frames_signal(
        &self,
        signal: std::sync::Arc<crate::cua::live_frames::LiveStateSignal>,
    ) {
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

    /// Resume is the person's Approve on that request; Decline keeps the pause.
    async fn resumed(&self, thread: &ThreadId, run: &RunId, paused_at: i64) -> bool {
        matches!(
            self.state(thread, &resume_request_id(thread, run, paused_at), None)
                .await,
            Ok(RequestState::Decided(AppAnswer::AllowOnce))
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
