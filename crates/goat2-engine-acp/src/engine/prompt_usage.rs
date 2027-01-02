//! Per-turn ACP `session/prompt` response `usage` and `usage_update` normalization.

use goat2_contracts::{ThreadTokenUsageSnapshot, TokenUsageCost};
use serde_json::Value;

fn clamp_wire_u64(value: u64) -> u64 {
    value.min(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)
}

fn safe_token_u64(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return Some(clamp_wire_u64(n));
    }
    if let Some(n) = value.as_i64() {
        return u64::try_from(n).ok().map(clamp_wire_u64);
    }
    let f = value.as_f64()?;
    if !f.is_finite() || f < 0.0 {
        return None;
    }
    Some(clamp_wire_u64(f.round() as u64))
}

fn field_u64(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|key| safe_token_u64(obj.get(*key)))
}

fn empty_snapshot(used_tokens: u64) -> ThreadTokenUsageSnapshot {
    ThreadTokenUsageSnapshot {
        used_tokens,
        total_processed_tokens: None,
        max_tokens: None,
        input_tokens: None,
        cached_input_tokens: None,
        output_tokens: None,
        reasoning_output_tokens: None,
        last_used_tokens: None,
        last_input_tokens: None,
        last_cached_input_tokens: None,
        last_output_tokens: None,
        last_reasoning_output_tokens: None,
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        cache_miss_cause: None,
        compacts_automatically: None,
        cost: None,
    }
}

