//! Per-session Grok ACP state: isolated model context limits, `_x.ai/interject` steering,
//! `HookDenied` cancellation classification, and spawning-session-scoped subagent call tracking.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use serde_json::{Value, json};

use super::grok_model::GROK_DEFAULT_MODEL_SLUG;
use super::grok_tools::non_empty;
use crate::wire::{InitializeInfo, SessionSetup, find_model_config_option};

/// xAI mid-turn steering RPC method.
pub const INTERJECT_METHOD: &str = "_x.ai/interject";

/// Metadata keys stamped on normalized `tool_call` / `tool_call_update` payloads so nested child
/// spawn calls are keyed by their spawning session ID and can never collide with parent links.
pub(crate) const SPAWNING_SESSION_META_KEY: &str = "x.ai/spawningSessionId";
pub(crate) const NESTED_SUBAGENT_META_KEY: &str = "x.ai/nestedSubagentSession";

/// Context-window limits scoped strictly to a single Grok ACP session (never mutating any shared
/// connection catalog).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionContextLimits {
    pub current_model_id: Option<String>,
    pub by_model: HashMap<String, u64>,
    pub default_limit: Option<u64>,
}

fn safe_context_tokens(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|n| (1..=goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER).contains(n))
}

fn context_limit_from_meta(meta: Option<&Value>) -> Option<u64> {
    let obj = meta.and_then(Value::as_object)?;
    [
        "totalContextTokens",
        "contextWindowTokens",
        "contextWindow",
        "context_window_tokens",
        "maxContextTokens",
        "max_context_tokens",
        "contextLimit",
    ]
    .into_iter()
    .find_map(|key| obj.get(key).and_then(safe_context_tokens))
}

fn normalize_model_key(model_id: &str) -> Option<String> {
    let trimmed = model_id.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_ascii_lowercase())
}

fn collect_config_option_limits(
    options: &[Value],
    limits: &mut SessionContextLimits,
    overwrite_current: bool,
) {
    let Some(model_opt) = find_model_config_option(options) else {
        return;
    };
    if let Some(limit) = context_limit_from_meta(model_opt.get("_meta")) {
        limits.default_limit = Some(limit);
    }
    let Some(entries) = model_opt.get("options").and_then(Value::as_array) else {
        if (overwrite_current || limits.current_model_id.is_none())
            && let Some(current) = non_empty(model_opt.get("currentValue"))
        {
            limits.current_model_id = Some(current);
        }
        return;
    };
    let mut inspect_choice = |choice: &Value| {
        if let Some(id) = non_empty(choice.get("value")).and_then(|v| normalize_model_key(&v))
            && let Some(tokens) = context_limit_from_meta(choice.get("_meta"))
        {
            limits.by_model.insert(id, tokens);
        }
    };
    for entry in entries {
        if let Some(group) = entry.get("options").and_then(Value::as_array) {
            for choice in group {
                inspect_choice(choice);
            }
        } else {
            inspect_choice(entry);
        }
    }
    if let Some(current) = non_empty(model_opt.get("currentValue")) {
        let current_has_limit =
            normalize_model_key(&current).is_some_and(|key| limits.by_model.contains_key(&key));
        if overwrite_current || limits.current_model_id.is_none() || current_has_limit {
            limits.current_model_id = Some(current);
        }
    }
}

