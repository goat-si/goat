//! Turn admission, idle barrier, abort settlement and per-turn config for a Pi session.
use super::*;

/// P0-01.8: the state lock, with a permit of `gate` when there is one. The permit is taken
/// first and never held while waiting for the lock (the pump holds it up to 2 s around a
/// stats call when a turn settles): a busy lock drops the permit, waits and asks again.
/// `Err` is the reason to decline with: the gate refused, or Pi's input closed while it
/// waited. Nothing was written.
pub(super) async fn permitted_state<'a>(
    shared: &'a Mutex<Shared>,
    client: &Client,
    gate: Option<&Arc<dyn SendGate>>,
) -> Result<(Option<SendPermit>, tokio::sync::MutexGuard<'a, Shared>), String> {
    let Some(gate) = gate else {
        return Ok((None, shared.lock().await));
    };
    loop {
        let permit = match client.conn.permit(gate).await {
            Ok(permit) => permit,
            Err(CallError::SendRefused) => return Err(SEND_REFUSED_MEMORY_WITHDRAWN.into()),
            Err(_) => {
                let name = shared.lock().await.translator.name();
                return Err(format!("{name} exited; the session is over"));
            }
        };
        match shared.try_lock() {
            Ok(state) => return Ok((Some(permit), state)),
            Err(_) => {
                drop(permit);
                drop(shared.lock().await);
            }
        }
    }
}

