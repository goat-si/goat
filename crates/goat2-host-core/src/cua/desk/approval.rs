//! The host desk as the app engine's [ApprovalDesk].

use super::*;

const MAX_CUA_ANCESTRY_DEPTH: usize = 32;

fn full_access_cua_ancestry_inner(
    host: &Host,
    thread_id: &ThreadId,
    visited: &mut std::collections::HashSet<ThreadId>,
) -> Option<std::collections::HashSet<ThreadId>> {
    use goat2_contracts::{BotTrustOrigin, LaunchLineageKind, RuntimeMode, ThreadKind};

    let mut ancestors = std::collections::HashSet::new();
    let mut current = thread_id.clone();

    loop {
        if !visited.insert(current.clone()) || visited.len() > MAX_CUA_ANCESTRY_DEPTH {
            return None;
        }
        if current.as_str().starts_with("thr_slack_") {
            return None;
        }
        let card = host.store().card(&current)?;
        if host.card_in_plan_mode(&card) || card.engine.runtime_mode != RuntimeMode::FullAccess {
            return None;
        }
        if card
            .forked_from
            .as_ref()
            .is_some_and(|f| f.thread_id.as_str().starts_with("thr_slack_"))
        {
            return None;
        }
        let bot = card
            .bot_id
            .as_ref()
            .and_then(|id| host.bot(id))
            .or_else(|| crate::bot::registry::bot_of_thread(host, &current));
        if let Some(bot) = bot {
            if bot.trust_origin != BotTrustOrigin::LocalOwner {
                return None;
            }
        } else if card.bot_id.is_some() || card.kind == ThreadKind::Bot {
            return None;
        }

        match (&card.parent, &card.launched_by) {
            (None, None) => {
                if !person_facing_thread(&card) {
                    return None;
                }
                if let Some(side_of) = &card.side_chat_of {
                    // Side chats cannot out-privilege their main thread (e.g. a Slack or
                    // non-FullAccess main thread). Validate the main thread without adding it to
                    // `ancestors` (side chats are person-driven, not agent-dispatched).
                    full_access_cua_ancestry_inner(host, side_of, visited)?;
                }
                return Some(ancestors);
            }
            (Some(parent_ref), None) => {
                // Local `task.create` / `thread.start` children are always `ThreadKind::Worker`.
                // External bot channel conversations (e.g. Slack) have `ThreadKind::Bot` + `parent`
                // and must stay fail-closed.
                if card.kind != ThreadKind::Worker {
                    return None;
                }
                let next = parent_ref.thread_id.clone();
                ancestors.insert(next.clone());
                current = next;
            }
            (None, Some(lineage)) => {
                // Local `thread.launch` creates `ThreadKind::User` with `environment_id: None` and
                // `LaunchLineageKind::Launch`. Remote launches (`environment_id.is_some()`) fail
                // closed because their launcher ancestry cannot be verified locally.
                if card.kind != ThreadKind::User
                    || lineage.kind != LaunchLineageKind::Launch
                    || lineage.environment_id.is_some()
                    || lineage.thread_id.as_str().is_empty()
                {
                    return None;
                }
                let next = ThreadId::new(lineage.thread_id.as_str());
                ancestors.insert(next.clone());
                current = next;
            }
            (Some(_), Some(_)) => return None,
        }
    }
}

/// Walks `thread_id`'s local ancestry (`parent` for `task.create` / `thread.start` workers, or
/// local `launched_by` for `thread.launch` threads) up to a top-level `person_facing_thread`
/// (`ThreadKind::User | ThreadKind::Bot`). Returns `Some(ancestors)` (strictly above `thread_id`)
/// only when every thread in the chain is local, non-Plan, `RuntimeMode::FullAccess`, not an
/// external channel thread, and owned by the local user (never an untrusted/orphaned bot or
/// remote launch).
pub(crate) fn full_access_cua_ancestry(
    host: &Host,
    thread_id: &ThreadId,
) -> Option<std::collections::HashSet<ThreadId>> {
    let mut visited = std::collections::HashSet::new();
    full_access_cua_ancestry_inner(host, thread_id, &mut visited)
}

/// Whether `thread_id` (and its entire local ancestry chain, if dispatched) is eligible for
/// `RuntimeMode::FullAccess` Computer Use admission.
pub(crate) fn is_full_access_cua_thread(host: &Host, thread_id: &ThreadId) -> bool {
    full_access_cua_ancestry(host, thread_id).is_some()
}

