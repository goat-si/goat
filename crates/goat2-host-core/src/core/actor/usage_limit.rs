//! Actor methods: `EngineEvent::UsageLimited` -> thread-level `RequestKind::UsageLimit`
//! lifecycle, `HostSettings.snooze_limited_threads`, and `HostSettings.auto_resume_limited_threads`.

use super::*;

const USAGE_LIMIT_REQ_PREFIX: &str = "usage_limit:";
const RETRY_INPUT_PREFIX: &str = "retry:";
const DEFAULT_USAGE_LIMIT_SUMMARY: &str = "Usage limit reached.";

/// Outcome of an auto-resume attempt triggered by `thread_actions::timers`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoResumeOutcome {
    /// Resumed (or the usage-limit request is already gone / inputless and cleanly withdrawn).
    Done,
    /// Not eligible right now (setting off, held, busy, archived, other asks open, or not due).
    Skip,
    /// Transient admission/store failure; timer should retry with backoff.
    Retry,
}

/// Deterministic request id for a thread-level `RequestKind::UsageLimit` request (`run_id: None`).
/// Run-scoped limits encode `(generation, run_id)` so auto-resume and bot watchdog catch-up know
/// the exact originating run durably across restarts without guessing from history.
pub(crate) fn usage_limit_request_id(run_id: Option<&RunId>, generation: u32) -> RequestId {
    match run_id {
        Some(run_id) => RequestId::new(format!(
            "{USAGE_LIMIT_REQ_PREFIX}{}:{run_id}",
            generation.max(1)
        )),
        None => RequestId::new(format!("{USAGE_LIMIT_REQ_PREFIX}session:{}", new_id("ul"))),
    }
}

/// Parse `(generation, origin_run_id)` from a run-scoped `usage_limit:<gen>:<run_id>` id.
/// Session-level (`usage_limit:session:...`) and unrelated ids return `None`.
pub(crate) fn parse_usage_limit_request_id(request_id: &RequestId) -> Option<(u32, RunId)> {
    let rest = request_id.as_str().strip_prefix(USAGE_LIMIT_REQ_PREFIX)?;
    let (gen_str, run_str) = rest.split_once(':')?;
    let generation: u32 = gen_str.parse().ok()?;
    (!run_str.is_empty()).then(|| (generation, RunId::new(run_str)))
}

/// Originating run id encoded in a `RequestKind::UsageLimit` request id, if any.
pub(crate) fn parse_usage_limit_run_id(request_id: &RequestId) -> Option<RunId> {
    parse_usage_limit_request_id(request_id).map(|(_, run_id)| run_id)
}

/// Deterministic retry input id persisted on `QueuedInput.input_id` (survives checkpoints and
/// compaction) so partial-admission holds and single-run replay grouping remain durable.
/// Strips any prior `retry:<prev_run>:` prefix so consecutive usage-limit retries stay bounded.
pub(crate) fn retry_input_id(origin_run_id: &RunId, original_input_id: &InputId) -> InputId {
    let mut leaf = original_input_id.as_str();
    while let Some(rest) = leaf.strip_prefix(RETRY_INPUT_PREFIX) {
        let Some((prev_run, next)) = rest.split_once(':') else {
            break;
        };
        if prev_run.is_empty() || next.is_empty() {
            break;
        }
        leaf = next;
    }
    InputId::new(format!("{RETRY_INPUT_PREFIX}{origin_run_id}:{leaf}"))
}

/// Originating run id of a `retry:<origin_run_id>:<orig_input_id>` queued input, if any.
pub(crate) fn retry_origin_run_of_input(input_id: &InputId) -> Option<&str> {
    let rest = input_id.as_str().strip_prefix(RETRY_INPUT_PREFIX)?;
    let (run_str, orig_str) = rest.split_once(':')?;
    (!run_str.is_empty() && !orig_str.is_empty()).then_some(run_str)
}

/// True when `input_id` is a retry admission belonging to `origin_run_id`.
pub(crate) fn is_retry_input_for(input_id: &InputId, origin_run_id: &RunId) -> bool {
    retry_origin_run_of_input(input_id) == Some(origin_run_id.as_str())
}

/// True when `fold` has an open run-scoped `RequestKind::UsageLimit` request AND at least one
/// pending input belonging to that retry admission: holds `maybe_start()` until every input of the
/// retried run is durably admitted and the usage-limit request is withdrawn.
pub(super) fn usage_limit_retry_pending_in(fold: &goat2_contracts::Fold) -> bool {
    let pending = pending_in(fold);
    if pending.is_empty() {
        return false;
    }
    fold.open_requests
        .iter()
        .filter(|r| r.kind == RequestKind::UsageLimit)
        .filter_map(|r| parse_usage_limit_run_id(&r.request_id))
        .any(|origin_run_id| {
            pending
                .iter()
                .any(|q| is_retry_input_for(&q.input_id, &origin_run_id))
        })
}

