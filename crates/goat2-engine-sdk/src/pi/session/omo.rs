//! What only an OmO session does: its launch flags, the protocol handshake, the engine's own
//! permission preset, and fast mode.
use super::*;

/// What GOAT can present or uses. secret_input_v1 and grant_select are left out: GOAT has no
/// route for a secret and no card for a permanent grant.
const CLIENT_CAPABILITIES: [&str; 5] = [
    "extension_events",
    "question",
    "custom_unsupported",
    "background_set",
    "interactive_user",
];
/// GOAT renders no engine component; the field is required.
const CLIENT_WIDTH: u32 = 120;

/// Launch arguments that keep the engine's computer tools unloaded, with one merged
/// --exclude-tools (the engine keeps the last one it is given).
pub(super) fn launch_args(args: Vec<String>) -> Vec<String> {
    let (mut args, excluded) = crate::pi::mhc::merge_exclude_tools(args, None);
    args.extend([
        "--omo-senpi-computer-use-disabled".into(),
        "--exclude-tools".into(),
        excluded,
    ]);
    args
}

/// The engine preset that enforces a GOAT mode. A mode this build does not know asks.
pub(super) fn permission_preset(mode: &RuntimeMode, plan: bool) -> &'static str {
    if plan {
        return "read-only";
    }
    match mode {
        RuntimeMode::FullAccess => "full-access",
        RuntimeMode::AutoAcceptEdits => "accept-edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => "ask",
    }
}