impl SessionContextLimits {
    /// Build a strictly per-session limit table from the session's own setup response (and
    /// read-only fallback to `init._meta.modelState` when the session response omitted `models`).
    pub fn from_setup(setup: &SessionSetup, init: &InitializeInfo) -> Self {
        let mut limits = Self::default();
        if let Some(models) = &setup.models {
            let current = models.current_model_id.trim();
            if !current.is_empty() {
                limits.current_model_id = Some(current.to_owned());
            }
            for (model_id, _name, meta) in &models.available {
                if let Some(key) = normalize_model_key(model_id)
                    && let Some(tokens) = context_limit_from_meta(meta.as_ref())
                {
                    limits.by_model.insert(key, tokens);
                }
            }
        }
        collect_config_option_limits(
            &setup.config_options,
            &mut limits,
            init.protocol_version >= 2,
        );
        if let Some(tokens) = context_limit_from_meta(setup.raw.get("_meta")) {
            limits.default_limit = Some(tokens);
        }
        // Read-only fallback when `session/resume` or `session/load` omits `models`.
        if limits.by_model.is_empty()
            && let Some(model_state) = init.raw.pointer("/_meta/modelState")
        {
            if limits.current_model_id.is_none() {
                limits.current_model_id = non_empty(model_state.get("currentModelId"));
            }
            for entry in model_state
                .get("availableModels")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(key) =
                    non_empty(entry.get("modelId")).and_then(|v| normalize_model_key(&v))
                    && let Some(tokens) = context_limit_from_meta(entry.get("_meta"))
                {
                    limits.by_model.insert(key, tokens);
                }
            }
        }
        limits
    }

    /// Resolve the context window limit for `requested_model` (or this session's current model).
    pub fn limit_for(&self, requested_model: Option<&str>) -> Option<u64> {
        let requested = requested_model
            .map(str::trim)
            .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case(GROK_DEFAULT_MODEL_SLUG));
        if let Some(key) = requested.and_then(normalize_model_key) {
            if let Some(&tokens) = self.by_model.get(&key) {
                return Some(tokens);
            }
            let same_as_current = self
                .current_model_id
                .as_deref()
                .and_then(normalize_model_key)
                .as_deref()
                == Some(key.as_str());
            return same_as_current.then_some(self.default_limit).flatten();
        }
        self.current_model_id
            .as_deref()
            .and_then(normalize_model_key)
            .and_then(|key| self.by_model.get(&key).copied())
            .or(self.default_limit)
    }
}

#[derive(Debug, Default)]
struct SessionTables {
    context_limits: HashMap<String, SessionContextLimits>,
    root_sessions: HashSet<String>,
    interject_unsupported: HashSet<String>,
    /// Keyed strictly by `(spawning_session_id, tool_call_id)` -> `Option<child_session_id>`.
    spawn_calls: HashMap<(String, String), Option<String>>,
    /// Nested child tool calls whose initial `_meta` was already stamped with spawning session id,
    /// so later `_meta`-less `tool_call_update` frames do not overwrite earlier `_meta` keys.
    stamped_child_tools: HashSet<(String, String)>,
}

impl SessionTables {
    fn drop_session_tree(&mut self, session_id: &str) {
        self.root_sessions.remove(session_id);
        self.context_limits.remove(session_id);
        self.interject_unsupported.remove(session_id);
        // Transitively drop spawn records owned by this session and any children it spawned.
        let mut to_remove: HashSet<String> = HashSet::from([session_id.to_owned()]);
        loop {
            let before = to_remove.len();
            for ((owner, _), child) in &self.spawn_calls {
                if to_remove.contains(owner)
                    && let Some(child_id) = child
                {
                    to_remove.insert(child_id.clone());
                }
            }
            if to_remove.len() == before {
                break;
            }
        }
        self.spawn_calls
            .retain(|(owner, _), _| !to_remove.contains(owner));
        self.stamped_child_tools
            .retain(|(owner, _)| !to_remove.contains(owner));
    }
}

/// Shared per-flavor state container strictly keyed by `session_id` so concurrent Grok sessions
/// never leak model context limits, interject support flags, or subagent spawn call links across
/// sessions.
#[derive(Debug, Default)]
pub struct GrokSessionState {
    tables: Mutex<SessionTables>,
}

impl GrokSessionState {
    fn lock_tables(&self) -> std::sync::MutexGuard<'_, SessionTables> {
        self.tables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn open_session(&self, setup: &SessionSetup, init: &InitializeInfo) {
        let session_id = setup.session_id.trim();
        if session_id.is_empty() {
            return;
        }
        let limits = SessionContextLimits::from_setup(setup, init);
        let mut tables = self.lock_tables();
        tables.drop_session_tree(session_id);
        tables.root_sessions.insert(session_id.to_owned());
        tables.context_limits.insert(session_id.to_owned(), limits);
    }

