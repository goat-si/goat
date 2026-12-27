//! Effort, fast mode and ultracode on a live process: the `apply_flag_settings` control request
//! (Agent SDK `Query.applyFlagSettings`), so a changed option does not restart the CLI and end what
//! runs inside it.
//!
//! Callers hold the session's `stop_gate`, so one change is applied at a time.

use super::*;

/// How long the session waits for one answer when it states its settings again by itself. Short,
/// because a turn start waits meanwhile.
const RESTATE_TIMEOUT: Duration = Duration::from_secs(10);
/// The pause before the next attempt doubles from the first to the second.
const RESTATE_PAUSE: (Duration, Duration) = (Duration::from_secs(2), Duration::from_secs(30));

/// The options Claude takes on a live process. Thinking is fixed by launch arguments.
const LIVE_FLAGS: [&str; 2] = ["fastMode", "ultracode"];

/// Why a live change did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FlagSettingsError {
    /// This CLI has no such request; remembered for the session.
    Unsupported(String),
    /// Claude refused the values or did not answer. A refusal applies none of them, and sending the
    /// same values again is harmless.
    NotApplied(String),
}

impl FlagSettingsError {
    pub(super) fn into_reason(self) -> String {
        match self {
            Self::Unsupported(reason) | Self::NotApplied(reason) => reason,
        }
    }
}

/// Whether the CLI does not know `apply_flag_settings` at all. Narrower than
/// [session_controls::is_unsupported_control_error], whose "not supported" also fits a refused value
/// such as an effort the model does not have.
fn is_unknown_request(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    [
        "unsupported control request subtype",
        "unknown control request subtype",
        "unknown subtype",
    ]
    .iter()
    .any(|known| lower.contains(known))
}

/// The settings that take a live process from `current` to `next`: empty when they agree, None when
/// the change needs a new process. `launch` holds the launch arguments' own `--settings`, which an
/// option that is no longer set falls back to.
pub(super) fn flag_settings_change(
    current: &CompiledModel,
    next: &CompiledModel,
    launch: &Map<String, Value>,
) -> Option<Map<String, Value>> {
    let value = |model: &CompiledModel, key: &str| {
        model
            .settings
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| *value)
    };
    let stated = |key: &str| match value(next, key) {
        Some(value) => json!(value),
        None => launch.get(key).cloned().unwrap_or(Value::Null),
    };
    let mut change = Map::new();
    for (key, _) in current.settings.iter().chain(&next.settings) {
        if value(current, key) == value(next, key) {
            continue;
        }
        if !LIVE_FLAGS.contains(&key.as_str()) {
            return None;
        }
        change.insert(key.clone(), stated(key));
    }
    if current.effort != next.effort {
        change.insert("effortLevel".into(), json!(next.effort));
        // Claude turns ultracode off with a new effort unless the request states it too.
        change.insert("ultracode".into(), stated("ultracode"));
    }
    Some(change)
}

/// Every live option as recorded, stated in full.
fn recorded_flags(model: &CompiledModel, launch: &Map<String, Value>) -> Map<String, Value> {
    let mut flags = Map::new();
    flags.insert("effortLevel".into(), json!(model.effort));
    for key in LIVE_FLAGS {
        let recorded = model.settings.iter().rev().find(|(name, _)| name == key);
        flags.insert(
            key.into(),
            match recorded {
                Some((_, value)) => json!(value),
                None => launch.get(key).cloned().unwrap_or(Value::Null),
            },
        );
    }
    flags
}

impl Inner {
    /// [flag_settings_change] for this session; None also when it cannot take live changes.
    pub(super) fn live_flag_change(
        &self,
        current: &CompiledModel,
        next: &CompiledModel,
    ) -> Option<Map<String, Value>> {
        let state = self.state.lock().ok()?;
        let change = flag_settings_change(current, next, &state.launch_settings)?;
        let live = !state.flag_settings_unsupported
            && !self.bot_api_confined
            && self.strict_mcp_only_tools.is_none();
        (change.is_empty() || live).then_some(change)
    }

    /// Sends `change`. Never ends the process: after an unanswered request the recorded options stay
    /// as they were and are stated again ([Self::restate_soon]).
    pub(super) async fn apply_flag_settings(
        self: &Arc<Self>,
        change: Map<String, Value>,
    ) -> Result<(), FlagSettingsError> {
        let applied = self
            .send_flag_settings(change, self.options.control_timeout)
            .await;
        if applied.is_err() {
            self.restate_soon();
        }
        applied
    }