/// Parse an ACP `usage` payload (`inputTokens`, `outputTokens`, `cachedReadTokens`,
/// `cachedWriteTokens`, `thoughtTokens`, `totalTokens`) into a [`ThreadTokenUsageSnapshot`].
///
/// Accounts for provider differences:
/// - For Gemini/Antigravity (`driver` `"antigravity"` or `"gemini"`), `inputTokens` excludes
///   `cachedReadTokens` (and `cachedWriteTokens`) while `outputTokens` already includes
///   `thoughtTokens`.
/// - For other ACP agents, `totalTokens` disambiguates whether `inputTokens` already includes
///   `cachedReadTokens` or whether `outputTokens` excludes `thoughtTokens`.
pub(super) fn parse_acp_usage(value: &Value, driver: &str) -> Option<ThreadTokenUsageSnapshot> {
    let obj = value.as_object()?;
    let raw_input = field_u64(obj, &["inputTokens", "input_tokens"]);
    let raw_output = field_u64(obj, &["outputTokens", "output_tokens"]);
    let cached_read = field_u64(
        obj,
        if driver == "grok" {
            &[
                "cachedReadTokens",
                "cached_read_tokens",
                "cachedInputTokens",
                "cached_input_tokens",
            ]
        } else {
            &["cachedReadTokens", "cached_read_tokens"]
        },
    );
    let cached_write = field_u64(
        obj,
        &[
            "cachedWriteTokens",
            "cached_write_tokens",
            "cacheCreationTokens",
            "cache_creation_tokens",
        ],
    );
    let thought = field_u64(
        obj,
        &[
            "thoughtTokens",
            "thought_tokens",
            "reasoningTokens",
            "reasoning_tokens",
        ],
    );
    let raw_total = field_u64(obj, &["totalTokens", "total_tokens"]);

    if raw_input.is_none()
        && raw_output.is_none()
        && cached_read.is_none()
        && cached_write.is_none()
        && thought.is_none()
        && raw_total.is_none()
    {
        return None;
    }

    let in_raw = raw_input.unwrap_or(0);
    let cache_r = cached_read.unwrap_or(0);
    let cache_w = cached_write.unwrap_or(0);
    let out_raw = raw_output.unwrap_or(0);
    let think = thought.unwrap_or(0);

    let has_input = raw_input.is_some() || cached_read.is_some() || cached_write.is_some();
    let exclusive_in = clamp_wire_u64(in_raw.saturating_add(cache_r).saturating_add(cache_w));
    let inclusive_in = clamp_wire_u64(in_raw.max(cache_r));
    let is_gemini_accounting = matches!(driver, "antigravity" | "gemini");

    let (input_tokens, output_tokens, used_tokens) = if is_gemini_accounting {
        let input = has_input.then_some(exclusive_in);
        let output = raw_output.map(|o| clamp_wire_u64(o.max(think)));
        let computed = clamp_wire_u64(input.unwrap_or(0).saturating_add(out_raw.max(think)));
        let used = raw_total
            .filter(|v| *v > 0)
            .map(|t| clamp_wire_u64(t.max(computed)))
            .unwrap_or(computed);
        (input, output, used)
    } else if let Some(total) = raw_total.filter(|v| *v > 0) {
        let (input, output) = if in_raw >= cache_r
            && clamp_wire_u64(in_raw.saturating_add(out_raw)) == total
        {
            (has_input.then_some(inclusive_in), raw_output)
        } else if in_raw >= cache_r
            && cache_w > 0
            && clamp_wire_u64(in_raw.saturating_add(cache_w).saturating_add(out_raw)) == total
        {
            (
                has_input.then_some(clamp_wire_u64(in_raw.saturating_add(cache_w))),
                raw_output,
            )
        } else if in_raw >= cache_r
            && think > 0
            && clamp_wire_u64(in_raw.saturating_add(out_raw).saturating_add(think)) == total
        {
            (
                has_input.then_some(inclusive_in),
                Some(clamp_wire_u64(out_raw.saturating_add(think))),
            )
        } else if clamp_wire_u64(exclusive_in.saturating_add(out_raw)) == total {
            (has_input.then_some(exclusive_in), raw_output)
        } else if think > 0
            && clamp_wire_u64(exclusive_in.saturating_add(out_raw).saturating_add(think)) == total
        {
            (
                has_input.then_some(exclusive_in),
                Some(clamp_wire_u64(out_raw.saturating_add(think))),
            )
        } else {
            let chosen_in = if in_raw < cache_r
                || clamp_wire_u64(exclusive_in.saturating_add(out_raw)) <= total
            {
                exclusive_in
            } else {
                inclusive_in
            };
            let chosen_out = raw_output.map(|o| {
                if think > 0
                    && o < think
                    && clamp_wire_u64(chosen_in.saturating_add(o).saturating_add(think)) <= total
                {
                    clamp_wire_u64(o.saturating_add(think))
                } else {
                    o
                }
            });
            (has_input.then_some(chosen_in), chosen_out)
        };
        (input, output, total)
    } else {
        let chosen_in = if in_raw < cache_r || cache_w > 0 {
            exclusive_in
        } else {
            inclusive_in
        };
        let input = has_input.then_some(chosen_in);
        let used = clamp_wire_u64(input.unwrap_or(0).saturating_add(out_raw.max(think)));
        (input, raw_output, used)
    };

    if used_tokens == 0
        && input_tokens.unwrap_or(0) == 0
        && output_tokens.unwrap_or(0) == 0
        && cached_read.unwrap_or(0) == 0
        && thought.unwrap_or(0) == 0
    {
        return None;
    }

    let mut snapshot = empty_snapshot(used_tokens);
    snapshot.total_processed_tokens = Some(used_tokens);
    snapshot.input_tokens = input_tokens;
    snapshot.cached_input_tokens = cached_read;
    snapshot.output_tokens = output_tokens;
    snapshot.reasoning_output_tokens = thought;
    snapshot.last_used_tokens = Some(used_tokens);
    snapshot.last_input_tokens = input_tokens;
    snapshot.last_cached_input_tokens = cached_read;
    snapshot.last_output_tokens = output_tokens;
    snapshot.last_reasoning_output_tokens = thought;
    Some(snapshot)
}