    pub(crate) fn release_session(&self, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        self.lock_tables().drop_session_tree(session_id);
    }

    pub(crate) fn context_limit(&self, session_id: &str, model_id: Option<&str>) -> Option<u64> {
        self.lock_tables()
            .context_limits
            .get(session_id)
            .and_then(|limits| limits.limit_for(model_id))
    }

    pub(crate) fn update_session_config_options(&self, session_id: &str, options: &[Value]) {
        if session_id.is_empty() {
            return;
        }
        let mut tables = self.lock_tables();
        if let Some(limits) = tables.context_limits.get_mut(session_id) {
            collect_config_option_limits(options, limits, true);
        }
    }

    pub(crate) fn is_child_session(&self, session_id: &str) -> bool {
        let tables = self.lock_tables();
        !tables.root_sessions.is_empty() && !tables.root_sessions.contains(session_id)
    }

    pub(crate) fn record_spawn_call(
        &self,
        spawning_session_id: &str,
        tool_call_id: &str,
        child_session_id: Option<String>,
    ) {
        if spawning_session_id.is_empty() || tool_call_id.is_empty() {
            return;
        }
        let mut tables = self.lock_tables();
        let entry = tables
            .spawn_calls
            .entry((spawning_session_id.to_owned(), tool_call_id.to_owned()))
            .or_insert(None);
        if child_session_id.is_some() {
            *entry = child_session_id;
        }
    }

    pub(crate) fn has_spawn_call(&self, spawning_session_id: &str, tool_call_id: &str) -> bool {
        self.lock_tables()
            .spawn_calls
            .contains_key(&(spawning_session_id.to_owned(), tool_call_id.to_owned()))
    }

    #[cfg(test)]
    pub(crate) fn spawn_call_child(
        &self,
        spawning_session_id: &str,
        tool_call_id: &str,
    ) -> Option<Option<String>> {
        self.lock_tables()
            .spawn_calls
            .get(&(spawning_session_id.to_owned(), tool_call_id.to_owned()))
            .cloned()
    }

    pub(crate) fn mark_interject_unsupported(&self, session_id: &str) {
        if !session_id.is_empty() {
            self.lock_tables()
                .interject_unsupported
                .insert(session_id.to_owned());
        }
    }

    pub(crate) fn is_interject_unsupported(&self, session_id: &str) -> bool {
        self.lock_tables()
            .interject_unsupported
            .contains(session_id)
    }

    /// Returns `true` if this child `(session_id, tool_call_id)` has not been stamped yet and
    /// marks it as stamped.
    pub(crate) fn mark_child_tool_stamped(&self, session_id: &str, tool_call_id: &str) -> bool {
        self.lock_tables()
            .stamped_child_tools
            .insert((session_id.to_owned(), tool_call_id.to_owned()))
    }
}

/// Whether `init` permits mid-turn steering through `_x.ai/interject`.
///
/// Explicit `false` disables it; otherwise Grok ACP supports `_x.ai/interject` (and older CLIs
/// returning `-32601 Method not found` are cached as unsupported per-session so steering falls
/// back cleanly to interrupt-and-restart).
pub fn supports_interject(init: &InitializeInfo) -> bool {
    let explicitly_disabled = |obj: &serde_json::Map<String, Value>| {
        ["x.ai/interject", "_x.ai/interject", "interject"]
            .iter()
            .any(|key| obj.get(*key) == Some(&Value::Bool(false)))
            || obj
                .get("x.ai/capabilities")
                .and_then(Value::as_object)
                .is_some_and(|caps| caps.get("interject") == Some(&Value::Bool(false)))
    };
    if init
        .capabilities_meta
        .as_ref()
        .and_then(Value::as_object)
        .is_some_and(explicitly_disabled)
    {
        return false;
    }
    if init
        .raw
        .get("_meta")
        .and_then(Value::as_object)
        .is_some_and(explicitly_disabled)
    {
        return false;
    }
    true
}