/// Whether `thread_id` is a top-level (non-dispatched) local `person_facing_thread` in
/// `RuntimeMode::FullAccess` and not in Plan mode — the exact original scope for `#4443`
/// thread-scoped `@App` / `@Window` mention admission so dispatched threads never bypass
/// current-run provenance through historical mentions.
pub(crate) fn is_top_level_full_access_person_facing_thread(
    host: &Host,
    thread_id: &ThreadId,
) -> bool {
    let Some(card) = host.store().card(thread_id) else {
        return false;
    };
    card.parent.is_none()
        && card.launched_by.is_none()
        && person_facing_thread(&card)
        && is_full_access_cua_thread(host, thread_id)
}

fn parse_parent_run_from_item_id(by_item_id: &str) -> Option<RunId> {
    let rest = by_item_id.strip_prefix("mcp:")?;
    let (run_id, _) = rest.split_once(":thread.start:")?;
    (!run_id.is_empty()).then(|| RunId::new(run_id.to_owned()))
}

/// Durable cold-restart fallback for resolving `(sender_thread_id, sender_run_id)` when the
/// in-memory `dispatched_input_runs` map does not hold `(thread_id, dep.input_id)`. Succeeds ONLY
/// for the thread's authenticated creation input (`thread.launch` initial prompt or `task.create` /
/// `thread.start` initial task) whose durable `client_request_id` and `sender_thread_id` match
/// the card's `launched_by` / `parent` lineage. Everything else fails closed (`None`).
fn resolve_durable_creation_sender_run(
    host: &Host,
    thread_id: &ThreadId,
    dep: &DispatchedInputRef,
) -> Option<(ThreadId, RunId)> {
    use goat2_contracts::{InputSource, LaunchLineageKind};

    let card = host.store().card(thread_id)?;
    let lines = host.store().read_after(thread_id, 0).ok()?;
    let input = lines.iter().find_map(|line| match &line.event {
        LogEvent::InputAccepted(i) if i.input_id == dep.input_id => Some(i),
        _ => None,
    })?;
    if input.sender_thread_id.as_ref() != Some(&dep.sender_thread_id) {
        return None;
    }
    if let Some(lineage) = &card.launched_by
        && lineage.environment_id.is_none()
        && lineage.kind == LaunchLineageKind::Launch
        && lineage.thread_id.as_str() == dep.sender_thread_id.as_str()
        && let Some(run_text) = &lineage.run_id
        && !run_text.as_str().is_empty()
    {
        let exact_default = format!("mcp:{thread_id}:launch");
        let keyed_prefix = format!("mcp:{}:launch:", dep.sender_thread_id);
        if input.from == InputSource::User
            && (input.client_request_id == exact_default
                || input.client_request_id.starts_with(&keyed_prefix))
        {
            return Some((dep.sender_thread_id.clone(), RunId::new(run_text.as_str())));
        }
    }
    if let Some(parent_ref) = &card.parent
        && parent_ref.thread_id == dep.sender_thread_id
        && let Some(parent_run) = parse_parent_run_from_item_id(parent_ref.by_item_id.as_str())
    {
        let start_key = format!("mcp:{thread_id}:start");
        if input.from == InputSource::System && input.client_request_id == start_key {
            return Some((dep.sender_thread_id.clone(), parent_run));
        }
    }
    None
}

const MAX_VERIFIED_PROVENANCE_RUNS: usize = 64;