/// Merge `incoming` prompt-response usage into `existing` without overwriting already populated
/// fields (such as live `usage_update` gauges or richer transcript snapshots).
pub(super) fn merge_prompt_usage(
    existing: Option<ThreadTokenUsageSnapshot>,
    incoming: ThreadTokenUsageSnapshot,
) -> ThreadTokenUsageSnapshot {
    let Some(mut existing) = existing else {
        return incoming;
    };
    if existing.used_tokens == 0 && incoming.used_tokens > 0 {
        existing.used_tokens = incoming.used_tokens;
    }
    if existing.total_processed_tokens.is_none() {
        existing.total_processed_tokens = incoming.total_processed_tokens;
    }
    if existing.max_tokens.is_none() {
        existing.max_tokens = incoming.max_tokens;
    }
    if existing.input_tokens.is_none() {
        existing.input_tokens = incoming.input_tokens;
    }
    if existing.cached_input_tokens.is_none() {
        existing.cached_input_tokens = incoming.cached_input_tokens;
    }
    if existing.output_tokens.is_none() {
        existing.output_tokens = incoming.output_tokens;
    }
    if existing.reasoning_output_tokens.is_none() {
        existing.reasoning_output_tokens = incoming.reasoning_output_tokens;
    }
    if existing.last_used_tokens.is_none() {
        existing.last_used_tokens = incoming.last_used_tokens;
    }
    if existing.last_input_tokens.is_none() {
        existing.last_input_tokens = incoming.last_input_tokens;
    }
    if existing.last_cached_input_tokens.is_none() {
        existing.last_cached_input_tokens = incoming.last_cached_input_tokens;
    }
    if existing.last_output_tokens.is_none() {
        existing.last_output_tokens = incoming.last_output_tokens;
    }
    if existing.last_reasoning_output_tokens.is_none() {
        existing.last_reasoning_output_tokens = incoming.last_reasoning_output_tokens;
    }
    if existing.cost.is_none() {
        existing.cost = incoming.cost;
    }
    existing
}

/// Inbound `usage_update` payload collected while applying a `session/update` frame.
pub(super) struct PendingUsageUpdate {
    pub used: Option<u64>,
    pub size: Option<u64>,
    pub cost: Option<TokenUsageCost>,
    pub breakdown: Option<ThreadTokenUsageSnapshot>,
}

/// Merge an inbound ACP `usage_update` notification (`used`, `size`, `cost`, plus optional token
/// breakdown) into the turn's pending usage snapshot without clobbering richer existing fields.
pub(super) fn merge_usage_update(
    existing: Option<ThreadTokenUsageSnapshot>,
    update: PendingUsageUpdate,
    context_size: Option<u64>,
) -> Option<ThreadTokenUsageSnapshot> {
    let PendingUsageUpdate {
        used,
        size,
        cost,
        breakdown,
    } = update;
    if used.is_none() && breakdown.is_none() {
        return existing;
    }
    let max_tokens = size
        .or(context_size)
        .or_else(|| existing.as_ref().and_then(|u| u.max_tokens));
    let mut snapshot = match (existing, breakdown) {
        (Some(existing), Some(breakdown)) => merge_prompt_usage(Some(existing), breakdown),
        (Some(existing), None) => existing,
        (None, Some(breakdown)) => breakdown,
        (None, None) => empty_snapshot(used.unwrap_or(0)),
    };
    if let Some(used) = used {
        snapshot.used_tokens = clamp_wire_u64(used);
    }
    if max_tokens.is_some() {
        snapshot.max_tokens = max_tokens;
    }
    if cost.is_some() {
        snapshot.cost = cost;
    }
    Some(snapshot)
}

/// Apply per-session context limits and optional absent-`cachedInputTokens` reset right before
/// `State::emit_turn_token_usage` clamps cumulative counters across turns.
pub(super) fn prepare_turn_token_usage(
    flavor: &dyn crate::flavor::AcpFlavor,
    session_id: &str,
    context_size: Option<u64>,
    active_model: Option<&str>,
    last_token_usage: &mut Option<ThreadTokenUsageSnapshot>,
    incoming: Option<&mut ThreadTokenUsageSnapshot>,
) {
    let Some(usage) = incoming else {
        return;
    };
    if context_size.is_none()
        && usage.max_tokens.is_none()
        && let Some(limit) = flavor.session_model_context_limit(session_id, active_model)
    {
        usage.max_tokens = Some(limit);
    }
    if flavor.resets_absent_cached_input_tokens()
        && matches!(usage.cached_input_tokens, None | Some(0))
    {
        let had_prior_cached = last_token_usage
            .as_ref()
            .is_some_and(|prev| prev.cached_input_tokens.is_some());
        if let Some(prev) = last_token_usage.as_mut() {
            prev.cached_input_tokens = None;
            prev.last_cached_input_tokens = None;
        }
        if usage.cached_input_tokens.is_none() && had_prior_cached {
            usage.cached_input_tokens = Some(0);
            usage.last_cached_input_tokens = Some(0);
        }
    }
}

