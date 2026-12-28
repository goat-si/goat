//! Turn admission, continuations, steering and interrupts (index.ts `startTurn`, `startContinuation`,
//! `steer`, `interrupt`).

use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::{
    EngineError, EngineInput, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SteerResult, TurnSettings,
    TurnStartResult,
};
use serde_json::{Map, Value, json};

use super::Inner;
use super::compact;
use super::goal_command;
use super::mode::{ConfigGuard, ModeError, sync_mode, sync_model};
use super::state::{State, Turn, Wake};
use crate::jsonl::WriteCancel;
use crate::muse::attachments::{build_input_parts, build_text_parts};
use crate::muse::wire::{MspError, mint_command_id};

/// index.ts `interrupt`: how long a stop may take before the session is given up.
const INTERRUPT_CONFIRM: Duration = Duration::from_secs(30);

pub(super) const NEEDS_FRESH_HOST: &str =
    "Entering or leaving full access requires a fresh Muse host";
const SETTINGS_CHANGED: &str =
    "The thread's settings changed before the turn started. Send it again.";
pub(super) const STOPPED_EARLY: &str = "Muse turn was stopped before it started";
pub(super) const MODE_NOT_CHANGED: &str = "Muse did not change the approval mode";

/// The helper session refuses unknown attachment kinds before the engine sees the input.
fn unsupported_attachment(inputs: &[EngineInput]) -> Option<String> {
    inputs
        .iter()
        .flat_map(|input| &input.attachments)
        .find_map(|attachment| {
            if let goat2_contracts::ChatAttachmentType::Unknown(kind) = &attachment.kind {
                Some(format!("Unsupported attachment type: {kind}"))
            } else {
                None
            }
        })
}

pub(super) fn declined(reason: &str) -> TurnStartResult {
    TurnStartResult::Declined {
        reason: reason.to_string(),
    }
}

pub(super) fn unknown(reason: &str) -> TurnStartResult {
    TurnStartResult::Unknown {
        reason: reason.to_string(),
    }
}

/// `textInput`: the inputs' texts, joined.
fn display_text(inputs: &[EngineInput]) -> String {
    inputs
        .iter()
        .map(|input| input.text.as_str())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The input parts (index.ts: `buildMuseInputParts` when any input has attachments, else
/// `buildMuseTextParts`). Attachment files are read off the runtime.
async fn input_parts(
    inner: &Arc<Inner>,
    inputs: &[EngineInput],
    preamble: Option<String>,
) -> Result<Vec<Value>, String> {
    if !inputs.iter().any(|input| !input.attachments.is_empty()) {
        return build_text_parts(inputs, preamble.as_deref());
    }
    let inputs = inputs.to_vec();
    let thread = inner.config.thread_id.clone();
    let resolver = inner.attachments.clone();
    tokio::task::spawn_blocking(move || {
        build_input_parts(&inputs, &thread, resolver.as_ref(), preamble.as_deref())
    })
    .await
    .unwrap_or_else(|_| Err("Cannot read Muse image".to_string()))
}

/// Replays the events queued while a turn was being admitted, then lets new ones through
/// (index.ts: the `setImmediate` drain). Runs under the state lock, so nothing overtakes the queue.
pub(super) fn drain(inner: &Arc<Inner>, state: &mut State, turn_id: &str) {
    let Some(turn) = state.active.as_mut().filter(|turn| turn.id == turn_id) else {
        return;
    };
    turn.draining = false;
    let queued = std::mem::take(&mut turn.queue);
    for (method, params) in queued {
        inner.replay(state, &method, params);
    }
}

/// index.ts `startTurn`.
pub(super) async fn start_turn(
    inner: &Arc<Inner>,
    inputs: Vec<EngineInput>,
    settings: &TurnSettings,
    gate: Option<Arc<dyn SendGate>>,
) -> TurnStartResult {
    if let Some(reason) = unsupported_attachment(&inputs) {
        return TurnStartResult::Declined { reason };
    }
    let (preamble, epoch, starting) = {
        let mut state = inner.lock();
        if state.closed {
            return declined("Muse host is closed");
        }
        if state.uncertain {
            return declined("Muse turn admission requires session recovery");
        }
        if state.active.is_some() || state.starting {
            return declined("Muse already has an active turn");
        }
        if settings.model_selection.instance_id.as_str() != inner.config.model_instance_id {
            return declined("Model selection belongs to another Muse instance");
        }
        let starting = Starting::begin(inner, &mut state);
        (state.preamble.clone(), state.config_epoch, starting)
    };
    let result = if compact::is_compact_command(&inputs) {
        compact::start(inner, settings.run_id.clone()).await
    } else if let Some(command) = goal_command::parse(&inputs) {
        goal_command::start(inner, command, settings, gate, epoch).await
    } else {
        admit(inner, &inputs, settings, gate, preamble, epoch).await
    };
    starting.end(&mut inner.lock());
    result
}

/// A start in flight: an unnamed interrupt stops it.
struct Starting<'a> {
    inner: &'a Arc<Inner>,
    ended: bool,
}

impl<'a> Starting<'a> {
    fn begin(inner: &'a Arc<Inner>, state: &mut State) -> Self {
        state.starting = true;
        state.start_stopped = false;
        // A fresh write cancel for this start (the previous one may be cancelled).
        if let Ok(mut cancel) = inner.start_cancel.lock() {
            *cancel = Arc::new(WriteCancel::new());
        }
        Self {
            inner,
            ended: false,
        }
    }

    fn end(mut self, state: &mut State) {
        self.ended = true;
        state.starting = false;
        state.start_stopped = false;
    }
}

/// The caller stopped waiting for the start: it is over, and a turn it already sent has an unknown outcome.
impl Drop for Starting<'_> {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        let mut state = self.inner.lock();
        state.starting = false;
        state.start_stopped = false;
        if let Some(turn) = state.active.take_if(|turn| !turn.admitted) {
            turn.finish();
            // A compaction runs no prompt, so another one or a turn may follow.
            state.uncertain |= !turn.compacting;
        }
    }
}

