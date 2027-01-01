//! Host methods for MCP access: Plan mode, fences, callers, secret handoffs and child ownership.

use goat2_contracts::{
    LogEvent, RequestId, RequestKind, RequestOutcome, SecretDelivery, ThreadCard, ThreadId,
    ThreadKind,
};
use goat2_host_ports::thread_rules::accepted_input;
use serde_json::json;

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::core::Host;
use crate::core::peer_exec::err;
use goat2_host_ports::core::mcp_ops::outside_client_for_caller;

impl Host {
    /// Whether `caller` runs in Plan mode (McpHost::is_plan_mode and caller_in_plan_mode): an outside
    /// MCP client never does.
    pub fn is_caller_in_plan_mode(&self, caller: &Caller) -> bool {
        outside_client_for_caller(caller).is_none()
            && self.is_thread_in_plan_mode(&caller.thread_id)
    }

    /// Host-authoritative check for whether `thread_id` is currently in read-only Plan mode.
    /// Always false while Plan is off (HostOptions::plan_mode_enabled): a thread saved in Plan runs as default.
    pub fn is_thread_in_plan_mode(&self, thread_id: &ThreadId) -> bool {
        if !self.inner.opts.plan_mode_enabled {
            return false;
        }
        let Some(card) = self.inner.store.card(thread_id) else {
            return false;
        };
        self.supplied_card_in_plan_mode(&card)
    }

    /// Evaluate the exact card being served, without reloading its fold from the store.
    pub fn supplied_card_in_plan_mode(&self, card: &ThreadCard) -> bool {
        if !self.inner.opts.plan_mode_enabled {
            return false;
        }
        if let Some(mode) = &card.engine.interaction_mode {
            return !matches!(mode, goat2_contracts::ProviderInteractionMode::Default);
        }
        if crate::core::is_plan_mode_card(card) {
            return true;
        }
        self.inner
            .providers
            .instance_launch_args_is_plan_mode(&card.engine.provider_instance_id)
    }

    /// `is_plan_mode_card` under the host switch: false for every card while Plan is off.
    pub fn card_in_plan_mode(&self, card: &ThreadCard) -> bool {
        self.inner.opts.plan_mode_enabled && crate::core::is_plan_mode_card(card)
    }