    async fn send_flag_settings(
        &self,
        change: Map<String, Value>,
        timeout: Duration,
    ) -> Result<(), FlagSettingsError> {
        let sent = self
            .control(protocol::apply_flag_settings_request(change), timeout)
            .await;
        match sent {
            Ok(_) => Ok(()),
            Err(error) if is_unknown_request(&error) => {
                if let Ok(mut state) = self.state.lock() {
                    state.flag_settings_unsupported = true;
                }
                Err(FlagSettingsError::Unsupported(error))
            }
            Err(error) => {
                if error.starts_with("Control request timeout")
                    && let Ok(mut state) = self.state.lock()
                {
                    state.flags_unconfirmed = true;
                }
                Err(FlagSettingsError::NotApplied(error))
            }
        }
    }

    /// A control request Claude never answered may or may not have taken effect, so the process
    /// state is unknown: end it (the host resumes the session in a known state). A process that runs
    /// background work stays, as it does for a reopen, and the settings are stated again ([Self::restate_soon]).
    pub(super) async fn abandon_if_unconfirmed(self: &Arc<Self>, error: &str) {
        if error.starts_with("Control request timeout") {
            self.leave_unconfirmed().await;
        }
    }

    pub(super) async fn leave_unconfirmed(self: &Arc<Self>) {
        // One step under both locks: a frame that starts work is either seen here (and keeps the process) or
        // read from one that is already being ended.
        let generation = {
            let _gate = self.frame_gate.lock();
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            self.settle_overdue_workflows(&mut state);
            if state.holds_background_work() {
                state.controls_unconfirmed = true;
                drop(state);
                self.restate_soon();
                return;
            }
            let generation = self.generation.load(Ordering::SeqCst);
            self.begin_close(
                &mut state,
                "Claude did not confirm a settings change, so the session was restarted".into(),
            );
            generation
        };
        self.end_process(generation).await;
    }

    /// States the recorded permission mode, model and options again after a change Claude did not
    /// confirm, so no turn runs with one GOAT does not know of. Callers hold `stop_gate`.
    pub(super) async fn restate_controls(self: &Arc<Self>) -> Result<(), String> {
        let confirmed = self.confirm_recorded(self.options.control_timeout).await;
        if confirmed.is_err() {
            self.leave_unconfirmed().await;
        }
        confirmed
    }