/// The settings, held for this start and brought to `settings`' mode. Declined when it was stopped while it
/// waited, or when another change overlapped it.
async fn hold_settings<'a>(
    inner: &'a Arc<Inner>,
    settings: &TurnSettings,
    epoch: u64,
) -> Result<ConfigGuard<'a>, TurnStartResult> {
    let cancel = start_cancel(inner);
    let config = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(declined(STOPPED_EARLY)),
        config = inner.config_lock.lock() => config,
    };
    if inner.lock().config_epoch != epoch {
        return Err(declined(SETTINGS_CHANGED));
    }
    // A stop leaves the change unconfirmed, and the next start sends its own mode.
    tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(declined(STOPPED_EARLY)),
        applied = apply_mode(inner, settings, &config) => applied?,
    }
    Ok(config)
}

/// Holds the settings with the thread's mode and model in effect. The turn never runs in a looser mode than
/// the thread's.
pub(super) async fn prepare<'a>(
    inner: &'a Arc<Inner>,
    settings: &TurnSettings,
    epoch: u64,
) -> Result<ConfigGuard<'a>, TurnStartResult> {
    if inner.lock().closed {
        return Err(declined("Muse host is closed"));
    }
    let config = hold_settings(inner, settings, epoch).await?;
    let cancel = start_cancel(inner);
    let synced = tokio::select! {
        biased;
        () = cancel.cancelled() => Err(MspError::Cancelled),
        synced = sync_model(inner, &settings.model_selection, &config) => synced,
    };
    match synced {
        Ok(()) => Ok(config),
        Err(error) => Err(admission_failed(inner, &error, false)),
    }
}

impl Inner {
    /// The turn a start waits to be admitted. It takes over a wake turn that is still held.
    pub(super) fn begin_turn(&self, state: &mut State, id: &str) {
        let mut turn = Turn::new(id.to_owned(), id.to_owned(), false);
        if let Some(wake) = state.wake.take() {
            self.emit(json!({ "type": "continuation_withdrawn", "key": wake.offer }));
            turn.adopted_wake = Some(wake.id.clone());
            turn.joined.insert(wake.id);
            turn.queue.extend(wake.events);
        }
        state.active = Some(turn);
    }
}