fn invalidate_context_size(state: &mut super::State) {
    state.context_size = None;
    if let Some(last) = state.last_token_usage.as_mut() {
        last.max_tokens = None;
    }
    if let Some(pending) = state
        .turn
        .as_mut()
        .and_then(|t| t.pending_token_usage.as_mut())
    {
        pending.max_tokens = None;
    }
}

fn current_known_model(state: &super::State) -> Option<String> {
    state
        .confirmed_model
        .clone()
        .or_else(|| {
            crate::wire::find_model_config_option(&state.config_options)
                .and_then(|o| crate::wire::text_field(o, "currentValue"))
        })
        .or_else(|| {
            state
                .setup
                .models
                .as_ref()
                .map(|m| m.current_model_id.clone())
        })
        .or_else(|| state.model_selection.as_ref().map(|m| m.model.clone()))
}

/// Record a confirmed active model change (from a bare `session/set_model` or
/// `session/set_config_option` write that returned `{}` without refreshed `configOptions`),
/// invalidating any stale prior model's `context_size`.
pub(super) fn confirm_active_model(state: &mut super::State, model_id: &str) {
    let model_id = model_id.trim();
    if model_id.is_empty() {
        return;
    }
    if current_known_model(state).as_deref() != Some(model_id) {
        invalidate_context_size(state);
    }
    state.confirmed_model = Some(model_id.to_owned());
    if let Some(models) = state.setup.models.as_mut() {
        models.current_model_id = model_id.to_owned();
    }
}

/// Apply refreshed `configOptions` (from either `config_option_update` or a write response),
/// invalidating any cached prior model's `context_size` / `max_tokens` when the model changes.
pub(super) fn apply_config_option_model_update(
    state: &mut super::State,
    options: &[Value],
    from_update: bool,
) {
    let prev_model = current_known_model(state);
    state.config_options = options.to_vec();
    if from_update {
        state.config_options_from_update = true;
    }
    if let Some(current_model) = crate::wire::find_model_config_option(options)
        .and_then(|o| crate::wire::text_field(o, "currentValue"))
    {
        if prev_model.as_deref() != Some(current_model.as_str()) {
            invalidate_context_size(state);
        }
        state.confirmed_model = Some(current_model.clone());
        if let Some(models) = state.setup.models.as_mut() {
            models.current_model_id = current_model;
        }
    }
}

/// Resolve the active model id for per-session context-limit lookup at turn settlement, preferring
/// the latest confirmed model change (whether from `config_option_update` or a bare/refreshed
/// `session/set_model` / `session/set_config_option` write).
pub(super) fn active_model_for_usage(
    state: &super::State,
    init: Option<&crate::wire::InitializeInfo>,
) -> Option<String> {
    if let Some(confirmed) = state.confirmed_model.as_deref() {
        return Some(confirmed.to_owned());
    }
    if init.is_some_and(|info| info.protocol_version >= 2)
        && let Some(model) = crate::wire::find_model_config_option(&state.config_options)
            .and_then(|o| crate::wire::text_field(o, "currentValue"))
    {
        return Some(model);
    }
    state
        .setup
        .models
        .as_ref()
        .map(|m| m.current_model_id.trim().to_owned())
        .filter(|m| !m.is_empty())
        .or_else(|| state.model_selection.as_ref().map(|m| m.model.clone()))
}

#[cfg(test)]
mod grok_usage_tests {
    use super::*;
    use crate::agents::grok::Grok;
    use crate::flavor::AcpFlavor;
    use crate::wire::{InitializeInfo, ModelState, SessionSetup};
    use serde_json::json;