/// Build the JSON-RPC parameters for `_x.ai/interject`.
pub fn build_interject_params(session_id: &str, prompt_id: &str, blocks: &[Value]) -> Value {
    json!({
        "sessionId": session_id,
        "prompt": blocks,
        "_meta": {
            "promptId": prompt_id,
            "requestId": prompt_id,
        }
    })
}

/// Return a refusal reason if the `_x.ai/interject` response explicitly rejected the steer.
pub fn interject_rejection_reason(response: &Value) -> Option<String> {
    let obj = response.as_object()?;
    let rejected_bool = obj.get("accepted") == Some(&Value::Bool(false));
    let rejected_status = obj
        .get("status")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .is_some_and(|s| {
            matches!(
                s.as_str(),
                "rejected" | "declined" | "ignored" | "failed" | "error"
            )
        });
    if !rejected_bool && !rejected_status {
        return None;
    }
    Some(
        non_empty(obj.get("reason"))
            .or_else(|| non_empty(obj.get("message")))
            .or_else(|| non_empty(obj.get("error")))
            .unwrap_or_else(|| "Grok declined the mid-turn interjection.".into()),
    )
}

fn canonical_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn is_hook_denied_token(raw: &str) -> bool {
    matches!(
        canonical_token(raw).as_str(),
        "hookdenied" | "inferencehookdenied" | "hookblocked"
    )
}

fn value_signals_hook_denied(value: &Value) -> bool {
    match value {
        Value::String(s) => is_hook_denied_token(s),
        Value::Object(map) => {
            map.iter().any(|(k, v)| {
                is_hook_denied_token(k)
                    && match v {
                        Value::Bool(b) => *b,
                        Value::Null => false,
                        _ => true,
                    }
            }) || [
                "type",
                "kind",
                "code",
                "reason",
                "stopReason",
                "stop_reason",
            ]
            .iter()
            .any(|key| {
                map.get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(is_hook_denied_token)
            })
        }
        _ => false,
    }
}

fn object_signals_hook_denied(obj: &serde_json::Map<String, Value>) -> bool {
    if ["hookDenied", "hook_denied", "x.ai/hookDenied"]
        .iter()
        .any(|key| obj.get(*key) == Some(&Value::Bool(true)))
    {
        return true;
    }
    for key in [
        "stopReason",
        "stop_reason",
        "cancelReason",
        "cancel_reason",
        "reason",
        "code",
        "errorCode",
        "error_code",
        "kind",
        "type",
        "error",
    ] {
        if let Some(val) = obj.get(key)
            && value_signals_hook_denied(val)
        {
            return true;
        }
    }
    for key in ["agentResult", "agent_result"] {
        if let Some(val) = obj.get(key).filter(|v| v.is_object())
            && value_signals_hook_denied(val)
        {
            return true;
        }
    }
    false
}

fn is_generic_stop_token(raw: &str) -> bool {
    matches!(
        canonical_token(raw).as_str(),
        "cancelled" | "canceled" | "endturn" | "error" | "stopped"
    )
}

fn detail_from_value(value: Option<&Value>, allow_bare_string: bool) -> Option<String> {
    let value = value?;
    match value {
        Value::String(_) if allow_bare_string => {
            non_empty(Some(value)).filter(|s| !is_hook_denied_token(s) && !is_generic_stop_token(s))
        }
        Value::Object(map) => {
            for key in [
                "message",
                "reason",
                "detail",
                "details",
                "additionalContext",
                "additional_context",
                "hookMessage",
                "hook_message",
                "text",
            ] {
                if let Some(text) = non_empty(map.get(key))
                    .filter(|s| !is_hook_denied_token(s) && !is_generic_stop_token(s))
                {
                    return Some(text);
                }
            }
            for (k, v) in map {
                if is_hook_denied_token(k)
                    && let Some(text) = detail_from_value(Some(v), true)
                {
                    return Some(text);
                }
            }
            None
        }
        _ => None,
    }
}

