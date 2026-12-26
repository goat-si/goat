//! Turn admission: starting turns and continuations, steering, and the queues they replay.
//!
//! Ports `admission`, `startContinuation`, `submit`, `startTurn`, `routeQueued` and `steer` of
//! `apps/engine-helper/src/engines/opencode/session.ts:373-394,625-803`. Each TS `setImmediate` is a
//! spawned task that first yields, so a start or steer answer is returned before what follows it.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use goat2_contracts::{ProviderInteractionMode, ProviderOptionSelectionValue};
use goat2_engine_api::{SteerResult, TurnOutcome, TurnStartResult};
use serde_json::{Map, Value, json};
use tokio::sync::watch;

use super::{
    Inner,
    api::{READ_TIMEOUT, Submission, within},
    route::idle_outcome,
    state::{
        Admission, Background, State, SteerReceipt, Turn, kind, message_id, parsed_model, props,
        text,
    },
};
use crate::{
    runtime::http::HttpError,
    seam::{Input, LogLevel, Settings},
    v1::{
        attachments::prompt_parts,
        permissions::{
            Parent, Rule, child_policy, has_written_policy, owns_plan_deny,
            parent_permission_bases, parse_rules, permission_update_needed, rules_json,
            session_policy,
        },
    },
};

/// The text a continuation carries (`continuation_requested`).
pub(super) const BACKGROUND_WORK: &str = "OpenCode background work";
const UNOWNED: &str = "OpenCode session has an unowned active turn";
const CONTINUATION_MODE: &str = "OpenCode continuation settings differ from the running execution";
const POLICY_UNREADABLE: &str = "OpenCode session policy could not be read";
const POLICY_REFUSED: &str = "OpenCode declined the session policy of this mode";
const POLICY_UNCERTAIN: &str = "OpenCode session policy could not be confirmed";
/// How often a child is read again while its first policy is on its way.
const POLICY_POLL: Duration = Duration::from_millis(25);
const MAX_DESCENDANTS: usize = 1024;
const STEER_UNCONFIRMED: &str = "OpenCode steering admission could not be confirmed";

/// What an admission learned (`session.ts:373` `signal`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Signal {
    Accepted,
    Observed,
    Idle,
    Completed,
}

fn declined(reason: &str) -> TurnStartResult {
    TurnStartResult::Declined {
        reason: reason.into(),
    }
}

fn unknown(reason: &str) -> TurnStartResult {
    TurnStartResult::Unknown {
        reason: reason.into(),
    }
}

