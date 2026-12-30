//! Shared local and peer thread mutations: set_model, resend/archive cleanup, and organize.

use goat2_contracts::{
    RequestId, RequestKind, RequestOutcome, RuntimeMode, ThreadId, ThreadOrganizeInput,
    limits::REQUEST_CONTEXT_MAX_CHARS, text::clamp_chars,
};
use serde_json::json;

use super::{err, internal, refusal_to_surface};
use crate::api::{Command, ErrorCode, ResendChoice, SurfaceResult, ThreadModelSelectionPatch};
use crate::core::Host;
use crate::core::actor::{Msg, Resolution};
use crate::core::commands::ask;

fn resend_resolution(
    request_id: RequestId,
    outcome: RequestOutcome,
    text: String,
    answered_by: String,
) -> Resolution {
    Resolution {
        request_id,
        outcome,
        option_id: None,
        text: Some(clamp_chars(&text, REQUEST_CONTEXT_MAX_CHARS)),
        answers: None,
        answered_by: Some(answered_by),
    }
}

impl Host {
    /// Shared local & remote-peer execution for `thread.set_model`, delegating to `ChangeThread`.
    pub async fn apply_thread_set_model(
        &self,
        id: &ThreadId,
        patch: ThreadModelSelectionPatch,
        client_request_id: String,
        ceiling: RuntimeMode,
        own_running_guard: bool,
    ) -> SurfaceResult {
        if client_request_id.trim().is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "clientRequestId is required",
            );
        }
        let Some(card) = self.store().card(id) else {
            return err(ErrorCode::NotFound, "thread_not_found", "thread not found");
        };
        if card.archived_at.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "thread_archived",
                "Cannot change model on an archived thread.",
            );
        }
        if crate::bot::registry::primary_bot_of_thread(self, id).is_some() {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "Use bot.update to change a bot's primary default model.",
            );
        }
        if crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode) {
            return err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                "Target thread runtime mode exceeds caller ceiling.",
            );
        }
        let selection =
            match goat2_host_ports::core::mcp_ops::resolve_thread_set_model_selection(&card, patch)
            {
                Ok(sel) => sel,
                Err(msg) => return err(ErrorCode::InvalidRequest, "invalid_params", msg),
            };
        if let Err(r) = goat2_host_ports::control::settings::check_provider_allowed_surface(
            &self.inner.providers,
            selection.instance_id.as_str(),
        ) {
            return *r;
        }
        if (own_running_guard || card.active_run_id.is_some())
            && selection.instance_id != card.engine.provider_instance_id
        {
            return err(
                ErrorCode::FailedPrecondition,
                "provider_switch_busy",
                "Cannot switch providers while the thread has an active run; wait for idle or call thread.interrupt first.",
            );
        }
        let frame = Command::ChangeThread {
            req_id: client_request_id.clone(),
            client_request_id,
            thread_id: id.clone(),
            model_selection: Some(selection),
            runtime_mode: None,
            interaction_mode: None,
            follow_up_mode: None,
            machine: None,
        };
        match crate::core::commands::handle(self, frame).await {
            Ok(_) => match self.store().card(id) {
                Some(updated) => SurfaceResult::ok(json!({
                    "threadId": updated.id,
                    "modelSelection": updated.engine.model_selection,
                    "sequence": updated.applied_seq,
                })),
                None => err(ErrorCode::NotFound, "thread_not_found", "thread not found"),
            },
            Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
        }
    }

    /// Answers thread `id`'s pending "The engine could not start. Retry or drop?" with `choice`
    /// as `answered_by`, never when the thread runs above `ceiling` (checked in its actor). Only
    /// that hold: nothing reached the engine, so a resend is safe. A "Not sure a message reached
    /// the agent" hold stays with the person (a resend could do the work twice). Local and peer
    /// `thread.resend` both end here.
    pub async fn apply_thread_resend(
        &self,
        id: &ThreadId,
        choice: ResendChoice,
        ceiling: RuntimeMode,
        answered_by: String,
    ) -> SurfaceResult {
        let Some(fold) = self.inner.store.fold(id) else {
            return err(ErrorCode::NotFound, "thread_not_found", "thread not found");
        };
        let resends: Vec<_> = fold
            .open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Resend)
            .collect();
        let Some(hold) = resends
            .iter()
            .find(|r| r.summary == crate::core::actor::START_FAILED_SUMMARY)
        else {
            if !resends.is_empty() {
                return err(
                    ErrorCode::PermissionDenied,
                    "human_required",
                    format!(
                        "Thread {id} asks whether to resend a message that may already have reached its agent; only the person resends or drops that."
                    ),
                );
            }
            return err(
                ErrorCode::FailedPrecondition,
                "no_pending_resend",
                format!(
                    "Thread {id} has no pending \"The engine could not start. Retry or drop?\"; nothing was changed."
                ),
            );
        };
        let request_id = hold.request_id.clone();
        let run_id = hold.run_id.clone();
        let outcome = match choice {
            ResendChoice::Resend => RequestOutcome::Resend,
            ResendChoice::Drop => RequestOutcome::Dropped,
        };
        let resolution = resend_resolution(
            request_id.clone(),
            outcome,
            format!("{} by {answered_by}", choice.as_str()),
            answered_by,
        );
        match ask(self, id, |tx| {
            Msg::ResolveWithCeiling(resolution, ceiling, tx)
        })
        .await
        {
            Ok(()) => SurfaceResult::ok(json!({
                "threadId": id,
                "choice": choice.as_str(),
                "requestId": request_id,
                "runId": run_id,
            })),
            Err(r) => refusal_to_surface(r),
        }
    }

    /// An archived thread asks nobody to resend any more: every open Retry or drop of thread `id`
    /// is dropped (its held messages are discarded), recorded as dropped by `by`, each only
    /// while the thread's runtime mode is within `ceiling` (checked in its actor, as the archive
    /// was): a raise between the archive and the drop leaves the hold for the person.
    pub async fn drop_resends_on_archive(&self, id: &ThreadId, by: &str, ceiling: RuntimeMode) {
        // The side chats the archive took along are archived too.
        let mut threads = vec![id.clone()];
        threads.extend(
            self.inner
                .store
                .cards()
                .into_iter()
                .filter(|side| side.side_chat_of.as_ref() == Some(id) && side.archived_at.is_some())
                .map(|side| side.id),
        );
        for thread in threads {
            let Some(fold) = self.inner.store.fold(&thread) else {
                continue;
            };
            for hold in fold
                .open_requests
                .into_iter()
                .filter(|r| r.kind == RequestKind::Resend)
            {
                let resolution = resend_resolution(
                    hold.request_id,
                    RequestOutcome::Dropped,
                    format!("dropped: the thread was archived by {by}"),
                    by.to_owned(),
                );
                if let Err(refusal) = ask(self, &thread, |tx| {
                    Msg::ResolveWithCeiling(resolution, ceiling.clone(), tx)
                })
                .await
                {
                    tracing::warn!(target: "goat2_host_core::core::mcp_ops", thread = %thread, reason = %refusal.message, "an archived thread's Retry or drop stayed open");
                }
            }
        }
    }

    /// Atomically applies an outside client's `pin` / `unpin` / `archive` / `unarchive` action
    /// under the target thread's card write lock (`append_decided`) so a concurrent runtime-mode
    /// raise can never race past the client's ceiling. A peer's `thread.organize` with `host`
    /// runs here too, under the caller's ceiling (remote_dispatch `handle_remote_organize`).
    pub fn apply_outside_client_organize(
        &self,
        id: &ThreadId,
        action: ThreadOrganizeInput,
        ceiling: &RuntimeMode,
    ) -> SurfaceResult {
        use crate::thread_actions::direct_organize::{Decision, denied_side};
        let is_unarchive = matches!(action, ThreadOrganizeInput::Unarchive { .. });
        if is_unarchive
            && crate::bot::registry::bot_of_thread(self, id)
                .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "restore the bot before unarchiving its session thread",
            );
        }
        let archive = matches!(action, ThreadOrganizeInput::Archive { .. });
        if (archive || is_unarchive)
            && let Some(main) = self.inner.store.card(id)
            && let Some(error) = denied_side(&main, archive, ceiling, || self.inner.store.cards())
        {
            return error;
        }
        let mut decision = Decision::default();
        // Decided under the thread's write lock: a fenced call changes nothing after its deadline.
        let passed = goat2_host_ports::brain_deadline::call_brain_deadline_passed;
        let mut fenced = false;
        let written = self.append_decided(id, |card| {
            fenced = passed();
            match fenced {
                true => Vec::new(),
                false => decision.events(&action, card, ceiling),
            }
        });
        if fenced {
            return crate::bot::pool_brain::deadline_refusal();
        }
        if let Some(error) = decision.refusal {
            return error;
        }
        let changed = match written {
            Ok(appended) => appended.is_some(),
            Err(error) => return internal(error),
        };
        let mut closed = Vec::new();
        if changed && archive {
            closed.push(id.clone());
        }
        if changed && let Some(cascade) = decision.cascade {
            for side in self
                .inner
                .store
                .cards()
                .into_iter()
                .filter(|side| side.side_chat_of.as_ref() == Some(id))
            {
                let appended = self.append_decided(&side.id, |card| match passed() {
                    true => Vec::new(),
                    false => cascade.side_change(card, ceiling),
                });
                if cascade.archive && matches!(appended, Ok(Some(_))) {
                    closed.push(side.id);
                }
            }
        }
        crate::core::commands::spawn_release_thread_devices(self, closed.clone());
        crate::core::commands::spawn_close_thread_terminals(self, closed);
        match self.inner.store.card(id) {
            Some(card) => SurfaceResult::ok(json!({ "sequence": card.applied_seq })),
            None => err(ErrorCode::NotFound, "thread_not_found", "thread not found"),
        }
    }
}
