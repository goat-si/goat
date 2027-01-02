//! Per-model service-tier policy guard shared by Codex, Aside, and host layers.
//!
//! Enforces explicit standard/default service-tier pinning and fail-closed rejection of
//! priority/fast/ultrafast tiers for guarded models (e.g. `gpt-6.3-astra`), across
//! case-insensitive and provider-prefixed spellings (`openai/gpt-6.3-astra`,
//! `openai-codex/gpt-6.3-astra`, `openai.gpt-6.3-astra`, etc.).

use std::ffi::OsString;

use goat2_contracts::{
    ModelSelection, ProviderOptionChoice, ProviderOptionDescriptor, ProviderOptionSelection,
    ProviderOptionSelectionValue, ServerProviderModel,
};

/// Canonical machine-readable error code for service-tier policy denials.
pub const ERR_SERVICE_TIER_POLICY_DENIED: &str = "service_tier_policy_denied";

/// Canonical standard tier wire value for Codex RPCs and descriptors.
pub const CODEX_DEFAULT_SERVICE_TIER: &str = "default";

/// Canonical standard speed wire value for Aside Remote Control, CLI, and descriptors.
pub const ASIDE_STANDARD_SPEED: &str = "standard";

/// Typed error returned when an explicit call combines a guarded model with a disallowed tier.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "Model '{model}' does not allow {option_id}='{requested_value}'; only the standard/default service tier is permitted ({code})."
)]
pub struct ServiceTierPolicyError {
    pub code: &'static str,
    pub model: String,
    pub option_id: String,
    pub requested_value: String,
}

impl ServiceTierPolicyError {
    pub fn new(
        model: impl Into<String>,
        option_id: impl Into<String>,
        requested_value: impl Into<String>,
    ) -> Self {
        Self {
            code: ERR_SERVICE_TIER_POLICY_DENIED,
            model: model.into(),
            option_id: option_id.into(),
            requested_value: requested_value.into(),
        }
    }
}

fn strip_dot_prefix(segment: &str) -> &str {
    for prefix in ["openai.", "openai-codex.", "codex.", "opencodex."] {
        if let Some(rest) = segment
            .get(..prefix.len())
            .filter(|head| head.eq_ignore_ascii_case(prefix))
            .and_then(|_| segment.get(prefix.len()..))
            && rest
                .get(..4)
                .is_some_and(|head| head.eq_ignore_ascii_case("gpt-"))
        {
            return rest;
        }
    }
    segment
}

/// Extract the canonical bare model slug from raw, provider-prefixed, or suffixed model names.
///
/// Examples:
/// - `"gpt-6.3-astra"` -> `"gpt-6.3-astra"`
/// - `"openai/gpt-6.3-astra"` -> `"gpt-6.3-astra"`
/// - `"openrouter/openai/GPT-6.3-Astra"` -> `"GPT-6.3-Astra"`
/// - `"openai.gpt-6.3-astra"` -> `"gpt-6.3-astra"`
/// - `"openai:gpt-6.3-astra"` -> `"gpt-6.3-astra"`
/// - `"openai/gpt-6.3-astra:nitro"` -> `"gpt-6.3-astra"`
pub fn canonical_model_slug(model: &str) -> &str {
    let trimmed = model.trim();
    let after_slash = trimmed
        .rsplit('/')
        .find(|segment| !segment.trim().is_empty())
        .map(str::trim)
        .unwrap_or(trimmed);
    let mut last_non_empty = after_slash;
    for part in after_slash.split(':') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        last_non_empty = part;
        let stripped = strip_dot_prefix(part);
        if stripped
            .get(..4)
            .is_some_and(|head| head.eq_ignore_ascii_case("gpt-"))
        {
            return stripped;
        }
    }
    strip_dot_prefix(last_non_empty)
}

/// Whether priority/fast/ultrafast service tiers are disallowed for `model`.
pub fn is_priority_tier_disallowed_model(model: &str) -> bool {
    canonical_model_slug(model).eq_ignore_ascii_case("gpt-6.3-astra")
}

/// Whether `tier` names a disallowed accelerated service tier (`priority`, `fast`, `ultrafast`).
pub fn is_disallowed_service_tier_value(tier: &str) -> bool {
    let trimmed = tier.trim();
    trimmed.eq_ignore_ascii_case("priority")
        || trimmed.eq_ignore_ascii_case("fast")
        || trimmed.eq_ignore_ascii_case("ultrafast")
}