async fn is_full_access_cua_run_inner(
    host: &Host,
    views: Option<&std::sync::Arc<crate::gate_log::LogViews<DeskEvents>>>,
    thread_id: &ThreadId,
    run_id: &RunId,
    depth: usize,
    active_stack: &mut std::collections::HashSet<(ThreadId, RunId)>,
    verified_runs: &mut std::collections::HashSet<(ThreadId, RunId)>,
) -> bool {
    let key = (thread_id.clone(), run_id.clone());
    if verified_runs.contains(&key) {
        return true;
    }
    if depth >= MAX_CUA_ANCESTRY_DEPTH
        || verified_runs.len() >= MAX_VERIFIED_PROVENANCE_RUNS
        || !active_stack.insert(key.clone())
    {
        return false;
    }
    let result = async {
        let Some(ancestors) = full_access_cua_ancestry(host, thread_id) else {
            return false;
        };
        if !matches!(
            host.inner
                .bot
                .scheduled_tasks()
                .is_scheduled_task_origin(host, thread_id, run_id)
                .await,
            Ok(false)
        ) {
            return false;
        }
        let host_clone = host.clone();
        let thread = thread_id.clone();
        let run = run_id.clone();
        let use_views = if depth == 0 { views.cloned() } else { None };
        let allow_child_wakes = depth > 0;
        let provenance = tokio::task::spawn_blocking(move || match use_views {
            Some(views) => views
                .with_events(host_clone.store().as_ref(), &thread, |events| {
                    inspect_run_inputs_in(
                        events.iter().copied(),
                        &run,
                        &ancestors,
                        allow_child_wakes,
                    )
                })
                .unwrap_or(RunInputProvenance::Unauthorized),
            None => host_clone
                .store()
                .read_after(&thread, 0)
                .map(|lines| {
                    inspect_run_inputs_in(
                        lines.iter().map(|l| &l.event),
                        &run,
                        &ancestors,
                        allow_child_wakes,
                    )
                })
                .unwrap_or(RunInputProvenance::Unauthorized),
        })
        .await
        .unwrap_or(RunInputProvenance::Unauthorized);

        let RunInputProvenance::Authorized {
            agent_deps,
            child_wake_deps,
        } = provenance
        else {
            return false;
        };

        for dep in agent_deps {
            let resolved = host
                .inner
                .screen
                .lookup_dispatched_input(thread_id, &dep.input_id)
                .filter(|(sender, _)| sender == &dep.sender_thread_id);
            let sender_pair = match resolved {
                Some(pair) => Some(pair),
                None => {
                    let host_fb = host.clone();
                    let tid_fb = thread_id.clone();
                    let dep_fb = dep.clone();
                    tokio::task::spawn_blocking(move || {
                        resolve_durable_creation_sender_run(&host_fb, &tid_fb, &dep_fb)
                    })
                    .await
                    .ok()
                    .flatten()
                }
            };
            let Some((sender_tid, sender_run_id)) = sender_pair else {
                return false;
            };
            if !Box::pin(is_full_access_cua_run_inner(
                host,
                views,
                &sender_tid,
                &sender_run_id,
                depth + 1,
                active_stack,
                verified_runs,
            ))
            .await
            {
                return false;
            }
        }

        for wake in child_wake_deps {
            let Some(child_card) = host.store().card(&wake.child_thread_id) else {
                return false;
            };
            let is_owned_local_child = child_card
                .parent
                .as_ref()
                .is_some_and(|parent_ref| &parent_ref.thread_id == thread_id)
                || child_card.launched_by.as_ref().is_some_and(|lineage| {
                    lineage.environment_id.is_none()
                        && lineage.kind == goat2_contracts::LaunchLineageKind::Launch
                        && lineage.thread_id.as_str() == thread_id.as_str()
                });
            if !is_owned_local_child {
                return false;
            }
            let resolved_child_run = host
                .inner
                .screen
                .lookup_dispatched_input(thread_id, &wake.input_id)
                .filter(|(sender, _)| sender == &wake.child_thread_id)
                .map(|(_, run_id)| run_id)
                .or(wake.durable_child_run_id);
            let Some(child_run_id) = resolved_child_run else {
                return false;
            };
            // If this mid-run steer came from the exact child run already on `active_stack` (whose
            // own ancestry and inputs/steers have already been inspected before recursing here),
            // allow the mutual communication back-edge; never skip cycles on `RunStarted` or on
            // any different child run.
            if wake.is_steer
                && active_stack.contains(&(wake.child_thread_id.clone(), child_run_id.clone()))
            {
                continue;
            }
            // Recursively validate the EXACT child run that produced this wake (which also
            // validates the child's FullAccess ancestry, non-scheduled origin, every input/steer
            // of that child run, and the parent run that spawned/sent it).
            if !Box::pin(is_full_access_cua_run_inner(
                host,
                views,
                &wake.child_thread_id,
                &child_run_id,
                depth + 1,
                active_stack,
                verified_runs,
            ))
            .await
            {
                return false;
            }
        }

        true
    }
    .await;
    active_stack.remove(&key);
    if result {
        verified_runs.insert(key);
    }
    result
}

pub(crate) async fn is_full_access_cua_run_with_views(
    host: &Host,
    views: Option<&std::sync::Arc<crate::gate_log::LogViews<DeskEvents>>>,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> bool {
    let mut active_stack = std::collections::HashSet::new();
    let mut verified_runs = std::collections::HashSet::new();
    is_full_access_cua_run_inner(
        host,
        views,
        thread_id,
        run_id,
        0,
        &mut active_stack,
        &mut verified_runs,
    )
    .await
}

/// Whether `(thread_id, run_id)` qualifies for `RuntimeMode::FullAccess` Computer Use
/// auto-admission (zero `Allow GOAT to use ...` prompts for non-excluded apps).
pub(crate) async fn is_full_access_cua_run(
    host: &Host,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> bool {
    let views = host.cua_desk().map(|desk| &desk.views);
    is_full_access_cua_run_with_views(host, views, thread_id, run_id).await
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

    async fn active_run_full_access(&self, thread: &ThreadId) -> Option<bool> {
        let Some(host) = self.host() else {
            return Some(false);
        };
        let Some(run) = host.runtime_of(thread).and_then(|rt| rt.active_run) else {
            return Some(false);
        };
        Some(is_full_access_cua_run_with_views(&host, Some(&self.views), thread, &run).await)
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