/// Pick the authoritative open `RequestKind::UsageLimit` request (highest generation, or newest).
pub(crate) fn active_usage_limit_request(
    open_requests: &[RequestOpened],
) -> Option<&RequestOpened> {
    open_requests
        .iter()
        .enumerate()
        .filter(|(_, r)| r.kind == RequestKind::UsageLimit)
        .max_by_key(|(idx, r)| {
            let has_expiry = r.expires_at.is_some();
            let generation = parse_usage_limit_request_id(&r.request_id).map_or(0, |(g, _)| g);
            (has_expiry, generation, *idx)
        })
        .map(|(_, r)| r)
}

fn usage_limit_summary(message: &str) -> String {
    let trimmed = message.trim();
    let text = if trimmed.is_empty() {
        DEFAULT_USAGE_LIMIT_SUMMARY
    } else {
        trimmed
    };
    goat2_contracts::text::clamp_chars(text, goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS)
}

fn usage_limit_request_opened(
    request_id: RequestId,
    summary: String,
    expires_at: Option<String>,
) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id,
        run_id: None,
        item_id: None,
        kind: RequestKind::UsageLimit,
        summary,
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

impl Actor {
    /// True when the thread currently has an open `RequestKind::UsageLimit` request.
    pub(super) fn has_open_usage_limit(&self) -> bool {
        self.host.inner.store.fold(&self.id).is_some_and(|fold| {
            fold.open_requests
                .iter()
                .any(|r| r.kind == RequestKind::UsageLimit)
        })
    }

    /// True when a partial retry admission for an open `RequestKind::UsageLimit` is queued and
    /// waiting for all original inputs to finish admitting before starting.
    pub(super) fn usage_limit_retry_pending(&self) -> bool {
        self.host
            .inner
            .store
            .fold(&self.id)
            .is_some_and(|fold| usage_limit_retry_pending_in(&fold))
    }

    /// The run id eligible for manual `RetryThread` due to an open run-scoped `UsageLimit`
    /// request while the actor is idle.
    pub(super) fn usage_limited_retryable_run(&self) -> Option<RunId> {
        if !matches!(self.phase, Phase::Idle) {
            return None;
        }
        let fold = self.host.inner.store.fold(&self.id)?;
        let req = active_usage_limit_request(&fold.open_requests)?;
        parse_usage_limit_run_id(&req.request_id)
    }

    /// Resolve a normalized RFC 3339 reset time from an explicit provider timestamp, falling back
    /// to the latest future `resets_at` among exhausted windows in the host's live usage snapshot.
    pub(super) fn resolve_usage_limit_reset_at(
        &self,
        explicit: Option<&str>,
        now_ms: i64,
    ) -> Option<String> {
        if let Some(raw) = explicit
            && let Some(ms) = crate::thread_actions::rules::parse_ms(raw)
        {
            return Some(crate::thread_actions::format_ms(ms));
        }
        let card = self.host.inner.store.card(&self.id)?;
        let snapshot = self
            .host
            .inner
            .providers
            .latest_usage(card.engine.provider_instance_id.as_str())?;
        if matches!(
            snapshot.status,
            Some(
                goat2_contracts::ProviderUsageStatus::Unavailable
                    | goat2_contracts::ProviderUsageStatus::Stale
            )
        ) {
            return None;
        }
        snapshot
            .windows
            .iter()
            .filter(|w| w.exhausted.unwrap_or(w.used_percent >= 100.0))
            .filter_map(|w| {
                let at = w.resets_at.as_deref()?;
                let ms = crate::thread_actions::rules::parse_ms(at)?;
                (ms > now_ms).then_some(ms)
            })
            .max()
            .map(crate::thread_actions::format_ms)
    }