/// The body of `startTurn` between `starting = true` and `finally`.
async fn admit(
    inner: &Arc<Inner>,
    inputs: &[EngineInput],
    settings: &TurnSettings,
    gate: Option<Arc<dyn SendGate>>,
    preamble: String,
    epoch: u64,
) -> TurnStartResult {
    let parts = match input_parts(inner, inputs, Some(preamble)).await {
        Ok(parts) => parts,
        Err(reason) => return declined(&reason),
    };
    let config = match prepare(inner, settings, epoch).await {
        Ok(config) => config,
        Err(refused) => return refused,
    };
    let id = mint_command_id();
    {
        let mut state = inner.lock();
        // The host stopped this start before anything carrying it went out: nothing reaches Muse.
        if state.start_stopped {
            return declined(STOPPED_EARLY);
        }
        inner.begin_turn(&mut state, &id);
    }
    let effort = settings
        .model_selection
        .options
        .iter()
        .flatten()
        .find(|option| option.id == "reasoningEffort")
        .and_then(|option| serde_json::to_value(&option.value).ok())
        .filter(Value::is_string);
    let text = display_text(inputs);
    let mut params = Map::new();
    params.insert("input".into(), Value::Array(parts));
    params.insert(
        "displayText".into(),
        json!(if text.is_empty() {
            "Image attachment".to_string()
        } else {
            text
        }),
    );
    params.insert("workspaceRoots".into(), json!(inner.config.workspace_roots));
    params.insert("ifBusy".into(), json!("queue"));
    if let Some(effort) = effort {
        params.insert("reasoningEffort".into(), effort);
    }
    let answer = inner
        .command_until(
            "turn/start",
            params,
            Some(id.clone()),
            gate,
            Some(start_cancel(inner)),
        )
        .await;
    drop(config);
    let ack = match answer {
        Ok(ack) => ack,
        Err(error) => return admission_failed(inner, &error, true),
    };
    if ack.get("turnId").and_then(Value::as_str) != Some(id.as_str()) {
        inner.fail("Muse admitted an unowned turn");
        return unknown("Muse admitted an unowned turn");
    }
    let mut state = inner.lock();
    if state.closed || state.active.as_ref().map(|turn| turn.id.as_str()) != Some(id.as_str()) {
        return unknown("Muse host exited during turn admission");
    }
    state.preamble.clear();
    state.preamble_sent = true;
    let stopped = state.start_stopped;
    if let Some(turn) = state.active.as_mut() {
        turn.admitted = true;
    }
    // Before the turn's first event. A stopped turn is not announced.
    if !stopped {
        inner.turn_started(settings.run_id.clone(), &id);
    }
    drain(inner, &mut state, &id);
    drop(state);
    if stopped {
        // The host's stop raced the admission: the start it held is interrupted now.
        stop_admitted(inner, &id);
    }
    TurnStartResult::Accepted { turn_id: id }
}

async fn apply_mode(
    inner: &Arc<Inner>,
    settings: &TurnSettings,
    config: &ConfigGuard<'_>,
) -> Result<(), TurnStartResult> {
    sync_mode(inner, &settings.runtime_mode, config)
        .await
        .map_err(|error| match error {
            ModeError::NeedsNewProcess => declined(NEEDS_FRESH_HOST),
            ModeError::Failed(error) => {
                report_sign_in(inner, &error);
                declined(MODE_NOT_CHANGED)
            }
        })
}

/// Interrupt an admitted turn in the background (an unnamed interrupt answers at once).
pub(super) fn stop_admitted(inner: &Arc<Inner>, turn_id: &str) {
    let inner = Arc::clone(inner);
    let turn_id = turn_id.to_string();
    tokio::spawn(async move {
        let _ = interrupt(&inner, &turn_id).await;
    });
}

