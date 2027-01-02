//! The Claude CLI process: launch environment, redaction, stdin frames, control requests, spawn,
//! stdout framing, and exit settlement.

mod lifecycle;
mod spawn;

use super::*;

impl Inner {
    /// An environment variable as the CLI sees it: the instance env over the inherited one.
    pub(super) fn launch_env(&self, name: &str) -> Option<String> {
        self.launch
            .env
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var(name).ok())
    }

    /// Where Claude compacts for the current model (v1 resolveAutoCompactWindow, per turn).
    pub(super) fn auto_compact_window(&self) -> Option<u64> {
        let (model, launch_settings) = {
            let state = self.state.lock().ok()?;
            (
                state.model.api_model_id.clone(),
                state.launch_settings.clone(),
            )
        };
        let config_dir = crate::launch::parse::resolve_claude_config_dir(
            &self.launch.env,
            (!self.cwd.is_empty()).then_some(std::path::Path::new(&self.cwd)),
        )?;
        let files = usage::settings_files(&self.cwd, &config_dir);
        usage::resolve_auto_compact_window(&model, &launch_settings, &files, &|name| {
            self.launch_env(name)
        })
    }

    pub(super) fn redact_secrets(&self, text: &str) -> String {
        util::redact_secrets_with_extra(text, &self.mcp_token, &self.extra_secret_needles)
    }

    /// Scrubs session secrets and shared credential rules over every string and object key of a
    /// JSON value (including credential-named JSON keys).
    pub(super) fn redact_value(&self, mut value: Value) -> Value {
        self.tool_redaction.scrub_output_value(&mut value);
        value
    }

    /// Redacts a control-channel JSON response while preserving numeric/boolean metrics whose
    /// keys happen to contain `"token"` (e.g. `rawMaxTokens`, `totalTokens` in `get_context_usage`),
    /// while scrubbing secret-named strings/objects/arrays (`credentials`, `authToken`, `token`,
    /// `apiKey`, etc.), secret-bearing map keys (kept apart via `insert_apart`), and every nested
    /// string value through both session secrets and shared redaction rules.
    pub(super) fn redact_control_response(&self, value: Value) -> Value {
        match value {
            Value::String(text) => {
                let scrubbed = self.tool_redaction.scrub_output_text(&text);
                Value::String(self.redact_secrets(&scrubbed))
            }
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.redact_control_response(item))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut out = Map::with_capacity(map.len());
                for (key, val) in map {
                    let next = if goat2_secret_redaction::is_secret_name(&key)
                        && !val.is_null()
                        && !val.is_number()
                        && !val.is_boolean()
                    {
                        Value::from(goat2_secret_redaction::replacement())
                    } else {
                        self.redact_control_response(val)
                    };
                    let clean_key =
                        self.redact_secrets(&self.tool_redaction.scrub_output_text(&key));
                    goat2_secret_redaction::insert_apart(&mut out, clean_key, next);
                }
                Value::Object(out)
            }
            scalar => scalar,
        }
    }

    /// Latest future `resets_at` among exhausted windows cached for this instance.
    pub(super) fn cached_usage_limit_reset_at(&self) -> Option<String> {
        let now_ms = util::now_ms();
        let cache = self.usage_cache.lock().ok()?;
        let entry = cache.get(&self.provider_instance_id)?;
        entry
            .windows
            .iter()
            .filter(|w| w.exhausted.unwrap_or(w.used_percent >= 100.0))
            .filter_map(|w| {
                let at = w.resets_at.as_deref()?;
                let ms = util::parse_rfc3339_ms(at)?;
                (ms > now_ms).then_some((ms, at))
            })
            .max_by_key(|(ms, _)| *ms)
            .map(|(_, at)| at.to_owned())
    }

    /// Every reason that leaves the driver is redacted: Claude's errors can echo request headers.
    pub(super) fn emit(&self, mut event: EngineEvent) {
        let redact = |text: &mut String| *text = self.redact_secrets(text);
        match &mut event {
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { reason },
                ..
            }
            | EngineEvent::Exited { reason }
            | EngineEvent::SteerUpdated {
                status: SteerStatus::Cancelled { reason },
                ..
            } => redact(reason),
            EngineEvent::AuthRequired { message, .. }
            | EngineEvent::UsageLimited { message, .. } => redact(message),
            EngineEvent::ProviderRetry { failure, .. } => {
                redact(&mut failure.message);
                if let Some(code) = failure.code.as_mut() {
                    redact(code);
                }
            }
            _ => {}
        }
        let _ = self.events.send(event);
    }

    pub(super) fn write(&self, frame: &Value) -> bool {
        match self.input() {
            Some(tx) => tx.send(Outgoing::new(frame, None, None)).is_ok(),
            None => false,
        }
    }

    /// Write a frame and wait until it is on Claude's stdin (or the write failed).
    pub(super) async fn deliver(&self, frame: &Value) -> Delivery {
        self.deliver_gated(frame, None).await
    }

    /// The input of the process that runs now.
    pub(super) fn input(&self) -> Option<mpsc::UnboundedSender<Outgoing>> {
        self.writer.lock().map(|w| w.clone()).ok().flatten()
    }

    /// [Self::deliver]; with a gate (P0-01.8) the writer writes the frame only under a permit of
    /// it, and a refusal writes nothing ([Delivery::Refused]).
    pub(super) async fn deliver_gated(
        &self,
        frame: &Value,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Delivery {
        Self::deliver_to(self.input(), frame, gate).await
    }

    /// [Self::deliver_gated] to the process that `input` belongs to, even when another one runs by now.
    pub(super) async fn deliver_to(
        input: Option<mpsc::UnboundedSender<Outgoing>>,
        frame: &Value,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Delivery {
        let Some(tx) = input else {
            return Delivery::NotRunning;
        };
        let (ack, written) = oneshot::channel();
        let queued = tx.send(Outgoing::new(frame, Some(ack), gate)).is_ok();
        // Only the session holds the writer from here: a stop or a reopen that takes it ends the
        // writer task even while this line waits for its permit (it is then never written and
        // answers Closed), instead of keeping the old CLI's input open until the permit comes.
        drop(tx);
        if !queued {
            return Delivery::NotRunning;
        }
        match written.await {
            Ok(Ok(())) => Delivery::Written,
            Ok(Err(WriteError::Refused)) => Delivery::Refused,
            Ok(Err(WriteError::Closed)) => Delivery::NotRunning,
            Ok(Err(WriteError::Failed(error))) => Delivery::Failed(error),
            Err(_) => Delivery::Failed("Claude's input closed before the write".into()),
        }
    }

    pub(super) fn request_id(&self) -> String {
        let n = self.next_request.fetch_add(1, Ordering::Relaxed) + 1;
        let tag = &util::uuid()[..8];
        format!("req_{n}_{tag}")
    }

    /// Send a control request and wait for its answer (R9-R11). A request that timed out or whose
    /// caller stopped waiting is withdrawn with `control_cancel_request` (R13).
    pub(super) async fn control(&self, request: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.request_id();
        self.control_with_id(id, request, timeout).await
    }

    pub(super) async fn control_with_id(
        &self,
        id: String,
        request: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.control_on(id, request, timeout, None).await
    }

    /// [Self::control] whose request carries GOAT memory (P0-01.8): with a gate it is written only
    /// under a permit, and a refusal (nothing written) is [SEND_REFUSED_MEMORY_WITHDRAWN].
    pub(super) async fn control_gated(
        &self,
        request: Value,
        timeout: Duration,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, String> {
        let id = self.request_id();
        self.control_on(id, request, timeout, gate).await
    }

    pub(super) async fn control_on(
        &self,
        id: String,
        request: Value,
        timeout: Duration,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, String> {
        let subtype = request
            .get("subtype")
            .and_then(Value::as_str)
            .unwrap_or("control")
            .to_string();
        let (tx, rx) = oneshot::channel();
        if let Ok(mut controls) = self.controls.lock() {
            controls.insert(id.clone(), tx);
        }
        let mut withdrawn = WithdrawnControl {
            inner: self,
            id: &id,
            sent: false,
        };
        let frame = protocol::control_request(&id, request);
        let sent = match gate {
            None if self.write(&frame) => Ok(()),
            None => Err("Claude is not running".to_string()),
            // The deadline below starts once the request is written: a gate wait is bounded by
            // the host (the memory pause bound).
            Some(gate) => match self.deliver_gated(&frame, Some(gate)).await {
                Delivery::Written => Ok(()),
                Delivery::Refused => Err(SEND_REFUSED_MEMORY_WITHDRAWN.to_string()),
                Delivery::NotRunning => Err("Claude is not running".to_string()),
                Delivery::Failed(reason) => Err(reason),
            },
        };
        sent?;
        withdrawn.sent = true;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result.map_err(|error| self.redact_secrets(&error)),
            Ok(Err(_)) => Err("Claude exited before answering".to_string()),
            Err(_) => Err(format!("Control request timeout: {subtype}")),
        }
    }
}