    /// Handle `EngineEvent::UsageLimited` (or `ProviderRetry` with `ProviderFailureClass::UsageLimit`):
    /// opens a thread-level `RequestKind::UsageLimit` request (`run_id: None`, `expires_at` = reset
    /// time when known) and, if `HostSettings.snooze_limited_threads` is enabled with a future
    /// reset time, snoozes the thread until reset.
    pub(super) fn on_usage_limited(
        &mut self,
        turn_id: Option<String>,
        message: String,
        reset_at: Option<String>,
    ) {
        let run_id = match (&turn_id, &self.phase) {
            (Some(turn), Phase::Running(run)) if run.turn_id == *turn => {
                Some(Some(run.run_id.clone()))
            }
            (Some(_), _) => None,
            (None, _) => Some(None),
        };
        let Some(run_id) = run_id else {
            tracing::debug!(
                thread = %self.id,
                "usage limit for a turn that is not running: dropped"
            );
            return;
        };
        let now_ms = crate::thread_actions::now_ms();
        let resolved_reset = self.resolve_usage_limit_reset_at(reset_at.as_deref(), now_ms);
        if let Phase::Running(run) = &mut self.phase
            && run_id.as_ref() == Some(&run.run_id)
        {
            run.usage_limited = true;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return;
        };
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        let summary = usage_limit_summary(&message);
        let existing: Vec<&RequestOpened> = fold
            .open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::UsageLimit)
            .collect();
        let mut events = Vec::new();
        if existing.is_empty() {
            let request_id = usage_limit_request_id(run_id.as_ref(), 1);
            events.push(LogEvent::RequestOpened(usage_limit_request_opened(
                request_id,
                summary,
                resolved_reset.clone(),
            )));
        } else if let Some(ref next_reset) = resolved_reset {
            let already_matches = existing.iter().any(|r| {
                r.expires_at.as_deref() == Some(next_reset.as_str())
                    && parse_usage_limit_run_id(&r.request_id) == run_id
            });
            if !already_matches {
                let next_gen = existing
                    .iter()
                    .filter_map(|r| parse_usage_limit_request_id(&r.request_id).map(|(g, _)| g))
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1);
                let new_id = usage_limit_request_id(run_id.as_ref(), next_gen);
                // Prefix-crash-safe order: write RequestOpened(new) BEFORE RequestResolved(old) so
                // a mid-batch crash never leaves the thread without a durable usage_limit trigger.
                events.push(LogEvent::RequestOpened(usage_limit_request_opened(
                    new_id,
                    summary,
                    Some(next_reset.clone()),
                )));
                for old in &existing {
                    events.push(LogEvent::RequestResolved(RequestResolved {
                        request_id: old.request_id.clone(),
                        outcome: RequestOutcome::Withdrawn,
                        option_id: None,
                        text: Some("usage limit reset time updated".to_owned()),
                        answers: None,
                    }));
                }
            }
        }
        if self.host.inner.settings.get().snooze_limited_threads
            && let Some(ref until) = resolved_reset
            && let Some(until_ms) = crate::thread_actions::rules::parse_ms(until)
            && until_ms > now_ms
        {
            let existing_snooze_ms = card
                .snoozed_until
                .as_deref()
                .and_then(crate::thread_actions::rules::parse_ms);
            let active_manual_snooze = self.usage_limit_snooze.is_none()
                && existing_snooze_ms.is_some_and(|existing_ms| existing_ms > now_ms);
            let already_snoozed_longer =
                existing_snooze_ms.is_some_and(|existing_ms| existing_ms >= until_ms);
            let blocking_open = fold
                .open_requests
                .iter()
                .any(|r| !matches!(r.kind, RequestKind::Question | RequestKind::UsageLimit));
            let already_attempted =
                self.usage_limit_snooze_attempted_until.as_deref() == Some(until.as_str());
            if card.archived_at.is_none()
                && !blocking_open
                && !active_manual_snooze
                && !already_snoozed_longer
                && !already_attempted
            {
                let snoozed_at = crate::thread_actions::format_ms(now_ms);
                events.push(LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        snoozed_until: Some(Some(until.clone())),
                        snoozed_at: Some(Some(snoozed_at.clone())),
                        ..Default::default()
                    },
                )));
                self.usage_limit_snooze = Some((until.clone(), snoozed_at));
                self.usage_limit_snooze_attempted_until = Some(until.clone());
            }
        }
        if !events.is_empty() {
            self.append(events);
        }
    }

    /// Build `RequestResolved(Withdrawn)` events for every open `RequestKind::UsageLimit` request
    /// on this thread, plus an optional snooze clear if the current snooze is still owned by this
    /// actor's usage-limit snooze.
    pub(super) fn withdraw_usage_limit_events(&mut self, why: &str) -> Vec<LogEvent> {
        let mut events = Vec::new();
        if let Some(fold) = self.host.inner.store.fold(&self.id) {
            for r in &fold.open_requests {
                if r.kind == RequestKind::UsageLimit {
                    events.push(LogEvent::RequestResolved(RequestResolved {
                        request_id: r.request_id.clone(),
                        outcome: RequestOutcome::Withdrawn,
                        option_id: None,
                        text: Some(why.to_owned()),
                        answers: None,
                    }));
                }
            }
        }
        if let Some((owned_until, owned_at)) = self.usage_limit_snooze.take()
            && let Some(card) = self.host.inner.store.card(&self.id)
            && card.snoozed_until.as_deref() == Some(owned_until.as_str())
            && card.snoozed_at.as_deref() == Some(owned_at.as_str())
        {
            events.push(LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    snoozed_until: Some(None),
                    snoozed_at: Some(None),
                    ..Default::default()
                },
            )));
        }
        self.usage_limit_snooze_attempted_until = None;
        events
    }

    /// Withdraw open `RequestKind::UsageLimit` requests (and any usage-limit-owned snooze) when
    /// the limit clears mid-run or on provider switch.
    pub(super) fn on_usage_limit_cleared(&mut self, why: &str) {
        let events = self.withdraw_usage_limit_events(why);
        if !events.is_empty() {
            self.append(events);
        }
    }

    /// Replay every input of `origin_run_id` into the queue under deterministic
    /// `retry:<origin_run_id>:<orig_input_id>` input ids, keeping the `UsageLimit` request open
    /// until ALL retry inputs are durably persisted on disk (prefix-crash-safe), then withdraw
    /// the `UsageLimit` request and call `maybe_start()`.
    ///
    /// Returns `Ok(true)` if inputs were queued (or already queued) and withdrawn, `Ok(false)` if
    /// the originating run had no inputs in the log.
    #[inline(never)]
    pub(super) fn retry_usage_limited_run(
        &mut self,
        origin_run_id: RunId,
        withdraw_reason: String,
        expired_snooze_reset: Option<String>,
        automatic: bool,
    ) -> BoxFuture<'_, Result<bool, Refusal>> {
        Box::pin(self.retry_usage_limited_run_inner(
            origin_run_id,
            withdraw_reason,
            expired_snooze_reset,
            automatic,
        ))
    }

    pub(super) async fn retry_usage_limited_run_inner(
        &mut self,
        origin_run_id: RunId,
        withdraw_reason: String,
        expired_snooze_reset: Option<String>,
        automatic: bool,
    ) -> Result<bool, Refusal> {
        let lines = self
            .host
            .store()
            .read_after(&self.id, 0)
            .map_err(|_| Refusal::new(Reason::Internal, "could not read the thread's log"))?;
        let input_ids: Vec<InputId> = lines
            .iter()
            .find_map(|line| match &line.event {
                LogEvent::RunStarted(started) if started.run_id == origin_run_id => {
                    Some(started.input_ids.clone())
                }
                _ => None,
            })
            .unwrap_or_default();
        let resent_clients: std::collections::HashSet<&str> = lines
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::InputAccepted(accepted) => Some(accepted.client_request_id.as_str()),
                _ => None,
            })
            .collect();
        let resent_ids: std::collections::HashSet<&InputId> = lines
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::InputAccepted(accepted) => Some(&accepted.input_id),
                _ => None,
            })
            .collect();
        let inputs: Vec<InputAccepted> = input_ids
            .iter()
            .filter_map(|id| {
                lines.iter().find_map(|line| match &line.event {
                    LogEvent::InputAccepted(accepted) if &accepted.input_id == id => {
                        Some(accepted.clone())
                    }
                    _ => None,
                })
            })
            .collect();
        if inputs.is_empty() {
            return Ok(false);
        }
        let pending: Vec<InputAccepted> = inputs
            .into_iter()
            .filter(|accepted| {
                let rid = retry_input_id(&origin_run_id, &accepted.input_id);
                !resent_ids.contains(&rid) && !resent_clients.contains(rid.as_str())
            })
            .collect();
        // Admit every missing retry input BEFORE withdrawing the UsageLimit request so every
        // JSONL crash prefix keeps the durable trigger open and suppresses premature starts.
        for accepted in pending {
            let rid = retry_input_id(&origin_run_id, &accepted.input_id);
            let client_request_id = rid.as_str().to_owned();
            let from = match accepted.from {
                InputSource::Child { .. } => InputSource::System,
                from => from,
            };
            self.accept_with_retry(
                NewInput {
                    caller_run: None,
                    from,
                    created_by: accepted.created_by,
                    sender_thread_id: accepted.sender_thread_id,
                    creation_source: accepted.creation_source,
                    text: accepted.text,
                    attachments: accepted.attachments,
                    context_records: accepted.context_records,
                    mode: Some(InputMode::Followup),
                    client_request_id,
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    model_override: accepted.model_override,
                },
                rid,
                automatic,
            )
            .await?;
        }
        let mut finish_events = Vec::new();
        if let Some(fold) = self.host.inner.store.fold(&self.id) {
            for r in &fold.open_requests {
                if r.kind == RequestKind::UsageLimit {
                    finish_events.push(LogEvent::RequestResolved(RequestResolved {
                        request_id: r.request_id.clone(),
                        outcome: RequestOutcome::Withdrawn,
                        option_id: None,
                        text: Some(withdraw_reason.clone()),
                        answers: None,
                    }));
                }
            }
        }
        if let Some(reset_at) = expired_snooze_reset.as_deref()
            && let Some(card) = self.host.inner.store.card(&self.id)
            && card.snoozed_until.as_deref() == Some(reset_at)
        {
            finish_events.push(LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    snoozed_until: Some(None),
                    snoozed_at: Some(None),
                    last_snooze_wake_at: Some(Some(reset_at.to_owned())),
                    ..Default::default()
                },
            )));
        }
        if !finish_events.is_empty() && self.append(finish_events).is_none() {
            return Err(fenced_refusal());
        }
        self.usage_limit_snooze = None;
        self.usage_limit_snooze_attempted_until = None;
        self.publish_wait(None);
        self.maybe_start();
        Ok(true)
    }

    /// Timer-driven auto-resume for a usage-limited thread once its `reset_at` has passed and
    /// `HostSettings.auto_resume_limited_threads` is enabled.
    #[inline(never)]
    pub(super) fn auto_resume_usage_limited(
        &mut self,
        request_id: RequestId,
        reset_at: String,
    ) -> BoxFuture<'_, AutoResumeOutcome> {
        Box::pin(self.auto_resume_usage_limited_inner(request_id, reset_at))
    }

    pub(super) async fn auto_resume_usage_limited_inner(
        &mut self,
        request_id: RequestId,
        reset_at: String,
    ) -> AutoResumeOutcome {
        if !self.host.inner.settings.get().auto_resume_limited_threads {
            return AutoResumeOutcome::Skip;
        }
        if self.deleted || self.is_fenced() || !matches!(self.phase, Phase::Idle) || self.held {
            return AutoResumeOutcome::Skip;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return AutoResumeOutcome::Done;
        };
        if card.archived_at.is_some() {
            return AutoResumeOutcome::Skip;
        }
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return AutoResumeOutcome::Done;
        };
        if !fold
            .open_requests
            .iter()
            .all(|r| r.kind == RequestKind::UsageLimit)
        {
            return AutoResumeOutcome::Skip;
        }
        let Some(req) = fold
            .open_requests
            .iter()
            .rev()
            .find(|r| r.request_id == request_id)
        else {
            return AutoResumeOutcome::Done;
        };
        if req.expires_at.as_deref() != Some(reset_at.as_str()) {
            return AutoResumeOutcome::Skip;
        }
        let now_ms = crate::thread_actions::now_ms();
        if crate::thread_actions::rules::parse_ms(&reset_at).is_none_or(|ms| ms > now_ms) {
            return AutoResumeOutcome::Skip;
        }
        let Some(origin_run_id) = parse_usage_limit_run_id(&req.request_id) else {
            // Session-level usage limit with no originating run: withdraw cleanly on reset.
            self.on_usage_limit_cleared("usage limit reset");
            return AutoResumeOutcome::Done;
        };
        let pending = pending_in(&fold);
        let has_partial_retry = pending
            .iter()
            .any(|q| is_retry_input_for(&q.input_id, &origin_run_id));
        if !pending.is_empty() && !has_partial_retry {
            return AutoResumeOutcome::Skip;
        }
        match self
            .retry_usage_limited_run(
                origin_run_id,
                "usage limit reset; auto-resuming".to_owned(),
                Some(reset_at),
                true,
            )
            .await
        {
            Ok(true) => AutoResumeOutcome::Done,
            Ok(false) => {
                self.on_usage_limit_cleared("usage limit reset");
                AutoResumeOutcome::Done
            }
            Err(refusal) => {
                tracing::warn!(
                    thread = %self.id,
                    code = %refusal.code.as_str(),
                    message = %refusal.message,
                    "auto-resume of usage-limited thread failed"
                );
                if matches!(
                    refusal.code,
                    Reason::ThreadNotFound | Reason::NotAllowed | Reason::RestartRequired
                ) {
                    AutoResumeOutcome::Skip
                } else {
                    AutoResumeOutcome::Retry
                }
            }
        }
    }
}