    #[test]
    fn grok_cached_input_tokens_alias_and_model_switch_invalidation() {
        let grok_u = parse_acp_usage(
            &json!({"inputTokens": 2000, "outputTokens": 100, "cachedInputTokens": 800, "totalTokens": 2100}),
            "grok",
        )
        .unwrap();
        assert_eq!(grok_u.cached_input_tokens, Some(800));
        let other_u = parse_acp_usage(
            &json!({"inputTokens": 2000, "outputTokens": 100, "cachedInputTokens": 800, "totalTokens": 2100}),
            "antigravity",
        )
        .unwrap();
        assert_eq!(other_u.cached_input_tokens, None);

        let g = Grok::default();
        let init_v2 = InitializeInfo {
            protocol_version: 2,
            ..Default::default()
        };
        let opts = |cur: &str| {
            vec![json!({
                "id": "model", "type": "select", "category": "model", "currentValue": cur,
                "options": [
                    {"value": "grok-a", "_meta": {"totalContextTokens": 256_000}},
                    {"value": "grok-b", "_meta": {"totalContextTokens": 1_000_000}},
                ]
            })]
        };
        let setup = SessionSetup {
            session_id: "s1".into(),
            models: Some(ModelState {
                current_model_id: "grok-a".into(),
                available: vec![
                    (
                        "grok-a".into(),
                        "Grok A".into(),
                        Some(json!({"totalContextTokens": 256_000})),
                    ),
                    (
                        "grok-b".into(),
                        "Grok B".into(),
                        Some(json!({"totalContextTokens": 1_000_000})),
                    ),
                ],
            }),
            config_options: opts("grok-a"),
            ..Default::default()
        };
        g.session_started_with_init(&setup, false, &init_v2);
        let mut state = super::super::State {
            setup,
            config_options: opts("grok-a"),
            context_size: Some(256_000),
            ..Default::default()
        };
        // 1. Provider-driven config_option_update(A) -> bare v1 session/set_model(B) returning {}
        //    must make B authoritative and invalidate A's context_size.
        apply_config_option_model_update(&mut state, &opts("grok-a"), true);
        confirm_active_model(&mut state, "grok-b");
        assert_eq!(state.context_size, None);
        let active = active_model_for_usage(&state, Some(&init_v2));
        assert_eq!(active.as_deref(), Some("grok-b"));
        let mut incoming = parse_acp_usage(
            &json!({"inputTokens": 500, "outputTokens": 50, "totalTokens": 550}),
            "grok",
        );
        prepare_turn_token_usage(
            &g,
            "s1",
            state.context_size,
            active.as_deref(),
            &mut state.last_token_usage,
            incoming.as_mut(),
        );
        assert_eq!(incoming.unwrap().max_tokens, Some(1_000_000));

        // 2. Bare v2 session/set_config_option("model", "grok-a") returning {} must switch
        //    `confirmed_model` back to A without relabeling provider-reported `config_options`
        //    (preserving probe discovery's check that options came from the provider).
        state.context_size = Some(1_000_000);
        confirm_active_model(&mut state, "grok-a");
        assert_eq!(state.context_size, None);
        assert_eq!(
            active_model_for_usage(&state, Some(&init_v2)).as_deref(),
            Some("grok-a")
        );
        assert_eq!(
            crate::wire::find_model_config_option(&state.config_options)
                .and_then(|o| o.get("currentValue"))
                .and_then(Value::as_str),
            Some("grok-a"),
            "provider-reported config_options stays untouched by bare writes"
        );
        confirm_active_model(&mut state, "grok-b");
        assert_eq!(
            active_model_for_usage(&state, Some(&init_v2)).as_deref(),
            Some("grok-b")
        );
        assert_eq!(
            crate::wire::find_model_config_option(&state.config_options)
                .and_then(|o| o.get("currentValue"))
                .and_then(Value::as_str),
            Some("grok-a"),
            "bare write must never forge provider-reported config_options.currentValue"
        );

        // 3. Write response returning refreshed configOptions updates per-session Grok limits.
        let opts_c = vec![json!({
            "id": "model", "type": "select", "category": "model", "currentValue": "grok-c",
            "options": [
                {"value": "grok-c", "_meta": {"totalContextTokens": 2_000_000}},
            ]
        })];
        apply_config_option_model_update(&mut state, &opts_c, false);
        g.session_config_options_updated("s1", &opts_c);
        assert_eq!(
            g.session_model_context_limit(
                "s1",
                active_model_for_usage(&state, Some(&init_v2)).as_deref()
            ),
            Some(2_000_000)
        );
    }
}
