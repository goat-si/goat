//! Turns, steering and continuations of the OpenCode 2 session
//! (`apps/engine-helper/src/engines/opencode2/session.ts:779-906` `startContinuation`, `startTurn`,
//! `steer`).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::GoalControlAction;
use goat2_engine_api::{CodexGoalCommand, SteerResult, TurnOutcome, TurnStartResult};
use serde_json::{Value, json};

use super::Inner;
use super::api::ApiError;
use super::control::{Failure, message_of};
use super::route::{STEER_INPUT_PREFIX, TURN_INPUT_PREFIX, is_own_user_input};
use super::state::{
    State, Steer, Turn, Wake, bytes, data, event_id, event_session, field, is_request_event,
    is_terminal, kind,
};
use crate::seam::{Input, Settings};
use crate::v2::attachments;
use crate::v2::events::Projection;
use crate::v2::model_ref::same_model;
use crate::v2::timing::{Signal, bounded};

const SECOND: Duration = Duration::from_secs(1);
/// The only text a continuation input may carry (`offerWake`'s offer text).
const WAKE_TEXT: &str = "OpenCode background work";

fn declined(reason: &str) -> TurnStartResult {
    TurnStartResult::Declined {
        reason: reason.to_owned(),
    }
}

fn unknown(reason: &str) -> TurnStartResult {
    TurnStartResult::Unknown {
        reason: reason.to_owned(),
    }
}

/// `session.ts:37-42` `olderThan226`: servers before 2.2.6 need a moment for new MCP tools.
pub(super) fn older_than_226(version: &str) -> bool {
    let mut parts = version.splitn(2, '-');
    let core = parts.next().unwrap_or_default();
    let numbers: Vec<&str> = core.split('.').collect();
    let parse = |index: usize| {
        numbers.get(index).and_then(|part| {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() {
                None
            } else {
                digits.parse::<u64>().ok()
            }
        })
    };
    let (Some(major), Some(minor), Some(patch)) = (parse(0), parse(1), parse(2)) else {
        return false;
    };
    // The patch part must be all digits up to a pre-release dash (the regex /^(\d+)\.(\d+)\.(\d+)(?:-([^+]+))?/).
    let patch_text = numbers.get(2).copied().unwrap_or_default();
    let patch_clean = patch_text.chars().all(|c| c.is_ascii_digit());
    let prerelease = parts
        .next()
        .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('+'))
        && patch_clean;
    major < 2
        || (major == 2 && (minor < 2 || (minor == 2 && (patch < 6 || (patch == 6 && prerelease)))))
}

/// Resets `starting` when the call ends however it ends (the TS `finally`).
struct Starting<'a>(&'a Inner);

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        self.0.st().starting = false;
    }
}

/// Root terminal events of held wakes (`priorWakeTerminals`).
fn root_terminals(wakes: &[Wake], engine_ref: &str) -> HashSet<String> {
    wakes
        .iter()
        .flat_map(|wake| wake.events.iter())
        .filter(|event| {
            event_session(event).as_deref() == Some(engine_ref) && is_terminal(kind(event))
        })
        .map(event_id)
        .collect()
}

impl Inner {
    /// Wait while rejected-takeover request recovery drains (`while (this.requestRecoveryDone ...)`).
    async fn wait_request_recovery(&self) {
        loop {
            let done = {
                let st = self.st();
                if st.closed {
                    return;
                }
                st.request_recovery_done.clone()
            };
            match done {
                Some(done) => done.cancelled().await,
                None => return,
            }
        }
    }