/// index.ts `startTurn` `catch`: a refusal is declined, anything else may have reached Muse.
pub(super) fn admission_failed(
    inner: &Arc<Inner>,
    error: &MspError,
    sent: bool,
) -> TurnStartResult {
    let not_admitted = !sent
        || error.is_admission_refusal()
        || matches!(
            error,
            MspError::Cancelled | MspError::SendRefused | MspError::NotSent(_) | MspError::Size(_)
        );
    {
        let mut state = inner.lock();
        let turn = state.active.take();
        // No input was admitted. Offer an adopted wake again (its native turn still
        // runs), and what arrived meanwhile is handled as if no turn were starting.
        // Otherwise the turn may exist, and only agents of earlier turns hear of theirs.
        if let Some(turn) = turn.as_ref().filter(|_| !not_admitted) {
            for (method, params) in &turn.queue {
                inner.notify_outliving(&mut state, method, params);
            }
        }
        if not_admitted && let Some(turn) = turn {
            if let Some(id) = turn.adopted_wake.clone()
                && state.wake.is_none()
                && !state.closed
            {
                let offer = format!("continuation:{}", uuid::Uuid::new_v4());
                state.wake = Some(Wake {
                    id,
                    offer: offer.clone(),
                    events: Vec::new(),
                });
                inner.emit(json!({
                    "type": "continuation_requested",
                    "key": offer,
                    "text": "Background work completed",
                }));
            }
            for (method, params) in turn.queue {
                inner.replay(&mut state, &method, params);
            }
        }
    }
    report_sign_in(inner, error);
    // P0-01.8: refused by the send gate, or never written: nothing reached Muse.
    match error {
        MspError::Size(error) => return declined(&error.to_string()),
        MspError::Cancelled => return declined(STOPPED_EARLY),
        MspError::SendRefused => return declined(SEND_REFUSED_MEMORY_WITHDRAWN),
        MspError::NotSent(reason) => return declined(reason),
        _ => {}
    }
    let refused = !sent || error.is_admission_refusal();
    if refused {
        declined("Muse could not start the turn")
    } else {
        inner.lock().uncertain = true;
        unknown("Muse turn admission is unknown")
    }
}

fn report_sign_in(inner: &Arc<Inner>, error: &MspError) {
    if error.looks_like_auth() {
        inner.emit(json!({ "type": "auth_required", "turnId": null, "url": null, "message": "Muse requires sign-in" }));
    }
}

/// The current start's write cancel.
pub(super) fn start_cancel(inner: &Arc<Inner>) -> Arc<WriteCancel> {
    inner
        .start_cancel
        .lock()
        .map(|cancel| Arc::clone(&cancel))
        .unwrap_or_else(|poisoned| Arc::clone(&poisoned.into_inner()))
}

/// index.ts `startContinuation`: run the held wake turn under a GOAT turn id.
pub(super) async fn start_continuation(
    inner: &Arc<Inner>,
    key: &str,
    inputs: &[EngineInput],
    settings: &TurnSettings,
) -> TurnStartResult {
    if let Some(reason) = unsupported_attachment(inputs) {
        return TurnStartResult::Declined { reason };
    }
    let available = |state: &State| {
        state.wake.as_ref().is_some_and(|wake| wake.offer == key)
            && !state.closed
            && state.active.is_none()
            && !state.uncertain
    };
    let (epoch, starting) = {
        let mut state = inner.lock();
        if !available(&state) || state.starting {
            return declined("Muse continuation is no longer available");
        }
        if settings.model_selection.instance_id.as_str() != inner.config.model_instance_id {
            return declined("Muse continuation settings do not match");
        }
        let starting = Starting::begin(inner, &mut state);
        (state.config_epoch, starting)
    };
    let config = hold_settings(inner, settings, epoch).await;
    let mut state = inner.lock();
    let stopped = state.start_stopped;
    starting.end(&mut state);
    // A refused offer stays held: the host may take it later.
    let _config = match config {
        Ok(config) => config,
        Err(refused) => return refused,
    };
    if stopped {
        return declined(STOPPED_EARLY);
    }
    if !available(&state) {
        return declined("Muse continuation is no longer available");
    }
    let Some(wake) = state.wake.take() else {
        return declined("Muse continuation is no longer available");
    };
    let id = uuid::Uuid::new_v4().to_string();
    let mut turn = Turn::new(id.clone(), wake.id, true);
    turn.queue = wake.events;
    state.active = Some(turn);
    drain(inner, &mut state, &id);
    TurnStartResult::Accepted { turn_id: id }
}