/// None when the engine refused the command, as one that does not know it does.
fn unless_refused(result: Result<Value, CallError>) -> Result<Option<Value>, CallError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(CallError::Remote(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// A refusal of the `scope` parameter itself, as an unknown one.
fn scope_unknown(message: &str) -> bool {
    let message = message.to_lowercase();
    let unknown = ["unknown", "unrecognized", "unexpected"];
    message.contains("scope") && unknown.iter().any(|word| message.contains(word))
}

/// What an engine lists when set_model can leave the person's default model alone.
pub(in crate::pi) const MODEL_SCOPE: &str = "session_model_scope";

/// Without [MODEL_SCOPE] the engine ignores the scope and changes the default, so GOAT asks for
/// nothing.
pub(in crate::pi) fn model_scope_missing(name: &str) -> EngineError {
    EngineError::Unsupported(format!(
        "this {name} version can only switch models by changing your default model; update {name}"
    ))
}

/// The capabilities the engine reports; none when it is too old to be asked.
pub(in crate::pi) async fn capabilities(client: &Client) -> Result<HashSet<String>, CallError> {
    let info = unless_refused(client.call(json!({"type":"get_protocol_info"})).await)?;
    Ok(info
        .as_ref()
        .and_then(|info| info.get("capabilities")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect())
}

/// Introduce GOAT to the engine and put the session on its mode's preset. Returns the
/// capabilities the engine reports; an engine too old for a step skips it, and GOAT's extension
/// gates the session alone.
pub(super) async fn handshake(
    client: &Client,
    mode: &RuntimeMode,
    plan: bool,
) -> Result<HashSet<String>, CallError> {
    let capabilities = capabilities(client).await?;
    unless_refused(
        client
            .call(json!({
                "type": "set_client_info",
                "width": CLIENT_WIDTH,
                "capabilities": CLIENT_CAPABILITIES,
            }))
            .await,
    )?;
    if capabilities.contains("set_permission_preset_v1") {
        let set = |preset: &'static str| {
            client.call(json!({"type":"set_permission_preset","permissionPreset":preset}))
        };
        let preset = permission_preset(mode, plan);
        if unless_refused(set(preset).await)?.is_none() && matches!(preset, "accept-edits" | "auto")
        {
            unless_refused(set("ask").await)?;
        }
    }
    Ok(capabilities)
}

/// What an engine lists when it can tell the limits of its subscription accounts.
const LIMITS: &str = "subscription_limits";

/// Read the limits known before the session, which are not reported again until they change.
pub(super) fn read_limits(
    capabilities: &HashSet<String>,
    shared: Arc<StateLock>,
    client: Arc<Client>,
    events: mpsc::UnboundedSender<EngineEvent>,
) {
    if !capabilities.contains(LIMITS) {
        return;
    }
    tokio::spawn(async move {
        let request = json!({"type":"get_subscription_limits"});
        let Ok(answer) = client.call(request).await else {
            return;
        };
        let mut state = shared.lock().await;
        if state.exited {
            return;
        }
        for account in answer["accounts"].as_array().into_iter().flatten() {
            if let Some(event) = state.translator.omo_limits(account) {
                let _ = events.send(event);
            }
        }
    });
}

/// The service tier a session runs with, and what carries it.
#[derive(Default)]
pub(super) struct AppliedTier {
    tier: Option<String>,
    fast_mode: bool,
    command: bool,
}

impl PiSession {
    /// Cancel one task of the engine. A task graph has no such request: it starts the next tasks
    /// itself, so only its single tasks can be stopped.
    pub(super) async fn cancel_task(&self, id: &str) -> Result<(), EngineError> {
        let not_running = || EngineError::Unavailable(self.says("task is not running"));
        match self.shared.lock().await.translator.running_omo_work(id) {
            Some(true) => {}
            Some(false) => {
                return Err(EngineError::Unsupported(
                    self.says("stops a task graph only task by task"),
                ));
            }
            None => return Err(not_running()),
        }
        let request = json!({
            "type": "extension_request",
            "name": "omo.task.cancel",
            "data": {"task_id": id, "reason": "Stopped by the user"},
        });
        match self.client.call(request).await {
            // cancel_pending: the task's own process is out of reach; it ends before it does more.
            Ok(answer) => match answer["kind"].as_str() {
                Some("cancelled" | "cancel_pending" | "released") => Ok(()),
                Some("noop" | "not_found") => Err(not_running()),
                _ => Err(EngineError::Transport(self.says("did not stop the task"))),
            },
            Err(CallError::Remote(_)) => Err(EngineError::Unsupported(
                self.says("cannot stop one task in this version"),
            )),
            Err(error) => Err(self.err(error)),
        }
    }
    /// Unscoped, OmO also remembers the level for the model. A host too old to know the scope is
    /// asked once more without it. A model switch has no such second try: unscoped it changes the
    /// person's default model ([MODEL_SCOPE]).
    pub(super) async fn set_thinking_level(&self, level: &str) -> Result<(), EngineError> {
        let mut request = json!({"type":"set_thinking_level","level":level});
        let plain = request.clone();
        if self.profile == PiProfile::Omo {
            request["scope"] = json!("turn");
        }
        let answer = match self.client.call(request).await {
            Err(CallError::Remote(error))
                if self.profile == PiProfile::Omo && scope_unknown(&error.message) =>
            {
                self.client.call(plain).await
            }
            answer => answer,
        };
        answer.map(|_| ()).map_err(|error| self.err(error))
    }
    /// Fast mode carries the priority tier on models that have it; GOAT's extension command
    /// carries every other tier and the models fast mode refuses. The engine remembers fast mode
    /// per model, so an explicit tier is applied again after a model change. mhc loads no GOAT
    /// extension, so the command would reach its model as a prompt: a tier is left out there.
    pub(super) async fn apply_service_tier(
        &self,
        tier: Option<String>,
        model_changed: bool,
    ) -> Result<(), EngineError> {
        if self.profile == PiProfile::Mhc {
            return Ok(());
        }
        let omo = self.profile == PiProfile::Omo;
        let mut applied = self.service_tier.lock().await;
        if tier == applied.tier && !(omo && model_changed && tier.is_some()) {
            return Ok(());
        }
        let fast = matches!(tier.as_deref(), Some("priority" | "fast"));
        let mut fast_mode = false;
        let switched_off = tier.is_none() && applied.fast_mode && !model_changed;
        if omo && (tier.is_some() || switched_off) {
            match self
                .client
                .call(json!({"type":"set_fast_mode","enabled":fast}))
                .await
            {
                Ok(_) => fast_mode = fast,
                // The model has no fast mode, unless it was just running with it.
                Err(CallError::Remote(_)) if fast || !applied.fast_mode || model_changed => {}
                Err(error) => return Err(self.err(error)),
            }
        }
        let command = tier.as_deref().filter(|_| !fast_mode);
        if command.is_some() || applied.command {
            let message = format!("/goat-service-tier {}", command.unwrap_or(""));
            let response = self
                .client
                .call(json!({"type":"prompt","message":message.trim_end()}))
                .await
                .map_err(|error| self.err(error))?;
            if response
                .get("disposition")
                .and_then(Value::as_str)
                .is_some_and(|v| v != "handled")
            {
                return Err(EngineError::Transport(format!(
                    "{} extension did not apply the service tier",
                    self.profile.name()
                )));
            }
        }
        *applied = AppliedTier {
            command: command.is_some(),
            fast_mode,
            tier,
        };
        Ok(())
    }
}