    /// Replay a turn's queued events on a later task, then let live events through
    /// (`setImmediate(...)` after admission and in `startContinuation`).
    fn drain(self: &Arc<Self>, turn_id: String, withdrawn: Vec<String>) {
        let inner = self.clone();
        tokio::spawn(async move {
            {
                let mut st = inner.st();
                for key in withdrawn {
                    inner.sink.continuation_withdrawn(&key);
                }
                if let Some(keys) = st
                    .active
                    .as_mut()
                    .filter(|turn| turn.id == turn_id)
                    .and_then(|turn| turn.taken_wake_keys.take())
                {
                    for key in keys {
                        inner.sink.continuation_withdrawn(&key);
                    }
                }
            }
            loop {
                let event = {
                    let mut st = inner.st();
                    let Some(turn) = st.active.as_mut().filter(|turn| turn.id == turn_id) else {
                        return;
                    };
                    match turn.queue.pop_front() {
                        Some(event) => {
                            turn.queue_bytes = turn.queue_bytes.saturating_sub(bytes(&event));
                            event
                        }
                        None => {
                            turn.draining = false;
                            return;
                        }
                    }
                };
                inner.route(event, true).await;
            }
        });
    }

    /// `session.ts:779-799` `startContinuation`: replay a held wake (and earlier ones) as a turn.
    pub(super) async fn start_continuation(
        self: &Arc<Self>,
        key: &str,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult {
        const NOT_READY: &str = "OpenCode 2 session is not ready for a continuation";
        {
            let mut st = self.st();
            if st.closed || st.active.is_some() || st.starting || st.uncertain || st.recovering {
                return declined(NOT_READY);
            }
            st.starting = true;
        }
        let _starting = Starting(self);
        self.wait_request_recovery().await;
        let mut st = self.st();
        if st.closed || st.active.is_some() || st.uncertain || st.recovering {
            return declined(NOT_READY);
        }
        let Some(index) = st.wakes.iter().position(|wake| wake.key == key) else {
            return declined("continuation no longer available");
        };
        if inputs
            .iter()
            .any(|input| !input.attachments.is_empty() || input.text != WAKE_TEXT)
        {
            return declined("OpenCode 2 continuation received an unexpected input");
        }
        let selected = self.selection(&st, &settings);
        let same = selected
            .as_ref()
            .is_some_and(|selected| same_model(selected, st.native_model.as_ref()));
        if !same
            || settings.runtime_mode != st.settings.runtime_mode
            || settings.interaction_mode != st.settings.interaction_mode
        {
            return declined("OpenCode 2 continuation settings differ from the running execution");
        }
        let prior: Vec<Wake> = st.wakes.drain(..index).collect();
        let wake = st.wakes.remove(0);
        let id = format!("{}:attempt:{}", self.engine_ref, uuid::Uuid::new_v4());
        let mut turn = Turn::new(
            id.clone(),
            String::new(),
            Projection::new(self.sink.clone(), id.clone()),
        );
        turn.admitted = true;
        turn.queue = prior
            .iter()
            .chain(std::iter::once(&wake))
            .flat_map(|w| w.events.iter().cloned())
            .collect();
        turn.queue_bytes = prior.iter().map(|w| w.bytes).sum::<usize>() + wake.bytes;
        turn.prior_wake_terminals = root_terminals(&prior, &self.engine_ref);
        st.active = Some(turn);
        drop(st);
        self.drain(id.clone(), prior.into_iter().map(|w| w.key).collect());
        TurnStartResult::Accepted { turn_id: id }
    }

    /// `session.ts:806-881` `startTurn`.
    pub(super) async fn start_turn(
        self: &Arc<Self>,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult {
        const NOT_READY: &str = "OpenCode 2 session is not ready for a new turn";
        {
            let mut st = self.st();
            if st.closed
                || st.active.is_some()
                || st.starting
                || st.uncertain
                || st.recovering
                || st.discarding_wake
                || st.awaiting_cancelled_form
            {
                return declined(NOT_READY);
            }
            st.starting = true;
        }
        let _starting = Starting(self);
        self.wait_request_recovery().await;
        {
            let st = self.st();
            if st.closed
                || st.active.is_some()
                || st.uncertain
                || st.recovering
                || st.discarding_wake
            {
                return declined(NOT_READY);
            }
        }
        let Ok(active) = self.call(5 * SECOND, self.api.session_active()).await else {
            return declined("OpenCode 2 active work could not be checked");
        };
        {
            let st = self.st();
            if st.closed {
                return declined("OpenCode 2 session is closed");
            }
            if super::state::is_in(&active, &self.engine_ref)
                && !st.wakes.last().is_some_and(|wake| wake.running)
            {
                return TurnStartResult::RefusedUnowned {
                    reason: "OpenCode 2 session has unowned active work".into(),
                };
            }
        }
        match self.submit(inputs, settings).await {
            Ok(result) => result,
            Err(_) if self.st().closed => declined("OpenCode 2 session is closed"),
            Err(Failure::Helper(message)) => declined(&message),
            Err(Failure::Other) => declined("OpenCode 2 turn could not be prepared"),
        }
    }

    /// The body of `startTurn` inside its `try`.
    async fn submit(
        self: &Arc<Self>,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> Result<TurnStartResult, Failure> {
        let stranded = self.st().stranded.clone();
        for inbox_id in stranded {
            if self
                .call(
                    5 * SECOND,
                    self.api.inbox_cancel(&self.engine_ref, &inbox_id),
                )
                .await
                .is_err()
            {
                return Err(Failure::Helper(
                    "OpenCode 2 could not cancel an uncertain earlier steer".into(),
                ));
            }
            self.st().stranded.retain(|entry| *entry != inbox_id);
        }
        self.set_config(settings)
            .await
            .map_err(|error| Failure::Helper(message_of(&error)))?;
        if self.st().closed {
            return Ok(declined("OpenCode 2 session is closed"));
        }
        if self.ensure_mcp().await.is_err() {
            return Err(Failure::Helper(
                "OpenCode 2 could not connect the GOAT MCP server".into(),
            ));
        }
        if self.st().closed {
            return Ok(declined("OpenCode 2 session is closed"));
        }
        let goat = self
            .st()
            .instructions
            .as_ref()
            .and_then(|i| i.append_system_prompt.clone())
            .filter(|goat| !goat.is_empty());
        if let Some(goat) = goat {
            let entry = &self.goat_entry;
            bounded(10 * SECOND, Some(&self.shutdown), |signal| async move {
                entry.write(&goat, &signal).await
            })
            .await?
            .map_err(|_| Failure::Other)?;
        }
        let fresh = self.st().mcp_fresh;
        if fresh && older_than_226(&self.version) {
            (self.timer)(Duration::from_millis(250), self.shutdown.clone()).await?;
        }
        let preamble = {
            let mut st = self.st();
            st.mcp_fresh = false;
            if st.first {
                st.instructions
                    .as_ref()
                    .and_then(|i| i.first_message_preamble.clone())
            } else {
                None
            }
        };
        let goal = self.goal_command(&inputs);
        let goal_text = match goal {
            Some(CodexGoalCommand::Show) => return self.run_goal_command(None).await,
            Some(CodexGoalCommand::Pause) => {
                return self.run_goal_command(Some(GoalControlAction::Pause)).await;
            }
            Some(CodexGoalCommand::Clear) => {
                return self.run_goal_command(Some(GoalControlAction::Clear)).await;
            }
            Some(CodexGoalCommand::Resume) => Some("resume"),
            Some(CodexGoalCommand::Set(objective)) => Some(objective),
            None => None,
        };
        let prompt = attachments::prompt(&inputs, preamble.as_deref(), false).await;
        let text = prompt
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let files = prompt
            .get("files")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if text.is_empty() && files.is_empty() {
            return Ok(declined("OpenCode 2 requires text or an attachment"));
        }
        if self.st().closed {
            return Ok(declined("OpenCode 2 session is closed"));
        }
        let id = format!("{}:attempt:{}", self.engine_ref, uuid::Uuid::new_v4());
        // OpenCode names a command's input itself.
        let prompt_id = match goal_text {
            Some(_) => String::new(),
            None => format!(
                "{TURN_INPUT_PREFIX}{}:{}",
                self.engine_ref,
                uuid::Uuid::new_v4()
            ),
        };
        let mut turn = Turn::new(
            id.clone(),
            prompt_id.clone(),
            Projection::new(self.sink.clone(), id.clone()),
        );
        turn.goal_start = goal_text.is_some();
        let admission = turn.admission_cancelled.clone();
        let (taken, taken_count) = {
            let mut st = self.st();
            let taken: Vec<Wake> = if st.wakes.last().is_some_and(|wake| wake.running) {
                st.wakes.drain(..).collect()
            } else {
                Vec::new()
            };
            if let Some((_, prior)) = taken.split_last() {
                turn.queue = taken
                    .iter()
                    .flat_map(|wake| wake.events.iter().cloned())
                    .collect();
                turn.queue_bytes = taken.iter().map(|wake| wake.bytes).sum();
                turn.taken_wake_keys = Some(taken.iter().map(|wake| wake.key.clone()).collect());
                turn.taking_wake = true;
                turn.prior_wake_events = prior
                    .iter()
                    .flat_map(|wake| wake.events.iter().map(event_id))
                    .collect();
                turn.prior_wake_terminals = root_terminals(prior, &self.engine_ref);
            }
            let count = turn.queue.len();
            st.active = Some(turn);
            (taken, count)
        };
        let joined = inputs
            .iter()
            .map(|input| input.text.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let compact =
            inputs.iter().all(|input| input.attachments.is_empty()) && joined.trim() == "/compact";
        let send = bounded(30 * SECOND, Some(&self.shutdown), |_| async {
            if let Some(text) = goal_text {
                self.api
                    .session_command(&self.engine_ref, "goal", text)
                    .await
            } else if compact {
                self.api
                    .session_compact(&self.engine_ref, &prompt_id)
                    .await
                    .map(drop)
            } else {
                let mut body = json!({"id": prompt_id, "text": text});
                if !files.is_empty() {
                    body["files"] = Value::Array(files.clone());
                }
                self.api
                    .session_prompt(&self.engine_ref, body)
                    .await
                    .map(drop)
            }
        });
        let sent = tokio::select! {
            biased;
            _ = admission.cancelled() => None,
            sent = send => Some(sent.unwrap_or(Err(ApiError::Cancelled))),
        };
        match sent {
            None => Ok(unknown("OpenCode 2 session ended during admission")),
            Some(Err(error)) => Ok(self.admission_failed(&id, taken, taken_count, &error)),
            Some(Ok(())) => {
                {
                    let mut st = self.st();
                    if st.closed || !st.is_active(&id) {
                        return Ok(unknown("OpenCode 2 session ended during admission"));
                    }
                    if let Some(turn) = st.active.as_mut() {
                        turn.admitted = true;
                    }
                    if !compact && goal_text.is_none() {
                        st.first = false;
                    }
                }
                self.drain(id.clone(), Vec::new());
                Ok(TurnStartResult::Accepted { turn_id: id })
            }
        }
    }

    /// `session.ts:851-876`: the prompt was refused or its fate is unknown. A refused takeover gives
    /// the wakes back, with what arrived during admission.
    fn admission_failed(
        self: &Arc<Self>,
        turn_id: &str,
        mut taken: Vec<Wake>,
        taken_count: usize,
        error: &ApiError,
    ) -> TurnStartResult {
        let mut st = self.st();
        let turn = if st.is_active(turn_id) {
            st.active.take()
        } else {
            None
        };
        let rejected = error.rejected();
        let took_wake = !taken.is_empty();
        if took_wake && !st.closed {
            let queue: Vec<Value> = turn
                .map(|turn| turn.queue.into_iter().skip(taken_count).collect())
                .unwrap_or_default();
            if let Some(result) = self.restore_wakes(&mut st, &mut taken, queue, rejected) {
                return result;
            }
        }
        if !rejected {
            st.uncertain = true;
            if took_wake && !st.closed {
                self.broken(&mut st, "OpenCode 2 background work could not be recovered after uncertain prompt admission");
            }
        }
        if error.command_refused() {
            declined(
                "OpenCode did not take the goal: it is too long, or there is no paused goal to resume",
            )
        } else if rejected {
            declined("OpenCode 2 declined the prompt")
        } else {
            unknown("OpenCode 2 prompt admission is unknown")
        }
    }

    /// Split what arrived during a failed admission back into wakes (`session.ts:854-871`).
    fn restore_wakes(
        self: &Arc<Self>,
        st: &mut State,
        taken: &mut Vec<Wake>,
        queue: Vec<Value>,
        rejected: bool,
    ) -> Option<TurnStartResult> {
        let mut added: Vec<Wake> = Vec::new();
        let mut requests = Vec::new();
        for event in queue {
            let kind = kind(&event).to_owned();
            let kind = kind.as_str();
            if is_request_event(kind) {
                requests.push(event);
                continue;
            }
            let root = event_session(&event).as_deref() == Some(self.engine_ref.as_str());
            let inbox = field(&event, "inboxID").unwrap_or_default().to_owned();
            if kind == "session.inbox.enqueued"
                && root
                && data(&event)["item"]["type"] == "user"
                && !is_own_user_input(&inbox)
            {
                if st.external_prompts.len() >= super::state::MAX_BUFFERED_EVENTS
                    && !st.external_prompts.contains_key(&inbox)
                {
                    st.wakes.append(taken);
                    self.broken(st, "OpenCode 2 external prompt limit exceeded");
                    return Some(unknown("OpenCode 2 could not recover background input"));
                }
                st.external_prompts.insert(
                    inbox,
                    data(&event)["item"]["payload"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                );
                continue;
            }
            let current_running = added
                .last()
                .or(taken.last())
                .is_some_and(|wake| wake.running);
            if kind == "session.inbox.cancelled" && st.external_prompts.remove(&inbox).is_some() {
                continue;
            }
            if kind == "session.inbox.delivered"
                && !current_running
                && st.external_prompts.remove(&inbox).is_some()
            {
                continue;
            }
            if root && kind == "session.execution.started" && !current_running {
                added.push(Wake::new());
            }
            let current = match added.last_mut() {
                Some(wake) => wake,
                None => match taken.last_mut() {
                    Some(wake) => wake,
                    None => continue,
                },
            };
            current.bytes += bytes(&event);
            current.events.push(event);
            if root && is_terminal(kind) {
                current.running = false;
            }
        }
        let added_keys: Vec<String> = added.iter().map(|wake| wake.key.clone()).collect();
        st.wakes.append(taken);
        st.wakes.extend(added);
        if !requests.is_empty() && rejected {
            self.recover_requests(st, requests);
        }
        if rejected {
            for key in added_keys {
                self.offer_wake(st, &key, true);
            }
        }
        None
    }

    /// `session.ts:882-906` `steer`.
    pub(super) async fn steer(self: &Arc<Self>, turn_id: &str, inputs: Vec<Input>) -> SteerResult {
        let id = format!(
            "{STEER_INPUT_PREFIX}{}:{}",
            self.engine_ref,
            uuid::Uuid::new_v4()
        );
        {
            let mut st = self.st();
            let closed = st.closed || st.recovering;
            let Some(turn) = st
                .active
                .as_mut()
                .filter(|turn| turn.id == turn_id && turn.admitted && !turn.interrupted && !closed)
            else {
                return SteerResult::Declined {
                    reason: "OpenCode 2 turn is not available for steering".into(),
                };
            };
            let steer = Steer {
                input_ids: inputs.iter().map(|input| input.input_id.clone()).collect(),
                accepted: false,
                ready: false,
                sent: false,
                invalidated: Signal::new(),
                outcome: None,
                reported: false,
            };
            turn.steers.push((id.clone(), steer));
        }
        let prompt = attachments::prompt(&inputs, None, false).await;
        let text = prompt
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let files = prompt
            .get("files")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if text.is_empty() && files.is_empty() {
            if let Some(turn) = self.st().active.as_mut().filter(|turn| turn.id == turn_id) {
                turn.remove_steer(&id);
            }
            self.settle_later(turn_id.to_owned());
            return SteerResult::Declined {
                reason: "OpenCode 2 requires text or an attachment".into(),
            };
        }
        let invalidated = {
            let mut st = self.st();
            let closed = st.closed;
            let Some(steer) = st
                .active
                .as_mut()
                .filter(|turn| turn.id == turn_id && !closed)
                .and_then(|turn| turn.steer_mut(&id))
            else {
                return SteerResult::Declined {
                    reason: "OpenCode 2 session ended before steering".into(),
                };
            };
            steer.sent = true;
            steer.invalidated.clone()
        };
        let mut body = json!({"id": id, "text": text, "delivery": "steer"});
        if !files.is_empty() {
            body["files"] = Value::Array(files);
        }
        let send = bounded(30 * SECOND, Some(&self.shutdown), |_| {
            self.api.session_prompt(&self.engine_ref, body)
        });
        let sent = tokio::select! {
            biased;
            _ = invalidated.cancelled() => None,
            sent = send => Some(sent.unwrap_or(Err(ApiError::Cancelled))),
        };
        const UNKNOWN: &str = "OpenCode 2 steering admission is unknown";
        match sent {
            None => SteerResult::Unknown {
                reason: UNKNOWN.into(),
            },
            Some(Ok(_)) => {
                {
                    let mut st = self.st();
                    let closed = st.closed;
                    let Some(steer) = st
                        .active
                        .as_mut()
                        .filter(|turn| turn.id == turn_id && !closed)
                        .and_then(|turn| turn.steer_mut(&id))
                    else {
                        return SteerResult::Unknown {
                            reason: UNKNOWN.into(),
                        };
                    };
                    steer.accepted = true;
                }
                let inner = self.clone();
                let turn_id = turn_id.to_owned();
                tokio::spawn(async move {
                    let mut st = inner.st();
                    let Some(turn) = st.active.as_mut().filter(|turn| turn.id == turn_id) else {
                        return;
                    };
                    if let Some(steer) = turn.steer_mut(&id) {
                        steer.ready = true;
                    }
                    inner.emit_steer(turn, &id);
                    match turn.held.take() {
                        Some(held) if held != TurnOutcome::Done => {
                            inner.finish(&mut st, &turn_id, held)
                        }
                        held => {
                            turn.held = held;
                            inner.settle_if_ready(&mut st, &turn_id);
                        }
                    }
                });
                SteerResult::Accepted
            }
            Some(Err(error)) => {
                let rejected = error.rejected();
                {
                    let mut st = self.st();
                    let removed = st
                        .active
                        .as_mut()
                        .filter(|turn| turn.id == turn_id)
                        .and_then(|turn| turn.remove_steer(&id));
                    if let Some(steer) = removed
                        && steer.sent
                        && steer.outcome.is_none()
                        && !rejected
                    {
                        st.add_stranded(&id);
                    }
                }
                self.settle_later(turn_id.to_owned());
                if rejected {
                    SteerResult::Declined {
                        reason: "OpenCode 2 declined steering".into(),
                    }
                } else {
                    SteerResult::Unknown {
                        reason: UNKNOWN.into(),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn older_than_226_follows_the_ts_regex() {
        for older in ["1.15.13", "2.0.28", "2.2.5", "2.1.9", "2.2.6-beta.1"] {
            assert!(super::older_than_226(older), "{older}");
        }
        for newer in ["2.2.6", "2.2.7", "2.3.0", "3.0.0", "garbage", "2.2"] {
            assert!(!super::older_than_226(newer), "{newer}");
        }
    }
}