fn is_truthy_fast_text(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.eq_ignore_ascii_case("true")
        || trimmed.eq_ignore_ascii_case("on")
        || trimmed == "1"
        || trimmed.eq_ignore_ascii_case("yes")
        || is_disallowed_service_tier_value(trimmed)
}

fn is_tier_option_id(id: &str) -> bool {
    id.eq_ignore_ascii_case("serviceTier")
        || id.eq_ignore_ascii_case("service_tier")
        || id.eq_ignore_ascii_case("speed")
}

fn is_fast_mode_option_id(id: &str) -> bool {
    id.eq_ignore_ascii_case("fastMode") || id.eq_ignore_ascii_case("fast_mode")
}

/// Validate an explicit Codex `serviceTier` / `fastMode` combination for `model`.
pub fn validate_codex_service_tier(
    model: &str,
    service_tier: Option<&str>,
    fast_mode: Option<bool>,
) -> Result<(), ServiceTierPolicyError> {
    if !is_priority_tier_disallowed_model(model) {
        return Ok(());
    }
    if let Some(tier) = service_tier.map(str::trim).filter(|t| !t.is_empty())
        && is_disallowed_service_tier_value(tier)
    {
        return Err(ServiceTierPolicyError::new(model, "serviceTier", tier));
    }
    if fast_mode == Some(true) {
        return Err(ServiceTierPolicyError::new(model, "fastMode", "true"));
    }
    Ok(())
}

/// Validate an explicit Aside `speed` / `serviceTier` value for `model`.
pub fn validate_aside_speed(
    model: &str,
    speed: Option<&str>,
) -> Result<(), ServiceTierPolicyError> {
    if !is_priority_tier_disallowed_model(model) {
        return Ok(());
    }
    if let Some(speed) = speed.map(str::trim).filter(|s| !s.is_empty())
        && is_disallowed_service_tier_value(speed)
    {
        return Err(ServiceTierPolicyError::new(model, "speed", speed));
    }
    Ok(())
}