fn extract_hook_denied_detail(scopes: &[&serde_json::Map<String, Value>]) -> Option<String> {
    for scope in scopes {
        for (key, allow_bare_string) in [
            ("agentResult", true),
            ("agent_result", true),
            ("hookMessage", true),
            ("hook_message", true),
            ("additionalContext", true),
            ("additional_context", true),
            ("message", true),
            ("reason", true),
            ("detail", true),
            ("details", true),
            ("error", true),
            ("cancelReason", false),
            ("cancel_reason", false),
            ("stopReason", false),
            ("stop_reason", false),
        ] {
            if let Some(text) = detail_from_value(scope.get(key), allow_bare_string) {
                return Some(text);
            }
        }
    }
    None
}

/// Detect a `HookDenied` cancellation in a Grok prompt response or completion notification and
/// return the turn-failure message (never allowing silent success or plain cancellation).
pub fn hook_denied_failure(payload: &Value) -> Option<String> {
    let root = payload.as_object()?;
    let mut scopes = vec![root];
    if let Some(update) = root.get("update").and_then(Value::as_object) {
        scopes.push(update);
        if let Some(meta) = update.get("_meta").and_then(Value::as_object) {
            scopes.push(meta);
        }
    }
    if let Some(meta) = root.get("_meta").and_then(Value::as_object) {
        scopes.push(meta);
    }
    // An explicit non-cancellation normal stopReason (e.g. `end_turn`) must not be reclassified
    // as `HookDenied` by stray nested metadata.
    let explicit_normal_stop = scopes.iter().any(|scope| {
        ["stopReason", "stop_reason"].iter().any(|key| {
            scope.get(*key).and_then(Value::as_str).is_some_and(|s| {
                matches!(
                    canonical_token(s).as_str(),
                    "endturn" | "maxtokens" | "maxturnrequests" | "refusal"
                )
            })
        })
    });
    if explicit_normal_stop || !scopes.iter().any(|s| object_signals_hook_denied(s)) {
        return None;
    }
    Some(
        extract_hook_denied_detail(&scopes)
            .unwrap_or_else(|| "Turn blocked by hook (HookDenied).".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::grok::{Grok, grok_spawn_args};
    use crate::flavor::{AcpFlavor, FlavorEvent};
    use crate::items::ToolState;
    use crate::wire::ModelState;
    use goat2_contracts::RuntimeMode;

    #[test]
    fn hook_denied_cancellations_fail_turns_and_never_succeed_silently() {
        let g = Grok::default();
        assert_eq!(
            g.ext_notification(
                "_x.ai/session/prompt_complete",
                &json!({"sessionId": "s", "promptId": "p1", "stopReason": "HookDenied", "agentResult": "Policy hook rejected tool call"}),
            ),
            vec![FlavorEvent::PromptFailed {
                session_id: "s".into(),
                prompt_id: Some("p1".into()),
                message: "Policy hook rejected tool call".into(),
            }]
        );
        let cancelled = g.ext_notification(
            "_x.ai/session/prompt_complete",
            &json!({"sessionId": "s", "promptId": "p2", "stopReason": "cancelled", "cancelReason": "HookDenied"}),
        );
        assert!(matches!(
            cancelled.as_slice(),
            [FlavorEvent::PromptFailed { prompt_id: Some(pid), message, .. }]
                if pid == "p2" && message.contains("HookDenied")
        ));
        assert_eq!(
            g.ext_notification(
                "_x.ai/session_notification",
                &json!({"sessionId": "s", "update": {"sessionUpdate": "turn_completed", "prompt_id": "p3", "stop_reason": "cancelled", "_meta": {"hookDenied": true, "reason": "Blocked by pre_tool_use hook"}}}),
            ),
            vec![FlavorEvent::PromptFailed {
                session_id: "s".into(),
                prompt_id: Some("p3".into()),
                message: "Blocked by pre_tool_use hook".into(),
            }]
        );
        assert_eq!(
            g.prompt_response_failure(
                &json!({"stopReason": {"HookDenied": {"reason": "pre_tool_use denied"}}})
            )
            .as_deref(),
            Some("pre_tool_use denied")
        );
        assert_eq!(
            g.prompt_response_failure(
                &json!({"stopReason": "end_turn", "agentResult": "HookDenied"})
            ),
            None
        );
        assert_eq!(
            g.prompt_response_failure(
                &json!({"stopReason": "cancelled", "agentResult": "HookDenied"})
            ),
            None
        );
        assert_eq!(
            g.prompt_response_failure(
                &json!({"stopReason": "cancelled", "agentResult": {"type": "HookDenied", "message": "blocked"}})
            )
            .as_deref(),
            Some("blocked")
        );
        assert_eq!(
            g.prompt_response_failure(
                &json!({"stopReason": "cancelled", "error": {"hookDenied": false}})
            ),
            None
        );
        assert_eq!(
            g.ext_notification(
                "_x.ai/session/prompt_complete",
                &json!({"sessionId": "s", "promptId": "p4", "stopReason": "cancelled"}),
            ),
            vec![FlavorEvent::PromptComplete {
                session_id: "s".into(),
                prompt_id: Some("p4".into()),
                stop_reason: "cancelled".into(),
            }]
        );
    }

    #[test]
    fn interject_capability_request_rejection_and_unsupported_caching() {
        let g = Grok::default();
        assert!(g.steers_with_interject("sess-1", &InitializeInfo::default()));
        let disabled = InitializeInfo::from_value(&json!({
            "protocolVersion": 1,
            "agentCapabilities": {"_meta": {"x.ai/interject": false}}
        }));
        assert!(!g.steers_with_interject("sess-1", &disabled));
        let (method, params) = g
            .interject_request("sess-1", "p1", &[json!({"type": "text", "text": "pivot"})])
            .expect("interject");
        assert_eq!(method, INTERJECT_METHOD);
        assert_eq!(params["sessionId"], "sess-1");
        assert_eq!(params["prompt"][0]["text"], "pivot");
        assert_eq!(g.interject_rejected(&json!({"accepted": true})), None);
        assert_eq!(
            g.interject_rejected(&json!({"accepted": false, "reason": "busy"}))
                .as_deref(),
            Some("busy")
        );
        g.interject_unsupported("sess-1");
        assert!(!g.steers_with_interject("sess-1", &InitializeInfo::default()));
        assert!(g.steers_with_interject("sess-2", &InitializeInfo::default()));
        assert!(g.interject_request("sess-1", "p", &[]).is_none());
        assert!(g.interject_request("sess-2", "p", &[]).is_some());
        g.release_runtime("sess-1");
        assert!(g.steers_with_interject("sess-1", &InitializeInfo::default()));
        assert!(g.interject_request("sess-1", "p", &[]).is_some());
    }

    #[test]
    fn session_context_limits_are_per_session_and_cleared_on_release() {
        let g = Grok::default();
        let init = InitializeInfo::default();
        let make_setup = |sid: &str, tokens: u64| SessionSetup {
            session_id: sid.into(),
            models: Some(ModelState {
                current_model_id: "grok-4.6".into(),
                available: vec![
                    (
                        "grok-4.6".into(),
                        "Grok 4.6".into(),
                        Some(json!({"totalContextTokens": tokens})),
                    ),
                    (
                        "grok-fast".into(),
                        "Grok Fast".into(),
                        Some(json!({"totalContextTokens": tokens * 2})),
                    ),
                ],
            }),
            ..Default::default()
        };
        g.session_started_for_instance_with_init(
            "grok",
            &make_setup("sess-a", 256_000),
            false,
            &init,
        );
        g.session_started_for_instance_with_init(
            "grok",
            &make_setup("sess-b", 500_000),
            false,
            &init,
        );
        assert_eq!(
            g.session_model_context_limit("sess-a", Some("grok-4.6")),
            Some(256_000)
        );
        assert_eq!(
            g.session_model_context_limit("sess-a", Some("grok-fast")),
            Some(512_000)
        );
        assert_eq!(
            g.session_model_context_limit("sess-b", Some("grok-4.6")),
            Some(500_000)
        );
        // `normalize_update` must NOT forge wire `size` on `usage_update` (otherwise a mid-session
        // model switch would be overridden by stale `state.context_size` at settlement).
        let norm_a = g.normalize_update(
            json!({"sessionId": "sess-a", "update": {"sessionUpdate": "usage_update", "used": 1000}}),
        );
        assert!(norm_a["update"].get("size").is_none());
        g.release_runtime("sess-a");
        assert_eq!(
            g.session_model_context_limit("sess-a", Some("grok-4.6")),
            None
        );
        assert_eq!(
            g.session_model_context_limit("sess-b", Some("grok-4.6")),
            Some(500_000)
        );
    }

    #[test]
    fn nested_subagent_spawn_failure_and_cli_args_stay_isolated_and_compatible() {
        let g = Grok::default();
        let init = InitializeInfo::default();
        g.session_started_for_instance_with_init(
            "grok",
            &SessionSetup {
                session_id: "root-session".into(),
                ..Default::default()
            },
            false,
            &init,
        );
        let child_id = "11111111-2222-3333-4444-555555555555";
        // Split-frame root spawn: Frame 1 (`tool_call`) has title, Frame 2 (`tool_call_update`)
        // carries only `rawOutput` with `subagent_id` (no `title`).
        let parent_start = g.normalize_update(json!({
            "sessionId": "root-session",
            "update": {"sessionUpdate": "tool_call", "toolCallId": "spawn-1", "title": "Task", "status": "pending",
                "rawInput": {"prompt": "outer"}}
        }));
        let parent_done = g.normalize_update(json!({
            "sessionId": "root-session",
            "update": {"sessionUpdate": "tool_call_update", "toolCallId": "spawn-1", "status": "completed",
                "rawOutput": {"text": format!("Subagent started in background.\nsubagent_id: {child_id}")}}
        }));
        let mut parent_tool = ToolState {
            tool_call_id: "spawn-1".into(),
            ..Default::default()
        };
        parent_tool.merge(&parent_start["update"]);
        parent_tool.merge(&parent_done["update"]);
        let parent_sub = g.extract_subagent(&parent_tool).unwrap();
        assert_eq!(parent_sub.native_task_id, "spawn-1");

        // Nested child spawn with a follow-up `_meta: null` update must stay stamped so its
        // failure gets a scoped `native_task_id` and can never touch the parent link.
        let nested_start = g.normalize_update(json!({
            "sessionId": child_id,
            "update": {"sessionUpdate": "tool_call", "toolCallId": "spawn-1", "title": "Task", "status": "pending",
                "rawInput": {"prompt": "nested"}}
        }));
        let nested_fail = g.normalize_update(json!({
            "sessionId": child_id,
            "update": {"sessionUpdate": "tool_call_update", "toolCallId": "spawn-1", "status": "failed",
                "_meta": null, "rawOutput": {"error": "denied"}}
        }));
        let mut nested_tool = ToolState {
            tool_call_id: "spawn-1".into(),
            ..Default::default()
        };
        nested_tool.merge(&nested_start["update"]);
        nested_tool.merge(&nested_fail["update"]);
        let nested_sub = g.extract_subagent(&nested_tool).unwrap();
        assert_ne!(nested_sub.native_task_id, parent_sub.native_task_id);
        assert!(nested_sub.native_task_id.contains(child_id));
        assert_eq!(
            g.sessions.spawn_call_child("root-session", "spawn-1"),
            Some(Some(child_id.into()))
        );
        assert_eq!(g.sessions.spawn_call_child(child_id, "spawn-1"), Some(None));
        g.release_runtime("root-session");
        assert_eq!(g.sessions.spawn_call_child("root-session", "spawn-1"), None);
        assert_eq!(g.sessions.spawn_call_child(child_id, "spawn-1"), None);

        // CLI spawn args keep AutoAcceptEdits on default (never --permission-mode acceptEdits on stdio).
        let auto_edits = grok_spawn_args(RuntimeMode::AutoAcceptEdits);
        assert_eq!(
            auto_edits,
            ["--permission-mode", "default", "agent", "stdio"]
        );
        assert!(!auto_edits.contains(&"acceptEdits"));
    }
}