    /// Writes commit only while the caller's run is still the thread's active run (the MCP
    /// layer checks the caller once at admission; this fences a call that outlived its run).
    pub async fn fence(
        &self,
        caller: &Caller,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, Box<SurfaceResult>> {
        // Held through the commit: the actor ends the run under the same lock.
        let guard = self.fence_lock(&caller.thread_id).lock_owned().await;
        if let Some(remote) = crate::auth::active_remote_mcp() {
            if !self.inner.mcp.remote_mcp().config().enabled
                || caller.thread_id.as_str() != format!("client:remote:{}", remote.grant_id)
            {
                return Err(Box::new(err(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "Remote MCP Connect has been disabled or revoked.",
                )));
            }
            return Ok(guard);
        }
        if let Some(client) = outside_client_for_caller(caller) {
            if !self
                .inner
                .secrets
                .client_tokens()
                .is_active(&client.token_id)
            {
                return Err(Box::new(err(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "This GOAT MCP client token has been revoked or expired.",
                )));
            }
            return Ok(guard);
        }
        let active = self
            .runtime_of(&caller.thread_id)
            .and_then(|rt| rt.active_run);
        if active.as_ref() != Some(&caller.run_id) {
            return Err(Box::new(err(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "the calling run has ended, so nothing was written",
            )));
        }
        let tokens = self.inner.secrets.client_tokens();
        if crate::auth::active_aside_token().is_some_and(|token| !tokens.is_active(&token)) {
            return Err(Box::new(err(
                ErrorCode::Unauthenticated,
                "token_revoked",
                "This GOAT MCP client token has been revoked or expired.",
            )));
        }
        // The Pool's main bot writes only under this machine's quorum-confirmed brain fence.
        if caller.kind == ThreadKind::Bot
            && let Err(why) = crate::bot::output_allowed(self, &caller.thread_id).await
        {
            return Err(Box::new(err(
                ErrorCode::FailedPrecondition,
                "brain_fenced",
                why,
            )));
        }
        Ok(guard)
    }

    pub fn authorize_worktree_remover(&self, caller: &Caller) -> Result<(), Box<SurfaceError>> {
        let card = self.inner.store.card(&caller.thread_id).ok_or_else(|| {
            Box::new(SurfaceError::new(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
                false,
            ))
        })?;
        if !matches!(
            card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::FullAccess
        ) {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "Worktree removal requires full-access runtime mode",
                false,
            )));
        }
        Ok(())
    }

    /// Lend the caller run's slot while it waits on a child or person approval (see sched::RunSlot::park).
    pub fn park_caller(&self, caller: &Caller) -> Option<crate::core::sched::Parked> {
        let rt = self.runtime_of(&caller.thread_id)?;
        if rt.active_run.as_ref() != Some(&caller.run_id) {
            return None;
        }
        rt.run_slot.map(|slot| slot.park())
    }

    /// The whole log of a thread (keyed retries only; runs in spawn_blocking). A read failure
    /// is an error: a keyed write must not run when it cannot tell whether it already ran.
    pub async fn whole_log(
        &self,
        thread: &ThreadId,
    ) -> Result<Vec<goat2_contracts::LogLine>, Box<SurfaceResult>> {
        let store = self.inner.store.clone();
        let thread = thread.clone();
        let read = tokio::task::spawn_blocking(move || store.read_after(&thread, 0)).await;
        let failure = match read {
            Ok(Ok(lines)) => return Ok(lines),
            Ok(Err(e)) => e.to_string(),
            Err(e) => e.to_string(),
        };
        Err(Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            "log_unreadable",
            format!(
                "cannot read the thread log to check the key, so nothing was written: {failure}"
            ),
            true,
        )))
    }

    /// An earlier input to `thread` with this clientRequestId, from its whole log.
    pub async fn input_with_key(
        &self,
        thread: &ThreadId,
        key: &str,
    ) -> Result<Option<goat2_contracts::InputId>, Box<SurfaceResult>> {
        let lines = self.whole_log(thread).await?;
        let input = accepted_input(lines, |i| i.client_request_id == key);
        Ok(input.map(|i| i.input_id))
    }

    pub fn is_caller_run_active(&self, caller: &Caller) -> bool {
        self.runtime_of(&caller.thread_id)
            .and_then(|rt| {
                (!rt.stopping && rt.fenced.is_none())
                    .then_some(rt.active_run)
                    .flatten()
            })
            .as_ref()
            == Some(&caller.run_id)
    }

    pub async fn resolved_secret_outcome(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<RequestOutcome>, Box<SurfaceResult>> {
        if self.inner.store.fold(thread_id).is_some_and(|f| {
            f.open_requests
                .iter()
                .any(|r| r.request_id == *request_id && r.kind == RequestKind::Secret)
        }) {
            return Ok(None);
        }
        let lines = self.whole_log(thread_id).await?;
        Ok(lines.iter().rev().find_map(|l| match &l.event {
            LogEvent::RequestResolved(r) if r.request_id == *request_id => Some(r.outcome.clone()),
            _ => None,
        }))
    }

    pub async fn wait_for_secret_answer_confirm(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
        secret_rx: &mut tokio::sync::broadcast::Receiver<Option<ThreadId>>,
    ) {
        while self.has_in_flight_secret_answer(thread_id, request_id) {
            match secret_rx.recv().await {
                Ok(Some(_)) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Ok(None) | Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    }

    pub async fn finish_secret_handoff(
        &self,
        caller: &Caller,
        request_id: &RequestId,
        delivery: Option<SecretDelivery>,
        outcome: &RequestOutcome,
    ) -> SurfaceResult {
        let thread_id = &caller.thread_id;
        let _vault_fence =
            if *outcome == RequestOutcome::Saved && outside_client_for_caller(caller).is_none() {
                let permit = self.inner.secrets.memory().send_fence_read().await;
                if !crate::bot::capabilities::effective_thread_capabilities(self, thread_id)
                    .personal_vaults
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "capability_denied",
                        "This thread cannot access personal vaults.",
                    );
                }
                Some(permit)
            } else {
                None
            };
        match outcome {
            RequestOutcome::Saved => {
                let Some(secrets) = self.secret_requests() else {
                    return err(
                        ErrorCode::Internal,
                        "orchestration_error",
                        "The user saved the secret, but the secret store is not available.",
                    );
                };
                if delivery == Some(SecretDelivery::File) {
                    return match secrets.save_to_file(thread_id, request_id).await {
                        Ok(path) => SurfaceResult::ok(json!({
                            "status": "saved",
                            "requestId": request_id,
                            "file": path.to_string_lossy(),
                        })),
                        Err(e) => err(ErrorCode::Internal, "orchestration_error", e.to_string()),
                    };
                }
                match secrets.saved_ref(thread_id, request_id) {
                    Some(secret_ref) => SurfaceResult::ok(json!({
                        "status": "saved",
                        "requestId": request_id,
                        "secretRef": secret_ref.as_str(),
                    })),
                    None => err(
                        ErrorCode::Internal,
                        "orchestration_error",
                        "The user saved the secret, but it could not be read. Ask again with a new clientRequestId.",
                    ),
                }
            }
            RequestOutcome::Decided => self.run_there_result(thread_id, request_id).await,
            RequestOutcome::Decline => SurfaceResult::ok(json!({
                "status": "declined",
                "note": "The user declined. Do not ask in chat or another way; explain what is blocked and continue without it.",
            })),
            RequestOutcome::Expired => SurfaceResult::ok(json!({
                "status": "timed_out",
                "note": "No answer in time. Do not ask in chat; ask again with a new clientRequestId only if the secret is still needed.",
            })),
            _ => SurfaceResult::ok(json!({
                "status": "cancelled",
                "note": "The card closed. Ask again with a new clientRequestId only if the secret is still needed.",
            })),
        }
    }

    /// The person chose to run the step on the machine that has the Vault item.
    async fn run_there_result(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> SurfaceResult {
        let lines = match self.whole_log(thread_id).await {
            Ok(lines) => lines,
            Err(e) => return *e,
        };
        let machine = lines.iter().rev().find_map(|l| match &l.event {
            LogEvent::RequestResolved(r) if r.request_id == *request_id => {
                goat2_host_mesh::remote_vault::host::run_there_machine(r.option_id.as_deref())
                    .map(str::to_owned)
            }
            _ => None,
        });
        let Some(machine) = machine else {
            return SurfaceResult::ok(json!({ "status": "cancelled" }));
        };
        let links = self.inner.mesh.pen_links();
        let name = links
            .and_then(|links| links.name_and_path(&machine))
            .map_or_else(|| machine.clone(), |(name, _)| name);
        SurfaceResult::ok(goat2_host_ports::mcp::remote_vault::run_there_result(
            request_id.as_str(),
            &machine,
            &name,
        ))
    }

    /// The caller's own child, or a refusal.
    /// card.parent is immutable; a future reparent must hold the old parent's fence lock.
    pub fn own_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
    ) -> Result<ThreadCard, Box<SurfaceResult>> {
        let card = self.readable_local_thread(child)?;
        if card.parent.as_ref().map(|p| &p.thread_id) != Some(&caller.thread_id) {
            return Err(Box::new(err(
                ErrorCode::PermissionDenied,
                "not_your_child",
                "a thread may only act on its own children",
            )));
        }
        Ok(card)
    }

    pub fn is_owned_child_or_launch(&self, caller_thread_id: &ThreadId, card: &ThreadCard) -> bool {
        let is_child = card.parent.as_ref().map(|p| &p.thread_id) == Some(caller_thread_id);
        let is_local_launch = self
            .inner
            .mesh
            .remote_dispatch()
            .is_local_launch_of(caller_thread_id, &card.id);
        let is_launched_by = card.launched_by.as_ref().is_some_and(|l| {
            l.environment_id.is_none() && l.thread_id.as_str() == caller_thread_id.as_str()
        });
        is_child || is_local_launch || is_launched_by
    }

    pub fn own_child_or_launch(
        &self,
        caller: &Caller,
        target: &ThreadId,
    ) -> Result<ThreadCard, Box<SurfaceResult>> {
        let card = self.readable_local_thread(target)?;
        if outside_client_for_caller(caller).is_some() {
            return Ok(card);
        }
        if !self.is_owned_child_or_launch(&caller.thread_id, &card) {
            return Err(Box::new(err(
                ErrorCode::PermissionDenied,
                "not_your_child",
                "a thread may only act on its own children",
            )));
        }
        Ok(card)
    }

    /// Any local thread: reads (`thread.read/status/wait/turn_diff`) reach every thread on this host as
    /// in GOAT 1 (docs/lanes/MCP-T3.md section 1), and so does `thread.send` within the caller's
    /// runtime mode; other writes keep [Self::own_child_or_launch].
    pub fn readable_local_thread(
        &self,
        target: &ThreadId,
    ) -> Result<ThreadCard, Box<SurfaceResult>> {
        self.inner.store.card(target).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("no thread {target}"),
            ))
        })
    }
}