/// index.ts `steer`: `turn/steer` into the running Muse turn, under the session's gate.
pub(super) async fn steer(
    inner: &Arc<Inner>,
    turn_id: &str,
    inputs: Vec<EngineInput>,
) -> SteerResult {
    if let Some(reason) = unsupported_attachment(&inputs) {
        return SteerResult::Declined { reason };
    }
    let cannot = || SteerResult::Declined {
        reason: "This Muse turn cannot be steered".into(),
    };
    let steerable = |turn: &Turn| turn.id == turn_id && !turn.compacting;
    if !inner.lock().active.as_ref().is_some_and(steerable) {
        return cannot();
    }
    let parts = match input_parts(inner, &inputs, None).await {
        Ok(parts) => parts,
        Err(reason) => return SteerResult::Declined { reason },
    };
    let native = {
        let state = inner.lock();
        match state.active.as_ref().filter(|turn| turn.id == turn_id) {
            Some(turn) => turn.native.clone(),
            None => return cannot(),
        }
    };
    let mut params = Map::new();
    params.insert("expectedTurnId".into(), json!(native));
    params.insert("input".into(), Value::Array(parts));
    match inner
        .command("turn/steer", params, None, inner.gate.clone())
        .await
    {
        Ok(ack) => {
            let state = inner.lock();
            if state.closed || state.active.as_ref().map(|turn| turn.id.as_str()) != Some(turn_id) {
                return SteerResult::Unknown {
                    reason: "Muse turn ended before steering settled".into(),
                };
            }
            if ack.get("turnId").and_then(Value::as_str) != Some(native.as_str()) {
                return SteerResult::Unknown {
                    reason: "Muse steering targeted a different turn".into(),
                };
            }
            // MSP turn/steer answers once the input is in the running turn; the host wants every
            // accepted steer settled before that turn's turn_finished.
            let ids: Vec<Value> = inputs.iter().map(|input| json!(input.input_id)).collect();
            inner.emit(json!({
                "type": "steer_updated",
                "turnId": turn_id,
                "inputIds": ids,
                "status": { "type": "completed" },
            }));
            SteerResult::Accepted
        }
        Err(MspError::Size(error)) => SteerResult::Declined {
            reason: error.to_string(),
        },
        Err(MspError::SendRefused) => SteerResult::Declined {
            reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
        },
        Err(MspError::NotSent(reason)) => SteerResult::Declined { reason },
        Err(error) if error.is_admission_refusal() => SteerResult::Declined {
            reason: "Muse declined steering".into(),
        },
        Err(_) => SteerResult::Unknown {
            reason: "Muse steering outcome is unknown".into(),
        },
    }
}

/// index.ts `interrupt`: stop joined turns, then the turn itself, and wait for its end.
pub(super) async fn interrupt(inner: &Arc<Inner>, turn_id: &str) -> Result<(), EngineError> {
    // goat2-host-core host_runs.rs `spawn_start_interrupt`: an interrupt that names no turn applies to the
    // start the engine holds when it lands.
    if turn_id.is_empty() {
        let mut state = inner.lock();
        if !state.starting {
            return Ok(());
        }
        let admitted = state
            .active
            .as_ref()
            .filter(|turn| turn.admitted)
            .map(|turn| turn.id.clone());
        match admitted {
            // Admitted just now, before the start returned: interrupt that turn.
            Some(id) => {
                drop(state);
                stop_admitted(inner, &id);
            }
            None => {
                state.start_stopped = true;
                // A turn/start still waiting for its write (a send permit, a retry pause) is given up.
                start_cancel(inner).cancel();
            }
        }
        return Ok(());
    }
    let (joined, native, mut done) = {
        let mut state = inner.lock();
        let Some(turn) = state.active.as_mut().filter(|turn| turn.id == turn_id) else {
            return Ok(());
        };
        turn.interrupted = true;
        if turn.compacting {
            inner.stop_compaction(&mut state);
            return Ok(());
        }
        (
            turn.joined.iter().cloned().collect::<Vec<_>>(),
            turn.native.clone(),
            turn.done.subscribe(),
        )
    };
    let stop = |id: String| {
        let mut params = Map::new();
        params.insert("turnId".into(), json!(id));
        params
    };
    for id in joined {
        let _ = inner.command("turn/interrupt", stop(id), None, None).await;
    }
    let confirmed = match inner
        .command("turn/interrupt", stop(native), None, None)
        .await
    {
        Ok(_) => tokio::time::timeout(INTERRUPT_CONFIRM, done.wait_for(|done| *done))
            .await
            .is_ok(),
        Err(_) => false,
    };
    if confirmed {
        Ok(())
    } else {
        inner.fail("Muse did not confirm interruption");
        Err(EngineError::Transport(
            "Muse could not interrupt the turn".into(),
        ))
    }
}
