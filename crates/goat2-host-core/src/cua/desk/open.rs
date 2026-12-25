//! Opening the desk's requests in the thread's active run.

use super::*;

impl HostDesk {
    /// Opens the request `base` (or its next attempt after one closed undecided, or after a
    /// same-run revoke when `revoke_base` is set) in the thread's active run, once.
    // discipline-allow: suppression-reason moved unchanged from cua/desk.rs
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn open(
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

    // discipline-allow: suppression-reason moved unchanged from cua/desk.rs
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn open_with(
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
                    exact: false,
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

    pub(super) fn host(&self) -> Option<Host> {
        let inner = self.host.get()?.upgrade()?;
        Some(Host { inner })
    }

    /// The latest attempt's state in the thread. Only a decision counts as an answer (a cancel,
    /// expiry or withdrawal decides nothing, whatever option it carries: 5a review P1); a closed
    /// attempt without one (or an app approval superseded by a revoke) lets the next call open
    /// attempt n+1.
    pub(super) async fn state(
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
    pub(super) async fn state_with(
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