impl PiSession {
    /// Pi's state, read behind every earlier native event (the reply is routed through the
    /// pump). None when Pi is idle and the turn may start.
    pub(super) async fn idle_barrier(&self) -> Option<TurnStartResult> {
        let barrier_id = self.client.next_id();
        let (barrier_tx, barrier_rx) = oneshot::channel();
        {
            let mut state = self.shared.lock().await;
            // Checked with the barrier inserted under the same lock: after Exited nothing is
            // written to Pi and there is nothing to wait for.
            if state.exited {
                return Some(TurnStartResult::Declined {
                    reason: self.says("exited; the session is over"),
                });
            }
            state.barriers.insert(barrier_id.clone(), barrier_tx);
        }
        if let Err(error) = self
            .client
            .conn
            .send(&json!({"type":"get_state","id":barrier_id.clone()}))
            .await
        {
            self.shared.lock().await.barriers.remove(&barrier_id);
            return Some(TurnStartResult::Unknown {
                reason: error.to_string(),
            });
        }
        match tokio::time::timeout(TIMEOUT, barrier_rx).await {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => {
                return Some(TurnStartResult::RefusedUnowned {
                    reason: self.says("is not idle"),
                });
            }
            _ => {
                let mut state = self.shared.lock().await;
                state.barriers.remove(&barrier_id);
                // No prompt was written: a Pi that exited meanwhile ran nothing of this turn.
                if state.exited {
                    return Some(TurnStartResult::Declined {
                        reason: self.says("exited before the turn started"),
                    });
                }
                return Some(TurnStartResult::Unknown {
                    reason: self.says("idle check did not complete"),
                });
            }
        }
        None
    }
    pub(super) async fn finish_abort(&self, turn_id: &str, rejected: bool) {
        let mut state = self.shared.lock().await;
        if state.turn.as_deref() != Some(turn_id) {
            return;
        }
        if rejected {
            state.translator.cancel_interrupt();
        }
        state.abort_pending = false;
        if state.settled.is_some() && state.pending_prompts.is_empty() {
            start_probe(
                &mut state,
                self.shared.clone(),
                self.client.clone(),
                self.events.clone(),
            )
            .await;
        }
    }
    /// An engine that predates the scope ignores the field.
    fn scopes_model(&self) -> bool {
        self.profile == PiProfile::Omo || self.host_capabilities.contains("session_model_scope")
    }
    // v1 adapter.ts:2550-2621, match reported model pairs before slug splitting.
    pub(super) async fn apply_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        if settings.runtime_mode != self.runtime_mode {
            return Err(EngineError::Unsupported(
                self.says("runtime mode changes require a new session"),
            ));
        }
        if self.shared.lock().await.exited {
            return Err(EngineError::Transport(
                self.says("exited; the session is over"),
            ));
        }
        let slug = &settings.model_selection.model;
        let live = self
            .client
            .call(json!({"type":"get_state"}))
            .await
            .map_err(|error| self.err(error))?;
        {
            let mut state = self.shared.lock().await;
            if changed_session(&state, &live) {
                let process = state.exit_saying(
                    "session file changed; cannot safely resume this session",
                    &self.events,
                );
                drop(state);
                if let Some(process) = process {
                    process.lock().await.kill_group();
                }
                return Err(EngineError::Transport(
                    self.says("session file changed; cannot safely resume this session"),
                ));
            }
        }
        let selected = if slug == "default" {
            self.baseline_model.clone()
        } else {
            let inventory = self
                .client
                .call(json!({"type":"get_available_models"}))
                .await
                .map_err(|error| self.err(error))?;
            let found = inventory
                .get("models")
                .and_then(Value::as_array)
                .and_then(|models| {
                    models.iter().find_map(|m| {
                        let p = m.get("provider")?.as_str()?;
                        let id = m.get("id")?.as_str()?;
                        (format!("{p}/{id}") == *slug).then(|| (p.to_owned(), id.to_owned()))
                    })
                });
            Some(
                found
                    .or_else(|| {
                        slug.split_once('/')
                            .filter(|(a, b)| !a.is_empty() && !b.is_empty())
                            .map(|(a, b)| (a.to_owned(), b.to_owned()))
                    })
                    .ok_or_else(|| {
                        EngineError::Transport(format!(
                            "{} model '{slug}' must use provider/model format",
                            self.profile.name()
                        ))
                    })?,
            )
        };
        let current_model = live
            .get("model")
            .and_then(|m| Some((m.get("provider")?.as_str()?, m.get("id")?.as_str()?)));
        let model_changed = selected
            .as_ref()
            .is_some_and(|(provider, id)| current_model != Some((provider.as_str(), id.as_str())));
        let reported_model = if model_changed && let Some((provider, id)) = selected {
            // Unscoped, the switch also becomes the person's default model for every new session.
            let mut request = json!({"type":"set_model","provider":provider,"modelId":id});
            if self.scopes_model() {
                request["scope"] = json!("session");
            }
            self.client
                .call(request)
                .await
                .map_err(|error| self.err(error))?
        } else {
            live["model"].clone()
        };
        self.shared
            .lock()
            .await
            .translator
            .set_model(&reported_model);
        let thinking = settings
            .model_selection
            .options
            .as_ref()
            .and_then(|opts| opts.iter().find(|v| v.id == "thinking"))
            .and_then(|v| match &v.value {
                ProviderOptionSelectionValue::Text(v) => Some(v.clone()),
                _ => None,
            })
            .or_else(|| {
                (slug == "default")
                    .then(|| self.baseline_thinking.clone())
                    .flatten()
            });
        if let Some(level) = thinking
            && ["off", "minimal", "low", "medium", "high", "xhigh", "max"].contains(&level.as_str())
            && (model_changed
                || live.get("thinkingLevel").and_then(Value::as_str) != Some(level.as_str()))
        {
            let mut request = json!({"type":"set_thinking_level","level":level});
            if self.scopes_model() {
                request["scope"] = json!("turn");
            }
            self.client
                .call(request)
                .await
                .map_err(|error| self.err(error))?;
        }
        let tier = settings
            .model_selection
            .options
            .as_ref()
            .and_then(|opts| opts.iter().find(|v| v.id == "serviceTier"))
            .and_then(|v| match &v.value {
                ProviderOptionSelectionValue::Text(v) if v != "default" => Some(v.clone()),
                _ => None,
            });
        self.apply_service_tier(tier, model_changed).await
    }
}