    /// The same without waiting for the next turn: background work goes on meanwhile and must not run
    /// under a permission mode GOAT does not know of. Repeats until Claude confirms, the process is
    /// gone, or none holds it any more (then it ends).
    pub(super) fn restate_soon(self: &Arc<Self>) {
        {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            let unknown = state.controls_unconfirmed || state.flags_unconfirmed;
            if !unknown || state.exited || state.restating {
                return;
            }
            state.restating = true;
        }
        let session = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut pause = RESTATE_PAUSE.0;
            while let Some(inner) = session.upgrade() {
                {
                    let stopped = inner.stop_asked.notified();
                    tokio::pin!(stopped);
                    stopped.as_mut().enable();
                    let _gate = inner.stop_gate.lock().await;
                    if inner.is_restated() {
                        return;
                    }
                    let timeout = inner.options.control_timeout.min(RESTATE_TIMEOUT);
                    // A stop does not wait for Claude's answer. It is asked again if the turn goes on.
                    let confirmed = tokio::select! {
                        biased;
                        () = stopped => None,
                        confirmed = inner.confirm_recorded(timeout) => Some(confirmed),
                    };
                    if matches!(confirmed, Some(Err(_))) && !inner.is_restated() {
                        inner.leave_unconfirmed().await;
                    }
                    if inner.is_restated() {
                        return;
                    }
                }
                drop(inner);
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(RESTATE_PAUSE.1);
            }
        });
    }

    /// Whether nothing is left to state again. Ends the task of [Self::restate_soon] if so.
    fn is_restated(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return true;
        };
        let done = state.exited || !(state.controls_unconfirmed || state.flags_unconfirmed);
        if done {
            state.restating = false;
        }
        done
    }

    async fn confirm_recorded(&self, timeout: Duration) -> Result<(), String> {
        let (model, mode, controls, flags) = {
            let state = self.state.lock().map_err(|_| "state poisoned")?;
            let flags = state
                .flags_unconfirmed
                .then(|| recorded_flags(&state.model, &state.launch_settings));
            (
                state.model.api_model_id.clone(),
                state.permission_mode,
                state.controls_unconfirmed,
                flags,
            )
        };
        let mut requests = Vec::new();
        if controls {
            requests.push(json!({"subtype": "set_permission_mode", "mode": mode.as_str()}));
            if !model.is_empty() {
                requests.push(json!({"subtype": "set_model", "model": model}));
            }
        }
        let mut failed = None;
        for request in requests {
            if let Err(error) = self.control(request, timeout).await {
                failed = Some(error);
                break;
            }
        }
        if failed.is_none()
            && let Some(flags) = flags
        {
            // A CLI that does not know the request changed nothing the first time either.
            if let Err(FlagSettingsError::NotApplied(error)) =
                self.send_flag_settings(flags, timeout).await
            {
                failed = Some(error);
            }
        }
        if let Some(error) = failed {
            return Err(format!("Claude did not confirm its settings: {error}"));
        }
        if let Ok(mut state) = self.state.lock() {
            state.controls_unconfirmed = false;
            state.flags_unconfirmed = false;
        }
        Ok(())
    }

    /// Records the options the live process now runs with.
    pub(super) fn note_applied_flags(&self, applied: &CompiledModel) {
        if let Ok(mut state) = self.state.lock() {
            state.model.effort.clone_from(&applied.effort);
            state.model.settings.clone_from(&applied.settings);
        }
    }

    /// The live part of [EngineSession::set_config]: the model, then the permission mode, with the
    /// model set back when the mode is refused.
    pub(super) async fn set_live_model_and_mode(
        self: &Arc<Self>,
        current_model: &CompiledModel,
        model: &CompiledModel,
        current_mode: PermissionMode,
        mode: PermissionMode,
    ) -> Result<(), EngineError> {
        let model_changed =
            model.api_model_id != current_model.api_model_id && !model.api_model_id.is_empty();
        if model_changed
            && let Err(error) = self
                .control(
                    json!({"subtype": "set_model", "model": model.api_model_id}),
                    self.options.control_timeout,
                )
                .await
        {
            self.abandon_if_unconfirmed(&error).await;
            return Err(EngineError::Transport(error));
        }
        if model_changed && let Ok(mut state) = self.state.lock() {
            state.model.api_model_id = model.api_model_id.clone();
            state.model.mandatory_thinking = model.mandatory_thinking;
        }
        if mode != current_mode {
            let changed = self
                .control(
                    json!({"subtype": "set_permission_mode", "mode": mode.as_str()}),
                    self.options.control_timeout,
                )
                .await;
            if let Err(error) = changed {
                if error.starts_with("Control request timeout") {
                    self.abandon_if_unconfirmed(&error).await;
                    return Err(EngineError::Transport(error));
                }
                if !model_changed {
                    return Err(EngineError::Transport(error));
                }
                // The change failed halfway: set the model back so the session is as it was.
                // The stored model always names the one Claude runs.
                let restored = self
                    .control(
                        json!({"subtype": "set_model", "model": current_model.api_model_id}),
                        self.options.control_timeout,
                    )
                    .await;
                if let Err(rollback_error) = &restored {
                    self.abandon_if_unconfirmed(rollback_error).await;
                }
                return Err(EngineError::Transport(match restored {
                    Ok(_) => {
                        if let Ok(mut state) = self.state.lock() {
                            state.model.api_model_id = current_model.api_model_id.clone();
                        }
                        format!("{error}; the model was set back")
                    }
                    Err(_) => format!(
                        "{error}; the model stays {} (setting it back failed)",
                        model.api_model_id
                    ),
                }));
            }
            if let Ok(mut state) = self.state.lock() {
                state.permission_mode = mode;
            }
        }
        Ok(())
    }

    /// Why a change that needs a new process cannot have one now.
    pub(super) fn reopen_refusal(&self) -> &'static str {
        let workflow = self
            .state
            .lock()
            .is_ok_and(|state| !state.active_workflows.is_empty());
        if workflow {
            WORKFLOW_BLOCKS_REOPEN
        } else {
            BACKGROUND_WORK_BLOCKS_REOPEN
        }
    }
}