/// A bare `/compact` (no attachments): OpenCode's own summarize request.
fn is_compact(inputs: &[Input]) -> bool {
    inputs.iter().all(|input| input.attachments.is_empty())
        && inputs
            .iter()
            .map(|input| input.text.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            == "/compact"
}

fn metadata_of(session: &Value) -> Option<Map<String, Value>> {
    session.get("metadata").and_then(Value::as_object).cloned()
}

/// Resolves once `cancel` is set; never when its turn is gone (a dropped turn was not aborted).
async fn aborted(mut cancel: watch::Receiver<bool>) {
    if cancel.wait_for(|aborted| *aborted).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// An idle, a status-only or an error event of the root session (`session.ts:712`): not replayed
/// when a user turn takes held background work.
fn root_terminal(event: &Value, engine_ref: &str) -> bool {
    let properties = props(event);
    let event_kind = kind(event);
    let terminal = event_kind == "session.idle"
        || event_kind == "session.error"
        || (event_kind == "session.status"
            && properties
                .get("status")
                .and_then(|status| text(status, "type"))
                == Some("idle"));
    terminal && text(properties, "sessionID") == Some(engine_ref)
}

impl Inner {
    /// A new turn with fresh serials.
    fn new_turn(&self, st: &mut State, settings: Settings, prompt_id: String) -> Turn {
        let serial = st.s.next();
        let admission = st.s.next();
        Turn::new(serial, admission, &self.engine_ref, settings, prompt_id)
    }

    /// `session.ts:373-394` `admission`, synchronous part: record what was learned about the
    /// latest prompt; when it is accepted, observed and the session went idle, read the native
    /// status (spawned) to tell a finished turn from a busy one.
    pub(super) fn admission(self: &Arc<Self>, st: &mut State, serial: u64, signal: Signal) {
        let check = st.s.next();
        let uncertain = st.s.uncertain;
        let Some(turn) = st.turn(serial) else { return };
        if !turn.admission.pending {
            return;
        }
        let steer_accepted = |turn: &Turn| {
            turn.steers
                .get(&turn.admission.id)
                .is_some_and(|receipt| receipt.accepted)
        };
        if signal == Signal::Idle {
            turn.admission.idle = true;
            if !turn.admission.accepted && uncertain && !turn.interrupted {
                self.finish(
                    st,
                    serial,
                    TurnOutcome::Failed {
                        reason: STEER_UNCONFIRMED.into(),
                    },
                );
                return;
            }
            if !turn.admission.accepted || !steer_accepted(turn) {
                return;
            }
        }
        if matches!(signal, Signal::Accepted | Signal::Completed) {
            turn.admission.accepted = true;
        }
        if matches!(signal, Signal::Observed | Signal::Completed) {
            turn.admission.observed = true;
        }
        let accepted_steer = steer_accepted(turn);
        let admission = &mut turn.admission;
        if !admission.accepted
            || !(admission.observed || (signal == Signal::Idle && accepted_steer))
        {
            return;
        }
        if !admission.idle {
            admission.pending = false;
            return;
        }
        admission.status_check = Some(check);
        let admission_serial = admission.serial;
        let inner = Arc::clone(self);
        tokio::spawn(async move {
            inner
                .admission_status(serial, admission_serial, check)
                .await;
        });
    }

    /// `session.ts:385-393`: the native status read of an idle admission.
    async fn admission_status(self: Arc<Self>, serial: u64, admission_serial: u64, check: u64) {
        let result = tokio::time::timeout(READ_TIMEOUT, self.api.status()).await;
        let mut guard = self.lock();
        let st = &mut *guard;
        let Some(turn) = st.turn(serial) else { return };
        let admission = &mut turn.admission;
        if admission.serial != admission_serial
            || admission.status_check != Some(check)
            || !admission.pending
            || !admission.idle
        {
            return;
        }
        match result {
            Ok(Ok(statuses)) if statuses.is_object() => {
                admission.pending = false;
                let idle = statuses
                    .get(&self.engine_ref)
                    .filter(|status| !status.is_null())
                    .is_none_or(|status| text(status, "type") == Some("idle"));
                if idle {
                    let outcome = if turn.interrupted {
                        TurnOutcome::Interrupted
                    } else {
                        idle_outcome(turn.overflow)
                    };
                    self.finish(st, serial, outcome);
                }
            }
            _ => self.broken_locked(st, "OpenCode admission status could not be reconciled"),
        }
    }

    /// `session.ts:640-656` `submit`: send the turn's admission prompt with GOAT's instructions,
    /// the model, agent (OpenCode's plan agent in Plan mode, unless one is selected) and reasoning variant; then
    /// the prompt is accepted.
    pub(super) async fn submit(
        self: &Arc<Self>,
        serial: u64,
        inputs: &[Input],
        preamble: bool,
    ) -> Result<(), Submission> {
        let (body, cancel) = {
            let mut st = self.lock();
            let instructions = st.s.instructions.clone();
            let Some(turn) = st.turn(serial) else {
                return Err(Submission::Uncertain);
            };
            let Some((provider, model)) = parsed_model(&turn.settings.model_selection.model) else {
                return Err(Submission::Uncertain);
            };
            let first = preamble
                .then(|| {
                    instructions
                        .as_ref()
                        .and_then(|i| i.first_message_preamble.clone())
                })
                .flatten();
            let parts = prompt_parts(inputs, first.as_deref());
            if parts.is_empty() {
                return Err(Submission::Uncertain);
            }
            let option = |id: &str| {
                turn.settings
                    .model_selection
                    .options
                    .iter()
                    .flatten()
                    .find(|option| option.id == id)
                    .and_then(|option| match &option.value {
                        ProviderOptionSelectionValue::Text(value) => Some(value.clone()),
                        ProviderOptionSelectionValue::Flag(_) => None,
                    })
            };
            let mut body = Map::new();
            body.insert("messageID".into(), json!(turn.admission.id));
            body.insert(
                "model".into(),
                json!({"providerID": provider, "modelID": model}),
            );
            body.insert("parts".into(), Value::Array(parts));
            if let Some(system) = instructions
                .and_then(|i| i.append_system_prompt)
                .filter(|system| !system.is_empty())
            {
                body.insert("system".into(), json!(system));
            }
            let plan = turn.settings.interaction_mode == ProviderInteractionMode::Plan;
            let agent = option("agent")
                .filter(|agent| !agent.trim().is_empty())
                .or_else(|| plan.then(|| "plan".to_owned()));
            if let Some(agent) = agent {
                body.insert("agent".into(), json!(agent));
            }
            if let Some(variant) = option("variant").filter(|variant| variant != "goat:default") {
                body.insert("variant".into(), json!(variant));
            }
            (Value::Object(body), turn.cancel.subscribe())
        };
        tokio::select! {
            biased;
            () = aborted(cancel) => return Err(Submission::Uncertain),
            result = self.api.prompt_async(&self.engine_ref, body) => {
                result.map_err(|error| Submission::of(&error))?;
            }
        }
        let mut st = self.lock();
        self.admission(&mut st, serial, Signal::Accepted);
        Ok(())
    }

    /// `session.ts:657-761` `startTurn`. Beyond the TS, which refused both: Plan mode and a changed runtime
    /// mode are applied to the live session first ([Inner::apply_policy]).
    pub(super) async fn start_turn(
        self: &Arc<Self>,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult {
        {
            let mut st = self.lock();
            if st.s.closed {
                return declined("OpenCode session is closed");
            }
            if st.s.uncertain {
                return declined("OpenCode admission requires session recovery");
            }
            if st.active.is_some() || st.s.starting {
                return declined("a turn is already running");
            }
            if parsed_model(&settings.model_selection.model).is_none() {
                return declined("OpenCode model must use provider/model format");
            }
            if prompt_parts(&inputs, None).is_empty() {
                return declined("OpenCode requires text or an attachment");
            }
            st.s.starting = true;
        }
        let result = self.start_with_policy(inputs, settings).await;
        self.lock().s.starting = false;
        result
    }

    /// The body of `start_turn` while `starting` is set.
    async fn start_with_policy(
        self: &Arc<Self>,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult {
        let applied = tokio::select! {
            biased;
            () = self.stopped() => Err(declined("OpenCode session is closed")),
            applied = self.apply_policy(&settings) => applied,
        };
        if let Err(refused) = applied {
            return refused;
        }
        let prior = {
            let mut guard = self.lock();
            let st = &mut *guard;
            if st.s.closed {
                return declined("OpenCode session is closed");
            }
            if st.s.background.as_ref().is_some_and(|held| !held.settled) {
                return self.take_held_work(st, inputs, settings);
            }
            st.s.background.as_ref().map(|held| held.serial)
        };
        self.start_owned_turn(prior, inputs, settings).await
    }

    /// Make the native root session and its descendants follow the modes of `settings` before a prompt runs under
    /// them. What the server holds decides whether anything is written: the session's recorded settings can change
    /// without it (`set_config`).
    ///
    /// Fail-closed: a root policy that cannot be read or is refused declines the turn with nothing changed. Any
    /// later failure ends the session, whose next start writes every policy again.
    async fn apply_policy(self: &Arc<Self>, settings: &Settings) -> Result<(), TurnStartResult> {
        let deadline = tokio::time::Instant::now() + READ_TIMEOUT;
        let unreadable = || declined(POLICY_UNREADABLE);
        let plan = settings.interaction_mode == ProviderInteractionMode::Plan;
        let root = within(deadline, self.api.session_get(&self.engine_ref))
            .await
            .map_err(|_| unreadable())?;
        let native = parse_rules(root.get("permission")).map_err(|()| unreadable())?;
        let metadata = metadata_of(&root);
        let policy = session_policy(&settings.runtime_mode, plan, &native, metadata.as_ref());
        let root_changes = permission_update_needed(&native, &policy.permission);
        let held = {
            let st = self.lock();
            let same = st.s.config.runtime_mode == settings.runtime_mode
                && st.s.config.interaction_mode == settings.interaction_mode;
            if same && !root_changes {
                return Ok(());
            }
            st.s.background.as_ref().is_some_and(|held| !held.settled)
        };
        // Work GOAT does not own keeps the policy it runs under; held background work is this session's own.
        if !held {
            let statuses = within(deadline, self.api.status())
                .await
                .map_err(|_| unknown("OpenCode session status could not be checked"))?;
            if self.unowned_active(&statuses) {
                return Err(TurnStartResult::RefusedUnowned {
                    reason: UNOWNED.into(),
                });
            }
        }
        // From here on a child whose creation is routed gets the new mode.
        let (before, known) = {
            let mut st = self.lock();
            let before = (
                st.s.config.runtime_mode.clone(),
                st.s.config.interaction_mode.clone(),
            );
            st.s.config.runtime_mode = settings.runtime_mode.clone();
            st.s.config.interaction_mode = settings.interaction_mode.clone();
            (before, st.s.child_policies.len())
        };
        if root_changes {
            if policy.dropped_unverified_allows {
                self.sink.log(
                    LogLevel::Warn,
                    &format!(
                        "OpenCode session {}: unverified allow overrides were dropped",
                        self.engine_ref
                    ),
                );
            }
            let update = self.api.update(
                &self.engine_ref,
                rules_json(&policy.permission),
                Value::Object(policy.metadata),
            );
            if let Err(error) = within(deadline, update).await {
                let mut guard = self.lock();
                let st = &mut *guard;
                let refused = matches!(error, HttpError::Status { status, .. } if status < 500);
                if refused && st.s.child_policies.len() == known {
                    (st.s.config.runtime_mode, st.s.config.interaction_mode) = before;
                    return Err(declined(POLICY_REFUSED));
                }
                self.broken_locked(st, POLICY_UNCERTAIN);
                return Err(declined(POLICY_UNCERTAIN));
            }
        }
        let parent = Parent {
            mode: &settings.runtime_mode,
            plan,
            was_plan: owns_plan_deny(metadata.as_ref()),
            subagents_denied: self.subagents_denied,
        };
        let bases = parent_permission_bases(&native, metadata.as_ref());
        if self
            .apply_child_policies(&parent, &bases, deadline)
            .await
            .is_err()
        {
            self.broken(POLICY_UNCERTAIN);
            return Err(declined(POLICY_UNCERTAIN));
        }
        Ok(())
    }

    /// Give every descendant the root's new policy. The server is asked for them after the root was written: an
    /// earlier child is in its answer, and a later one inherits the new rules.
    async fn apply_child_policies(
        &self,
        parent: &Parent<'_>,
        bases: &[Vec<Rule>],
        deadline: tokio::time::Instant,
    ) -> Result<(), ()> {
        let mut pending: Vec<String> = vec![self.engine_ref.clone()];
        pending.extend(self.lock().s.child_sessions.iter().cloned());
        let mut found: BTreeSet<String> = pending.iter().cloned().collect();
        while let Some(id) = pending.pop() {
            let listed = match within(deadline, self.api.children(&id)).await {
                Ok(listed) => listed,
                Err(HttpError::Status { status: 404, .. }) => continue,
                Err(_) => return Err(()),
            };
            for child in listed.as_array().ok_or(())? {
                let child = text(child, "id").ok_or(())?;
                if found.insert(child.to_owned()) {
                    if found.len() > MAX_DESCENDANTS {
                        return Err(());
                    }
                    pending.push(child.to_owned());
                }
            }
        }
        found.remove(&self.engine_ref);
        for id in found {
            // A child whose creation was not routed yet gets its policy here, and only here.
            let routed = {
                let mut st = self.lock();
                st.s.child_sessions.insert(id.clone());
                !st.s.child_policies.insert(id.clone())
            };
            let child = loop {
                let child = match within(deadline, self.api.session_get(&id)).await {
                    Ok(child) => child,
                    // A deleted child has nothing left to restrict.
                    Err(HttpError::Status { status: 404, .. }) => break None,
                    Err(_) => return Err(()),
                };
                let native = parse_rules(child.get("permission"))?;
                let metadata = metadata_of(&child);
                if !routed || has_written_policy(&native, metadata.as_ref()) {
                    break Some((native, metadata));
                }
                // The first policy of a routed child, with the mode before, is still on its way.
                if tokio::time::Instant::now() >= deadline {
                    return Err(());
                }
                tokio::time::sleep(POLICY_POLL).await;
            };
            let Some((native, metadata)) = child else {
                continue;
            };
            let (permission, metadata) = child_policy(parent, &native, bases, metadata.as_ref());
            if permission_update_needed(&native, &permission) {
                let update = self
                    .api
                    .update(&id, rules_json(&permission), Value::Object(metadata));
                within(deadline, update).await.map_err(|_| ())?;
            }
        }
        Ok(())
    }

    /// Whether the native root session runs work.
    fn unowned_active(&self, statuses: &Value) -> bool {
        statuses
            .get(&self.engine_ref)
            .filter(|entry| truthy_entry(entry))
            .is_some_and(|entry| text(entry, "type") != Some("idle"))
    }

    /// `session.ts:663-691`: a user turn takes unsettled held background work. Its prompt waits
    /// (deferred) until the native session settles; held events replay on the new turn.
    fn take_held_work(
        self: &Arc<Self>,
        st: &mut State,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult {
        let model = parsed_model(&settings.model_selection.model);
        if model.is_none() || prompt_parts(&inputs, None).is_empty() {
            return declined("OpenCode prompt or model is invalid");
        }
        let Some(held) = st.s.background.take() else {
            return declined("OpenCode background work is no longer available");
        };
        let mut turn = self.new_turn(st, settings.clone(), message_id());
        turn.admitted = true;
        turn.prompt_ids.extend(held.prompt_ids.iter().cloned());
        st.s.owned_messages.insert(turn.admission.id.clone());
        st.s.queues.insert(
            turn.serial,
            super::state::Queue {
                events: held.events.iter().cloned().collect(),
                bytes: held.bytes,
            },
        );
        turn.deferred = Some(held);
        let serial = turn.serial;
        let turn_id = turn.id.clone();
        st.active = Some(turn);
        st.s.config = settings;
        let inner = Arc::clone(self);
        tokio::spawn(async move { inner.run_deferred(serial, inputs).await });
        TurnStartResult::Accepted { turn_id }
    }

    /// `session.ts:672-689`: withdraw the offer, replay the held events, wait for the native session
    /// to settle, then send the deferred prompt (or summarize for `/compact`).
    async fn run_deferred(self: Arc<Self>, serial: u64, inputs: Vec<Input>) {
        tokio::task::yield_now().await;
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            if st.s.closed {
                return;
            }
            let Some(turn) = st.turn(serial) else { return };
            if let Some(held) = turn.deferred.as_mut() {
                self.withdraw_background(held);
            }
        }
        loop {
            {
                let mut guard = self.lock();
                let st = &mut *guard;
                let queued =
                    st.s.queues
                        .get(&serial)
                        .is_some_and(|q| !q.events.is_empty());
                if !queued || !st.is_active(serial) {
                    st.s.queues.remove(&serial);
                }
                let Some(turn) = st.turn(serial) else {
                    return;
                };
                if !queued {
                    turn.draining = false;
                    break;
                }
            }
            self.route_queued(serial).await;
        }
        self.wait_until(
            |st| match st.active.as_ref().filter(|turn| turn.serial == serial) {
                None => true,
                Some(turn) => {
                    turn.interrupted
                        || st.s.closed
                        || turn.deferred.as_ref().is_none_or(|held| held.settled)
                }
            },
        )
        .await;
        let (compact, first, model, cancel) = {
            let mut guard = self.lock();
            let st = &mut *guard;
            let closed = st.s.closed;
            let first = st.s.first;
            let Some(turn) = st.turn(serial) else { return };
            if turn.interrupted || closed {
                return;
            }
            turn.deferred = None;
            (
                is_compact(&inputs),
                first,
                parsed_model(&turn.settings.model_selection.model),
                turn.cancel.subscribe(),
            )
        };
        let sent = if compact {
            let Some((provider, model)) = model else {
                return;
            };
            let summarized = tokio::select! {
                biased;
                () = aborted(cancel) => false,
                result = self.api.summarize(&self.engine_ref, &provider, &model) => result.is_ok(),
            };
            if summarized {
                let mut guard = self.lock();
                let st = &mut *guard;
                if let Some(turn) = st.turn(serial).filter(|turn| !turn.interrupted) {
                    self.emit_compaction(turn);
                    self.finish(st, serial, TurnOutcome::Done);
                }
                Ok(())
            } else {
                Err(Submission::Uncertain)
            }
        } else {
            let sent = self.submit(serial, &inputs, first).await;
            if sent.is_ok() {
                self.lock().s.first = false;
            }
            sent
        };
        if let Err(submission) = sent {
            let mut guard = self.lock();
            let st = &mut *guard;
            if submission != Submission::Rejected {
                st.s.uncertain = true;
            }
            if st.turn(serial).is_some_and(|turn| !turn.interrupted) {
                self.finish(
                    st,
                    serial,
                    TurnOutcome::Failed {
                        reason:
                            "OpenCode deferred prompt submission failed or could not be confirmed"
                                .into(),
                    },
                );
            }
        }
    }

    /// `session.ts:692-760`: wait for settled held work, refuse a busy native session GOAT does not
    /// own, then submit the prompt (or summarize) racing the turn's abort.
    async fn start_owned_turn(
        self: &Arc<Self>,
        prior: Option<u64>,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult {
        let current = |st: &State| st.s.background.as_ref().map(|held| held.serial);
        if prior.is_some() {
            self.wait_until(|st| {
                current(st) != prior
                    || st.s.background.as_ref().is_some_and(|held| held.settled)
                    || st.s.closed
            })
            .await;
        }
        {
            let st = self.lock();
            if st.s.closed || (prior.is_some() && current(&st) != prior) {
                return declined("OpenCode background work is no longer available");
            }
        }
        let status = self.api.status().await;
        let (serial, compact, first, cancel, held) = {
            let mut guard = self.lock();
            let st = &mut *guard;
            let Ok(status) = status else {
                return unknown("OpenCode session status could not be checked");
            };
            if st.s.closed {
                return declined("OpenCode session is closed");
            }
            if self.unowned_active(&status) {
                return TurnStartResult::RefusedUnowned {
                    reason: UNOWNED.into(),
                };
            }
            if st.active.is_some() {
                return declined("a turn is already running");
            }
            if current(st) != prior {
                return declined("OpenCode background work changed while starting the turn");
            }
            if parsed_model(&settings.model_selection.model).is_none() {
                return declined("OpenCode model must use provider/model format");
            }
            if prompt_parts(&inputs, None).is_empty() {
                return declined("OpenCode requires text or an attachment");
            }
            let mut turn = self.new_turn(st, settings.clone(), message_id());
            let held = st.s.background.take();
            if let Some(held) = &held {
                if held.offered {
                    self.sink.continuation_withdrawn(&held.key);
                }
                turn.prompt_ids.extend(held.prompt_ids.iter().cloned());
                let events: std::collections::VecDeque<(Value, usize)> = held
                    .events
                    .iter()
                    .filter(|(event, _)| !root_terminal(event, &self.engine_ref))
                    .cloned()
                    .collect();
                let bytes = events.iter().map(|(_, bytes)| bytes).sum();
                st.s.queues
                    .insert(turn.serial, super::state::Queue { events, bytes });
            }
            st.s.owned_messages.insert(turn.admission.id.clone());
            turn.prompt_ids.insert(turn.admission.id.clone());
            let serial = turn.serial;
            let cancel = turn.cancel.subscribe();
            st.active = Some(turn);
            (serial, is_compact(&inputs), st.s.first, cancel, held)
        };
        let outcome = tokio::select! {
            biased;
            () = aborted(cancel) => Err(Submission::Uncertain),
            result = self.admit(serial, &inputs, compact, first) => result,
        };
        let mut guard = self.lock();
        let st = &mut *guard;
        if let Err(submission) = outcome {
            if st.is_active(serial) {
                st.active = None;
            }
            st.s.queues.remove(&serial);
            let rejected = !st.s.closed && submission == Submission::Rejected;
            let had_prior = held.is_some();
            if let Some(held) = held.filter(|_| rejected) {
                if held.offered {
                    self.sink.continuation_requested(&held.key, BACKGROUND_WORK);
                }
                st.s.background = Some(held);
            }
            if !st.s.closed && !rejected {
                st.s.uncertain = true;
            }
            if had_prior && !st.s.closed && !rejected {
                self.broken_locked(
                    st,
                    "OpenCode background work could not be recovered after uncertain prompt admission",
                );
            }
            return if rejected {
                declined("OpenCode declined the prompt")
            } else {
                unknown("OpenCode prompt admission is unknown")
            };
        }
        if st.s.closed || !st.is_active(serial) {
            st.s.queues.remove(&serial);
            return unknown("OpenCode session ended during admission");
        }
        st.s.config = settings;
        if !compact {
            st.s.first = false;
        }
        let Some(turn) = st.turn(serial) else {
            return unknown("OpenCode session ended during admission");
        };
        turn.admitted = true;
        let turn_id = turn.id.clone();
        let inner = Arc::clone(self);
        tokio::spawn(async move { inner.drain_admitted(serial, compact).await });
        TurnStartResult::Accepted { turn_id }
    }

    /// The admission request of `start_owned_turn`: summarize for `/compact`, else the prompt.
    async fn admit(
        self: &Arc<Self>,
        serial: u64,
        inputs: &[Input],
        compact: bool,
        first: bool,
    ) -> Result<(), Submission> {
        if !compact {
            return self.submit(serial, inputs, first).await;
        }
        let model = {
            let mut st = self.lock();
            st.turn(serial)
                .and_then(|turn| parsed_model(&turn.settings.model_selection.model))
        };
        let Some((provider, model)) = model else {
            return Err(Submission::Uncertain);
        };
        self.api
            .summarize(&self.engine_ref, &provider, &model)
            .await
            .map(|_| ())
            .map_err(|error| Submission::of(&error))
    }

    /// `session.ts:752-758`: replay what arrived before admission, then stream live; a `/compact`
    /// turn completes once replayed.
    async fn drain_admitted(self: Arc<Self>, serial: u64, compact: bool) {
        tokio::task::yield_now().await;
        loop {
            {
                let mut guard = self.lock();
                let st = &mut *guard;
                let queued =
                    st.s.queues
                        .get(&serial)
                        .is_some_and(|q| !q.events.is_empty());
                if !queued || !st.is_active(serial) {
                    st.s.queues.remove(&serial);
                }
                let Some(turn) = st.turn(serial) else {
                    return;
                };
                if !queued {
                    turn.draining = false;
                    if compact && !turn.interrupted {
                        self.emit_compaction(turn);
                        let outcome = idle_outcome(turn.overflow);
                        self.finish(st, serial, outcome);
                    }
                    return;
                }
            }
            self.route_queued(serial).await;
        }
    }

    /// `session.ts:762-766` `routeQueued`: replay the oldest queued event of turn `serial`.
    async fn route_queued(self: &Arc<Self>, serial: u64) {
        let entry = {
            let mut st = self.lock();
            st.s.queues.get_mut(&serial).and_then(|queue| {
                let entry = queue.events.pop_front();
                if let Some((_, bytes)) = &entry {
                    queue.bytes = queue.bytes.saturating_sub(*bytes);
                }
                entry
            })
        };
        if let Some((event, _)) = entry {
            self.route(event, true).await;
        }
    }

    /// `session.ts:625-639` `startContinuation`: run the background work this session offered.
    pub(super) async fn start_continuation(
        self: &Arc<Self>,
        key: &str,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult {
        let mut guard = self.lock();
        let st = &mut *guard;
        let offered =
            st.s.background
                .as_ref()
                .is_some_and(|held| held.offered && held.key == key);
        if st.s.closed || st.s.uncertain || st.active.is_some() || st.s.starting || !offered {
            return declined("OpenCode continuation is no longer available");
        }
        if settings.runtime_mode != st.s.config.runtime_mode
            || settings.interaction_mode != st.s.config.interaction_mode
        {
            return declined(CONTINUATION_MODE);
        }
        if inputs
            .iter()
            .any(|input| !input.attachments.is_empty() || input.text != BACKGROUND_WORK)
        {
            return declined("OpenCode continuation received an unexpected input");
        }
        let Some(held) = st.s.background.take() else {
            return declined("OpenCode continuation is no longer available");
        };
        let Background {
            prompt_id,
            prompt_ids,
            events,
            bytes,
            ..
        } = held;
        let mut turn = self.new_turn(st, settings, prompt_id.clone());
        turn.prompt_ids.extend(prompt_ids);
        turn.admission = Admission {
            serial: turn.admission.serial,
            id: prompt_id,
            accepted: true,
            observed: true,
            idle: false,
            pending: false,
            status_check: None,
        };
        turn.admitted = true;
        let serial = turn.serial;
        let turn_id = turn.id.clone();
        st.s.queues.insert(
            serial,
            super::state::Queue {
                events: events.into_iter().collect(),
                bytes,
            },
        );
        st.active = Some(turn);
        drop(guard);
        let inner = Arc::clone(self);
        tokio::spawn(async move { inner.drain_continuation(serial).await });
        TurnStartResult::Accepted { turn_id }
    }

    /// `session.ts:637`: replay every held event (on after the turn finished, as the TS loop did),
    /// then stream live.
    async fn drain_continuation(self: Arc<Self>, serial: u64) {
        tokio::task::yield_now().await;
        loop {
            {
                let st = self.lock();
                let queued =
                    st.s.queues
                        .get(&serial)
                        .is_some_and(|q| !q.events.is_empty());
                if st.s.closed || !queued {
                    break;
                }
            }
            self.route_queued(serial).await;
        }
        let mut st = self.lock();
        st.s.queues.remove(&serial);
        if let Some(turn) = st.turn(serial) {
            turn.draining = false;
        }
    }

    /// `session.ts:776-803` `steer`: send more input into the running turn as a new prompt.
    pub(super) async fn steer(self: &Arc<Self>, turn_id: &str, inputs: Vec<Input>) -> SteerResult {
        let (serial, id, receipt_serial, previous) = {
            let mut guard = self.lock();
            let st = &mut *guard;
            let admission_serial = st.s.next();
            let receipt_serial = st.s.next();
            let available = st.active.as_ref().is_some_and(|turn| {
                turn.id == turn_id
                    && !turn.interrupted
                    && !turn.admission.pending
                    && turn.usage_lookup.is_none()
            });
            if !available || prompt_parts(&inputs, None).is_empty() {
                return SteerResult::Declined {
                    reason: "OpenCode turn is not available for steering".into(),
                };
            }
            let Some(turn) = st.active.as_mut() else {
                return SteerResult::Declined {
                    reason: "OpenCode turn is not available for steering".into(),
                };
            };
            let id = message_id();
            let previous = std::mem::replace(
                &mut turn.admission,
                Admission {
                    serial: admission_serial,
                    id: id.clone(),
                    accepted: false,
                    observed: false,
                    idle: false,
                    pending: true,
                    status_check: None,
                },
            );
            turn.prompt_ids.insert(id.clone());
            turn.steers.insert(
                id.clone(),
                SteerReceipt {
                    serial: receipt_serial,
                    input_ids: inputs.iter().map(|input| input.input_id.clone()).collect(),
                    accepted: false,
                    ready: false,
                    observed: false,
                },
            );
            st.s.owned_messages.insert(id.clone());
            (turn.serial, id, receipt_serial, previous)
        };
        let sent = self.submit(serial, &inputs, false).await;
        let mut guard = self.lock();
        let st = &mut *guard;
        match sent {
            Ok(()) => {
                let closed = st.s.closed;
                let Some(receipt) = st
                    .turn(serial)
                    .filter(|_| !closed)
                    .and_then(|turn| turn.steers.get_mut(&id))
                    .filter(|receipt| receipt.serial == receipt_serial)
                else {
                    return SteerResult::Unknown {
                        reason: STEER_UNCONFIRMED.into(),
                    };
                };
                receipt.accepted = true;
                let inner = Arc::clone(self);
                tokio::spawn(async move {
                    tokio::task::yield_now().await;
                    let mut guard = inner.lock();
                    let st = &mut *guard;
                    if st
                        .turn(serial)
                        .is_some_and(|turn| turn.admission.id == id && turn.admission.idle)
                    {
                        inner.admission(st, serial, Signal::Idle);
                    }
                    inner.release_steer(st, serial, &id);
                });
                SteerResult::Accepted
            }
            Err(submission) => {
                if let Some(turn) = st.turn(serial) {
                    turn.steers.remove(&id);
                }
                let inner = Arc::clone(self);
                let released = id.clone();
                tokio::spawn(async move {
                    tokio::task::yield_now().await;
                    let mut guard = inner.lock();
                    inner.release_steer(&mut guard, serial, &released);
                });
                if submission == Submission::Rejected {
                    if let Some(turn) = st.turn(serial) {
                        turn.admission = previous;
                    }
                    return SteerResult::Declined {
                        reason: "OpenCode declined steering".into(),
                    };
                }
                st.s.uncertain = true;
                let steer_id = id.clone();
                let idle_now = move |st: &mut State| {
                    st.turn(serial).is_some_and(|turn| {
                        turn.admission.id == steer_id && turn.admission.idle && !turn.interrupted
                    })
                };
                if idle_now(st) {
                    let inner = Arc::clone(self);
                    tokio::spawn(async move {
                        tokio::task::yield_now().await;
                        let mut guard = inner.lock();
                        let st = &mut *guard;
                        if idle_now(st) {
                            inner.admission(st, serial, Signal::Idle);
                        }
                    });
                }
                SteerResult::Unknown {
                    reason: STEER_UNCONFIRMED.into(),
                }
            }
        }
    }
}

/// `state.data[ref]` truthiness: a present, non-null entry.
fn truthy_entry(entry: &Value) -> bool {
    !entry.is_null()
}