/// Validate all explicit option selections for `model`, failing closed on any disallowed tier.
pub fn validate_model_options(
    model: &str,
    options: &[ProviderOptionSelection],
) -> Result<(), ServiceTierPolicyError> {
    if !is_priority_tier_disallowed_model(model) {
        return Ok(());
    }
    for opt in options {
        if is_tier_option_id(&opt.id) {
            match &opt.value {
                ProviderOptionSelectionValue::Text(v) if is_disallowed_service_tier_value(v) => {
                    return Err(ServiceTierPolicyError::new(model, &opt.id, v.trim()));
                }
                ProviderOptionSelectionValue::Flag(true) => {
                    return Err(ServiceTierPolicyError::new(model, &opt.id, "true"));
                }
                _ => {}
            }
        } else if is_fast_mode_option_id(&opt.id) {
            match &opt.value {
                ProviderOptionSelectionValue::Flag(true) => {
                    return Err(ServiceTierPolicyError::new(model, &opt.id, "true"));
                }
                ProviderOptionSelectionValue::Text(v) if is_truthy_fast_text(v) => {
                    return Err(ServiceTierPolicyError::new(model, &opt.id, v.trim()));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Fail-closed validation of a [ModelSelection] against the per-model service-tier policy.
pub fn validate_model_selection(selection: &ModelSelection) -> Result<(), ServiceTierPolicyError> {
    let options = selection.options.as_deref().unwrap_or_default();
    validate_model_options(&selection.model, options)
}

/// Validate Codex CLI launch arguments against the per-model service-tier policy.
/// Rejects explicit `--fast` or `-c service_tier="fast"|"priority"|"ultrafast"` for guarded models.
pub fn validate_codex_cli_args(model: &str, args: &[String]) -> Result<(), ServiceTierPolicyError> {
    if !is_priority_tier_disallowed_model(model) {
        return Ok(());
    }
    let mut iter = args.iter().map(String::as_str);
    while let Some(word) = iter.next() {
        if is_fast_flag_word(word) {
            return Err(ServiceTierPolicyError::new(model, "serviceTier", "fast"));
        }
        if let Some(tier) = inline_service_tier_flag(word)
            && is_disallowed_service_tier_value(tier)
        {
            return Err(ServiceTierPolicyError::new(model, "serviceTier", tier));
        }
        if is_service_tier_flag(word)
            && let Some(tier) = iter.next()
            && is_disallowed_service_tier_value(tier)
        {
            return Err(ServiceTierPolicyError::new(model, "serviceTier", tier));
        }
        let setting = match word {
            "-c" | "--config" => iter.next(),
            _ => inline_config_setting(word),
        };
        if let Some(tier) = setting.and_then(extract_service_tier_config_value)
            && is_disallowed_service_tier_value(&tier)
        {
            return Err(ServiceTierPolicyError::new(model, "serviceTier", tier));
        }
    }
    Ok(())
}

/// Compute the Codex wire `serviceTier` value for `model`.
///
/// Guarded models always pin explicit `"default"` on the wire so server-side defaults
/// (such as `defaultServiceTier: "priority"`) can never silently take effect.
pub fn pinned_codex_service_tier(model: &str, requested: Option<&str>) -> Option<String> {
    if is_priority_tier_disallowed_model(model) {
        return Some(CODEX_DEFAULT_SERVICE_TIER.to_owned());
    }
    requested
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Compute the Aside wire `speed` value for `model`.
///
/// Guarded models always pin `"standard"` on the wire.
pub fn pinned_aside_speed(model: &str, requested: &str) -> String {
    if is_priority_tier_disallowed_model(model) {
        return ASIDE_STANDARD_SPEED.to_owned();
    }
    let trimmed = requested.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(CODEX_DEFAULT_SERVICE_TIER) {
        ASIDE_STANDARD_SPEED.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Safely normalize legacy saved thread/bot defaults for guarded models on load.
///
/// Replaces disallowed `serviceTier`/`speed` values with `"default"` (Codex) or `"standard"`
/// (Aside) and removes/clears `fastMode: true` so older persisted sessions load safely.
pub fn normalize_saved_model_selection(selection: &mut ModelSelection, aside_style: bool) -> bool {
    if !is_priority_tier_disallowed_model(&selection.model) {
        return false;
    }
    let Some(options) = selection.options.as_mut() else {
        return false;
    };
    let standard = if aside_style {
        ASIDE_STANDARD_SPEED
    } else {
        CODEX_DEFAULT_SERVICE_TIER
    };
    let mut changed = false;
    let mut normalized = Vec::with_capacity(options.len());
    for mut opt in std::mem::take(options) {
        if is_tier_option_id(&opt.id) {
            let disallowed = match &opt.value {
                ProviderOptionSelectionValue::Text(v) => is_disallowed_service_tier_value(v),
                ProviderOptionSelectionValue::Flag(true) => true,
                ProviderOptionSelectionValue::Flag(false) => false,
            };
            if disallowed {
                let replacement = if opt.id.eq_ignore_ascii_case("speed") {
                    ASIDE_STANDARD_SPEED
                } else {
                    standard
                };
                opt.value = ProviderOptionSelectionValue::Text(replacement.to_owned());
                changed = true;
            }
            normalized.push(opt);
        } else if is_fast_mode_option_id(&opt.id) {
            let disallowed = match &opt.value {
                ProviderOptionSelectionValue::Flag(true) => true,
                ProviderOptionSelectionValue::Text(v) => is_truthy_fast_text(v),
                ProviderOptionSelectionValue::Flag(false) => false,
            };
            if disallowed {
                changed = true;
                continue;
            }
            normalized.push(opt);
        } else {
            normalized.push(opt);
        }
    }
    *options = normalized;
    if options.is_empty() {
        selection.options = None;
    }
    changed
}

/// Filter `optionDescriptors` for a guarded model during catalog construction.
///
/// Strips `priority`, `fast`, and `ultrafast` choices from `serviceTier` / `speed` descriptors,
/// drops `fastMode` descriptors, and sets the descriptor default explicitly to
/// `default_tier_value` (`"default"` for Codex, `"standard"` for Aside).
pub fn filter_option_descriptors(
    model: &str,
    descriptors: &mut Vec<ProviderOptionDescriptor>,
    default_tier_value: &str,
) {
    if !is_priority_tier_disallowed_model(model) {
        return;
    }
    descriptors.retain(|descriptor| match descriptor {
        ProviderOptionDescriptor::Boolean { id, .. } => !is_fast_mode_option_id(id),
        ProviderOptionDescriptor::Select { id, .. } => !is_fast_mode_option_id(id),
    });
    for descriptor in descriptors.iter_mut() {
        if let ProviderOptionDescriptor::Select {
            id,
            options,
            current_value,
            ..
        } = descriptor
            && is_tier_option_id(id)
        {
            options.retain(|choice| !is_disallowed_service_tier_value(&choice.id));
            let target_default = if id.eq_ignore_ascii_case("speed") {
                ASIDE_STANDARD_SPEED
            } else {
                default_tier_value
            };
            if !options
                .iter()
                .any(|choice| choice.id.eq_ignore_ascii_case(target_default))
            {
                options.insert(
                    0,
                    ProviderOptionChoice {
                        id: target_default.to_owned(),
                        label: "Standard".to_owned(),
                        description: None,
                        is_default: Some(true),
                    },
                );
            }
            for choice in options.iter_mut() {
                if choice.id.eq_ignore_ascii_case(target_default) {
                    choice.id = target_default.to_owned();
                    choice.is_default = Some(true);
                } else {
                    choice.is_default = None;
                }
            }
            *current_value = Some(target_default.to_owned());
        }
    }
}

/// Filter a [ServerProviderModel]'s capabilities and option descriptors for guarded models.
pub fn filter_provider_model(model: &mut ServerProviderModel, default_tier_value: &str) {
    if !is_priority_tier_disallowed_model(&model.slug) {
        return;
    }
    if let Some(caps) = model.capabilities.as_mut() {
        caps.supports_fast_mode = None;
        if let Some(descriptors) = caps.option_descriptors.as_mut() {
            filter_option_descriptors(&model.slug, descriptors, default_tier_value);
        }
    }
}

/// Filter a [ServerProviderModel] inferring `"standard"` vs `"default"` from existing descriptors
/// when driver metadata is absent.
pub fn filter_provider_model_auto(model: &mut ServerProviderModel, prefer_aside_standard: bool) {
    if !is_priority_tier_disallowed_model(&model.slug) {
        return;
    }
    let has_standard_choice = model
        .capabilities
        .as_ref()
        .and_then(|c| c.option_descriptors.as_deref())
        .is_some_and(|descs| {
            descs.iter().any(|d| match d {
                ProviderOptionDescriptor::Select { id, options, .. } if is_tier_option_id(id) => {
                    options
                        .iter()
                        .any(|choice| choice.id.eq_ignore_ascii_case(ASIDE_STANDARD_SPEED))
                }
                _ => false,
            })
        });
    let default_tier = if prefer_aside_standard || has_standard_choice {
        ASIDE_STANDARD_SPEED
    } else {
        CODEX_DEFAULT_SERVICE_TIER
    };
    filter_provider_model(model, default_tier);
}

/// Remove `--fast` (and disallowed `-c service_tier=...` overrides) from Codex CLI `OsString` args.
pub fn strip_codex_fast_cli_os_args(args: &mut Vec<OsString>) {
    let original = std::mem::take(args);
    let mut out = Vec::with_capacity(original.len());
    let mut idx = 0;
    while idx < original.len() {
        let word = original[idx].to_string_lossy();
        if is_fast_flag_word(&word) {
            idx += 1;
            continue;
        }
        if inline_service_tier_flag(&word).is_some_and(is_disallowed_service_tier_value) {
            idx += 1;
            continue;
        }
        if is_service_tier_flag(&word)
            && let Some(next) = original.get(idx + 1)
            && is_disallowed_service_tier_value(&next.to_string_lossy())
        {
            idx += 2;
            continue;
        }
        if matches!(word.as_ref(), "-c" | "--config")
            && let Some(next) = original.get(idx + 1)
            && extract_service_tier_config_value(&next.to_string_lossy())
                .as_deref()
                .is_some_and(is_disallowed_service_tier_value)
        {
            idx += 2;
            continue;
        }
        if inline_config_setting(&word)
            .and_then(extract_service_tier_config_value)
            .as_deref()
            .is_some_and(is_disallowed_service_tier_value)
        {
            idx += 1;
            continue;
        }
        out.push(original[idx].clone());
        idx += 1;
    }
    *args = out;
}

/// Remove `--fast` (and disallowed `-c service_tier=...` overrides) from Codex CLI `String` args.
pub fn strip_codex_fast_cli_args(args: &mut Vec<String>) {
    let mut os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
    strip_codex_fast_cli_os_args(&mut os_args);
    *args = os_args
        .into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
}

fn is_fast_flag_word(word: &str) -> bool {
    let trimmed = word.trim();
    if trimmed.eq_ignore_ascii_case("--fast") {
        return true;
    }
    if let Some(rest) = trimmed
        .strip_prefix("--fast=")
        .or_else(|| trimmed.strip_prefix("--FAST="))
    {
        return !rest.eq_ignore_ascii_case("false") && rest != "0";
    }
    false
}

fn is_service_tier_flag(word: &str) -> bool {
    let trimmed = word.trim();
    trimmed.eq_ignore_ascii_case("--service-tier") || trimmed.eq_ignore_ascii_case("--service_tier")
}

fn inline_service_tier_flag(word: &str) -> Option<&str> {
    let (flag, val) = word.trim().split_once('=')?;
    is_service_tier_flag(flag).then(|| val.trim().trim_matches('"').trim_matches('\''))
}

fn inline_config_setting(word: &str) -> Option<&str> {
    let short = || word.strip_prefix("-c").filter(|_| !word.starts_with("--"));
    let value = word.strip_prefix("--config=").or_else(short)?;
    let value = value.strip_prefix('=').unwrap_or(value);
    (!value.is_empty()).then_some(value)
}

fn extract_service_tier_config_value(setting: &str) -> Option<String> {
    let (key, raw_value) = setting.split_once('=')?;
    let key_clean = key.trim().trim_matches('"').trim_matches('\'');
    let last_segment = key_clean
        .rsplit('.')
        .next()
        .unwrap_or(key_clean)
        .trim()
        .trim_matches('"')
        .trim_matches('\'');
    if !last_segment.eq_ignore_ascii_case("service_tier")
        && !last_segment.eq_ignore_ascii_case("serviceTier")
    {
        return None;
    }
    let stripped = strip_toml_comment(raw_value).trim();
    if stripped.is_empty() {
        return None;
    }
    if let Ok(parsed) = serde_json::from_str::<String>(stripped) {
        let trimmed = parsed.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    }
    let trimmed = stripped.trim_matches('"').trim_matches('\'').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn strip_toml_comment(raw: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some('"') if ch == '\\' => escaped = true,
            Some(q) if ch == q => quote = None,
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '#' => return &raw[..idx],
            _ => {}
        }
    }
    raw
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{ModelCapabilities, ProviderInstanceId};

    #[test]
    fn matches_guarded_model_across_cases_and_prefixes() {
        for slug in [
            "gpt-6.3-astra",
            "GPT-6.3-ASTRA",
            "openai/gpt-6.3-astra",
            "openai-codex/GPT-6.3-Astra",
            "opencodex/gpt-6.3-astra",
            "openrouter/openai/gpt-6.3-astra",
            "openai.gpt-6.3-astra",
            "openai:gpt-6.3-astra",
            "openai/gpt-6.3-astra:nitro",
            "openai:gpt-6.3-astra:fast",
            "  openai/gpt-6.3-astra  ",
        ] {
            assert!(
                is_priority_tier_disallowed_model(slug),
                "expected guarded: {slug}"
            );
        }
        for slug in [
            "커스텀모델",
            "gpt-6.2-astra",
            "gpt-6.3-astra-mini",
            "openai/gpt-6.4-astra",
            "gpt-6-luna",
            "aside/normal",
        ] {
            assert!(
                !is_priority_tier_disallowed_model(slug),
                "expected unguarded: {slug}"
            );
        }
    }

    #[test]
    fn rejects_disallowed_tiers_fail_closed_and_normalizes_legacy_defaults() {
        let bad = ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "openai/GPT-6.3-ASTRA".into(),
            options: Some(vec![
                ProviderOptionSelection {
                    id: "reasoningEffort".into(),
                    value: ProviderOptionSelectionValue::Text("high".into()),
                },
                ProviderOptionSelection {
                    id: "serviceTier".into(),
                    value: ProviderOptionSelectionValue::Text("priority".into()),
                },
                ProviderOptionSelection {
                    id: "fastMode".into(),
                    value: ProviderOptionSelectionValue::Flag(true),
                },
            ]),
        };
        let err = validate_model_selection(&bad).unwrap_err();
        assert_eq!(err.code, ERR_SERVICE_TIER_POLICY_DENIED);
        assert_eq!(err.option_id, "serviceTier");
        assert_eq!(err.requested_value, "priority");

        let mut normalized = bad.clone();
        assert!(normalize_saved_model_selection(&mut normalized, false));
        assert!(validate_model_selection(&normalized).is_ok());
        let opts = normalized.options.as_deref().unwrap();
        assert_eq!(opts.len(), 2);
        assert_eq!(
            opts[1],
            ProviderOptionSelection {
                id: "serviceTier".into(),
                value: ProviderOptionSelectionValue::Text("default".into()),
            }
        );
    }

    #[test]
    fn filters_descriptors_and_pins_explicit_defaults() {
        let mut model = ServerProviderModel {
            slug: "gpt-6.3-astra".into(),
            name: "GPT-6.3-Astra".into(),
            short_name: None,
            sub_provider: None,
            aliases: None,
            badge: None,
            is_custom: false,
            is_default: None,
            is_legacy: None,
            supports_text_generation: None,
            capabilities: Some(ModelCapabilities {
                option_descriptors: Some(vec![
                    ProviderOptionDescriptor::Select {
                        id: "serviceTier".into(),
                        label: "Service Tier".into(),
                        description: None,
                        options: vec![
                            ProviderOptionChoice {
                                id: "default".into(),
                                label: "Standard".into(),
                                description: None,
                                is_default: None,
                            },
                            ProviderOptionChoice {
                                id: "priority".into(),
                                label: "Priority".into(),
                                description: None,
                                is_default: Some(true),
                            },
                            ProviderOptionChoice {
                                id: "fast".into(),
                                label: "Fast".into(),
                                description: None,
                                is_default: None,
                            },
                            ProviderOptionChoice {
                                id: "ultrafast".into(),
                                label: "Ultrafast".into(),
                                description: None,
                                is_default: None,
                            },
                        ],
                        current_value: Some("priority".into()),
                        prompt_injected_values: None,
                        role: None,
                    },
                    ProviderOptionDescriptor::Boolean {
                        id: "fastMode".into(),
                        label: "Fast".into(),
                        description: None,
                        current_value: Some(true),
                    },
                ]),
                supports_fast_mode: Some(true),
                ..ModelCapabilities::default()
            }),
        };
        filter_provider_model(&mut model, CODEX_DEFAULT_SERVICE_TIER);
        let caps = model.capabilities.as_ref().unwrap();
        assert_eq!(caps.supports_fast_mode, None);
        let descs = caps.option_descriptors.as_deref().unwrap();
        assert_eq!(descs.len(), 1);
        match &descs[0] {
            ProviderOptionDescriptor::Select {
                id,
                options,
                current_value,
                ..
            } => {
                assert_eq!(id, "serviceTier");
                assert_eq!(current_value.as_deref(), Some("default"));
                assert_eq!(options.len(), 1);
                assert_eq!(options[0].id, "default");
                assert_eq!(options[0].is_default, Some(true));
            }
            other => panic!("unexpected descriptor: {other:?}"),
        }
    }

    #[test]
    fn strips_fast_cli_flags_and_disallowed_config_overrides() {
        let mut args = vec![
            "--model".into(),
            "gpt-6.3-astra".into(),
            "--fast".into(),
            "--service-tier=priority".into(),
            "--service-tier".into(),
            "fast".into(),
            "-c".into(),
            "service_tier=\"priority\" # comment".into(),
            "--config=profiles.default.service_tier=\"\\u0066ast\"".into(),
            "-c".into(),
            "model_reasoning_effort=\"high\"".into(),
        ];
        assert!(validate_codex_cli_args("gpt-6.3-astra", &args).is_err());
        strip_codex_fast_cli_args(&mut args);
        assert_eq!(
            args,
            vec![
                "--model",
                "gpt-6.3-astra",
                "-c",
                "model_reasoning_effort=\"high\"",
            ]
        );
        assert!(validate_codex_cli_args("gpt-6.3-astra", &args).is_ok());
    }
}
