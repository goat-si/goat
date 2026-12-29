//! The bundled Claude model catalog as GOAT v1 compiles a model choice
//! (origin/dev 916b5ccc1b2):
//! - catalog models and their option descriptors: `provider/ClaudeModelCatalog.ts:41-111`
//!   (`resolveClaudeCatalogModel` :165-177, `withUltracodeToggle` :65-111)
//! - option current values: `packages/shared/src/model.ts:154-261,292-321`
//!   (`resolveDescriptorChoiceValue`, `withDescriptorCurrentValue`, `withLegacyUltracodeEffort`,
//!   `getProviderOptionCurrentValue`)
//! - effort, model suffix and prompt effort: `ClaudeModelCatalog.ts:469-534`,
//!   `packages/shared/src/model.ts:565-597`, `apps/server/src/claudeModelOptions.ts`

use std::sync::OnceLock;

use goat2_contracts::{ModelSelection, ProviderOptionSelectionValue};
use serde_json::{Map, Value, json};

/// v1 `CLAUDE_EFFORT_LEVELS` (ClaudeModelCatalog.ts:339).
const CLAUDE_EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// One model of the bundled manifest with its profile's descriptors and Claude Code runtime.
#[derive(Debug, Clone)]
pub struct CatalogModel {
    pub slug: String,
    pub aliases: Vec<String>,
    /// Option descriptors after v1's Ultracode toggle.
    pub descriptors: Vec<Value>,
    /// `adapter.claudeCode.effortMap`: a sent effort per chosen one (`null` sends none).
    pub effort_map: Map<String, Value>,
    /// `adapter.claudeCode.modelSuffixes`: option id -> value -> suffix of the API model id.
    pub model_suffixes: Map<String, Value>,
}

fn bundled() -> &'static [CatalogModel] {
    static CATALOG: OnceLock<Vec<CatalogModel>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let manifest: Value = serde_json::from_str(crate::probe::MANIFEST).unwrap_or(Value::Null);
        let profiles = manifest.get("profiles").cloned().unwrap_or(Value::Null);
        manifest
            .get("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|model| {
                let slug = model.get("slug")?.as_str()?.to_string();
                let profile = profiles.get(model.get("profile")?.as_str()?)?;
                let descriptors = profile
                    .pointer("/capabilities/optionDescriptors")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let runtime = profile.pointer("/adapter/claudeCode");
                let object = |key: &str| {
                    runtime
                        .and_then(|r| r.get(key))
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default()
                };
                Some(CatalogModel {
                    slug,
                    aliases: model
                        .get("aliases")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                    descriptors: with_ultracode_toggle(descriptors),
                    effort_map: object("effortMap"),
                    model_suffixes: object("modelSuffixes"),
                })
            })
            .collect()
    })
}

/// v1 `resolveClaudeCatalogModel`: the exact slug, else a case-insensitive alias.
pub fn resolve(slug_or_alias: &str) -> Option<&'static CatalogModel> {
    let value = slug_or_alias.trim();
    if value.is_empty() {
        return None;
    }
    let catalog = bundled();
    catalog.iter().find(|m| m.slug == value).or_else(|| {
        catalog
            .iter()
            .find(|m| m.aliases.iter().any(|a| a.eq_ignore_ascii_case(value)))
    })
}

fn options_of(descriptor: &Value) -> &[Value] {
    descriptor
        .get("options")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn option_ids(descriptor: &Value) -> impl Iterator<Item = &str> {
    options_of(descriptor)
        .iter()
        .filter_map(|o| o.get("id").and_then(Value::as_str))
}

fn default_option(descriptor: &Value) -> Option<String> {
    options_of(descriptor)
        .iter()
        .find(|o| o.get("isDefault").and_then(Value::as_bool) == Some(true))
        .and_then(|o| o.get("id").and_then(Value::as_str))
        .map(str::to_owned)
}

fn is_select(descriptor: &Value, id: &str) -> bool {
    descriptor.get("id").and_then(Value::as_str) == Some(id)
        && descriptor.get("type").and_then(Value::as_str) == Some("select")
}

fn is_boolean(descriptor: &Value, id: &str) -> bool {
    descriptor.get("id").and_then(Value::as_str) == Some(id)
        && descriptor.get("type").and_then(Value::as_str) == Some("boolean")
}

/// v1 `withUltracodeToggle` (ClaudeModelCatalog.ts:65-111): the manifest keeps Ultracode as an
/// effort level; the catalog turns it into its own boolean option (on by default when it was the
/// default effort) and keeps Extra High in its place.
pub fn with_ultracode_toggle(mut descriptors: Vec<Value>) -> Vec<Value> {
    let Some(index) = descriptors
        .iter()
        .position(|d| is_select(d, "effort") && option_ids(d).any(|id| id == "ultracode"))
    else {
        return descriptors;
    };
    let effort = descriptors[index].clone();
    let current = effort
        .get("currentValue")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| default_option(&effort));
    let by_default = current.as_deref() == Some("ultracode");
    let has_xhigh = option_ids(&effort).any(|id| id == "xhigh");
    let mut options = Vec::new();
    for option in options_of(&effort) {
        let mut option = option.as_object().cloned().unwrap_or_default();
        let is_default = option.remove("isDefault").and_then(|v| v.as_bool()) == Some(true);
        let id = option
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if id == "ultracode" {
            if !has_xhigh {
                let mut xhigh = json!({"id": "xhigh", "label": "Extra High"});
                if is_default {
                    xhigh["isDefault"] = json!(true);
                }
                options.push(xhigh);
            }
            continue;
        }
        if (by_default && id == "xhigh") || (is_default && !by_default) {
            option.insert("isDefault".into(), json!(true));
        }
        options.push(Value::Object(option));
    }
    let mut replaced = effort.as_object().cloned().unwrap_or_default();
    if effort.get("currentValue").and_then(Value::as_str) == Some("ultracode") {
        replaced.insert("currentValue".into(), json!("xhigh"));
    }
    replaced.insert("options".into(), Value::Array(options));
    let mut toggle = json!({"id": "ultracode", "label": "Ultracode", "type": "boolean"});
    if by_default {
        toggle["currentValue"] = json!(true);
    }
    descriptors.splice(index..=index, [Value::Object(replaced), toggle]);
    descriptors
}

/// A raw option value from the selection.
#[derive(Debug, Clone, PartialEq)]
enum Raw {
    Text(String),
    Flag(bool),
}

fn raw_selections(selection: &ModelSelection) -> Vec<(String, Raw)> {
    selection
        .options
        .iter()
        .flatten()
        .map(|option| {
            let raw = match &option.value {
                ProviderOptionSelectionValue::Text(text) => Raw::Text(text.clone()),
                ProviderOptionSelectionValue::Flag(flag) => Raw::Flag(*flag),
            };
            (option.id.clone(), raw)
        })
        .collect()
}

fn raw<'a>(selections: &'a [(String, Raw)], id: &str) -> Option<&'a Raw> {
    selections.iter().find(|(key, _)| key == id).map(|(_, v)| v)
}

/// v1 `withLegacyUltracodeEffort` (model.ts:217-245): an old Ultracode effort runs at Extra
/// High with Ultracode on, when the model has the toggle.
fn with_legacy_ultracode(
    descriptors: &[Value],
    mut selections: Vec<(String, Raw)>,
) -> Vec<(String, Raw)> {
    let legacy = raw(&selections, "effort") == Some(&Raw::Text("ultracode".into()));
    if !legacy || !descriptors.iter().any(|d| is_boolean(d, "ultracode")) {
        return selections;
    }
    let had_toggle = raw(&selections, "ultracode").is_some();
    for (key, value) in &mut selections {
        if key == "effort" {
            *value = Raw::Text("xhigh".into());
        }
    }
    if !had_toggle {
        selections.push(("ultracode".into(), Raw::Flag(true)));
    }
    selections
}

/// v1 `resolveDescriptorChoiceValue` (model.ts:154-175).
fn choice_value(descriptor: &Value, raw: Option<&str>) -> Option<String> {
    let fallback = || {
        descriptor
            .get("currentValue")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| default_option(descriptor))
    };
    let Some(trimmed) = raw.map(str::trim).filter(|t| !t.is_empty()) else {
        return fallback();
    };
    if options_of(descriptor).is_empty() {
        return Some(trimmed.to_string());
    }
    let listed = option_ids(descriptor).any(|id| id == trimmed);
    let injected = descriptor
        .get("promptInjectedValues")
        .and_then(Value::as_array)
        .is_some_and(|values| values.iter().any(|v| v.as_str() == Some(trimmed)));
    if injected && listed {
        return default_option(descriptor);
    }
    if listed {
        return Some(trimmed.to_string());
    }
    fallback()
}

/// v1 `getProviderOptionDescriptors` + `getProviderOptionCurrentValue` for one select option.
fn select_value(descriptors: &[Value], selections: &[(String, Raw)], id: &str) -> Option<String> {
    let descriptor = descriptors.iter().find(|d| is_select(d, id))?;
    let raw = match raw(selections, id) {
        Some(Raw::Text(text)) => Some(text.as_str()),
        _ => descriptor.get("currentValue").and_then(Value::as_str),
    };
    choice_value(descriptor, raw)
}

/// The same for one boolean option: the selection's value, else the descriptor's current value.
fn flag_value(descriptors: &[Value], selections: &[(String, Raw)], id: &str) -> Option<bool> {
    let descriptor = descriptors.iter().find(|d| is_boolean(d, id))?;
    match raw(selections, id) {
        Some(Raw::Flag(flag)) => Some(*flag),
        _ => descriptor.get("currentValue").and_then(Value::as_bool),
    }
}

/// A compiled Claude model choice (v1 `CompiledClaudeModelSelection`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiled {
    pub api_model_id: String,
    pub effort: Option<String>,
    /// An effort sent as a prompt prefix instead of `--effort` (`ultrathink`).
    pub prompt_effort: Option<String>,
    /// `alwaysThinkingEnabled`, `fastMode`, `ultracode`.
    pub settings: Vec<(String, bool)>,
    /// A catalog model without a thinking switch, under any of its names.
    pub mandatory_thinking: bool,
}

/// v1 `compileClaudeModelSelection` (claudeModelOptions.ts) against the bundled catalog. Not
/// ported: `pinnedAlias` (only a catalog entry whose API model is a bare family alias sets it).
pub fn compile(selection: &ModelSelection) -> Compiled {
    let model = selection.model.trim();
    let entry = resolve(model);
    let descriptors: &[Value] = entry.map(|e| e.descriptors.as_slice()).unwrap_or_default();
    let original = raw_selections(selection);
    let selections = with_legacy_ultracode(descriptors, original.clone());
    let raw_effort = match raw(&original, "effort") {
        Some(Raw::Text(text)) => Some(text.trim().to_string()),
        _ => None,
    };
    // `default` is the live model list's "let Claude Code pick" choice (v1 ClaudeReportedModels.ts:
    // 73-77): it sends no effort, also on a catalog model (the CLI rejects `--effort default`).
    let explicit_default = raw_effort
        .as_deref()
        .is_some_and(|e| e.eq_ignore_ascii_case("default"));
    let unlisted_claude = entry.is_none() && crate::model_infer::is_claude_family_slug(model);
    let legacy_ultracode_effort = raw_effort
        .as_deref()
        .is_some_and(|e| e.eq_ignore_ascii_case("ultracode"));
    // v1 resolveClaudeCatalogEffort + normalizeClaudeCatalogEffort (ClaudeModelCatalog.ts:469-500).
    let effort = match entry {
        _ if explicit_default => None,
        None if unlisted_claude && legacy_ultracode_effort => Some("xhigh".to_owned()),
        None => raw_effort
            .clone()
            .filter(|e| CLAUDE_EFFORT_LEVELS.contains(&e.as_str())),
        Some(entry) => {
            let effort_only: Vec<(String, Raw)> = raw_effort
                .iter()
                .filter(|e| !e.is_empty())
                .map(|e| ("effort".to_string(), Raw::Text(e.clone())))
                .collect();
            let effort_only = with_legacy_ultracode(descriptors, effort_only);
            let selected = if descriptors.iter().any(|d| is_select(d, "effort")) {
                let live_canonical = raw(&effort_only, "effort").and_then(|v| match v {
                    Raw::Text(t) if CLAUDE_EFFORT_LEVELS.contains(&t.as_str()) => Some(t.clone()),
                    _ => None,
                });
                live_canonical.or_else(|| select_value(descriptors, &effort_only, "effort"))
            } else {
                None
            };
            selected.and_then(|effort| match entry.effort_map.get(&effort) {
                Some(mapped) => mapped.as_str().map(str::to_owned),
                None => Some(effort),
            })
        }
    };
    let mut settings = Vec::new();
    // v1: thinking only for an unlisted model or one whose catalog entry offers it.
    let thinking_model = entry.or_else(|| {
        let lower = model.to_ascii_lowercase();
        lower
            .strip_suffix("[1m]")
            .and_then(|base| resolve(&model[..base.len()]))
            // Its Bedrock, Vertex or dated name.
            .or_else(|| resolve(&crate::model_infer::canonical_first_party_slug(&lower)))
    });
    let offers_thinking =
        thinking_model.is_none_or(|m| m.descriptors.iter().any(|d| is_boolean(d, "thinking")));
    if offers_thinking && let Some(Raw::Flag(value)) = raw(&original, "thinking") {
        settings.push(("alwaysThinkingEnabled".to_string(), *value));
    }
    if descriptors.iter().any(|d| is_boolean(d, "fastMode")) {
        let value = match raw(&original, "fastMode") {
            Some(Raw::Flag(value)) => *value,
            _ => false,
        };
        settings.push(("fastMode".to_string(), value));
    } else if let Some(Raw::Flag(value)) = raw(&original, "fastMode") {
        // Preserve an explicit fastMode choice even when the static manifest lacks a fastMode
        // descriptor (an unlisted model, or a manifest model that gained supportsFastMode live).
        settings.push(("fastMode".to_string(), *value));
    }
    if let Some(value) = flag_value(descriptors, &selections, "ultracode") {
        settings.push(("ultracode".to_string(), value));
    } else if unlisted_claude {
        if let Some(Raw::Flag(value)) = raw(&original, "ultracode") {
            settings.push(("ultracode".to_string(), *value));
        } else if legacy_ultracode_effort {
            settings.push(("ultracode".to_string(), true));
        }
    }
    // v1 resolveClaudeCatalogApiModelId (ClaudeModelCatalog.ts:517-534).
    let slug = entry
        .map(|e| e.slug.clone())
        .unwrap_or_else(|| model.to_string());
    let mut api_model_id = slug.clone();
    if let Some(entry) = entry {
        for (option_id, suffixes) in &entry.model_suffixes {
            if let Some(value) = select_value(descriptors, &selections, option_id)
                && let Some(suffix) = suffixes.get(&value).and_then(Value::as_str)
            {
                api_model_id = format!("{slug}{suffix}");
                break;
            }
        }
    } else if unlisted_claude
        && let Some(Raw::Text(window)) = raw(&original, "contextWindow")
        && window.eq_ignore_ascii_case("1m")
        && !crate::model_infer::has_explicit_1m_suffix(&api_model_id)
    {
        api_model_id = format!("{slug}[1m]");
    }
    // v1 resolvePromptInjectedEffort (model.ts:565-578).
    let prompt_effort = raw_effort.filter(|effort| {
        !effort.is_empty()
            && (descriptors.iter().any(|d| {
                d.get("type").and_then(Value::as_str) == Some("select")
                    && d.get("promptInjectedValues")
                        .and_then(Value::as_array)
                        .is_some_and(|values| values.iter().any(|v| v.as_str() == Some(effort)))
            }) || (unlisted_claude && effort == "ultrathink"))
    });
    Compiled {
        api_model_id,
        effort,
        prompt_effort,
        settings,
        mandatory_thinking: !offers_thinking,
    }
}

/// v1 `applyClaudePromptEffortPrefix` (model.ts:580-597): Ultrathink rides on the prompt; a
/// slash command is left alone so Claude still runs it.
pub fn apply_prompt_effort(text: &str, effort: Option<&str>) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() || effort != Some("ultrathink") || is_slash_command(trimmed) {
        return trimmed.to_string();
    }
    if trimmed.starts_with("Ultrathink:") {
        return trimmed.to_string();
    }
    format!("Ultrathink:\n{trimmed}")
}

/// v1 `/^\/[^\s/]+(?:\s|$)/u`.
pub(crate) fn is_slash_command(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('/') else {
        return false;
    };
    let name: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
    !name.is_empty() && !name.contains('/')
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{ProviderInstanceId, ProviderOptionSelection};

    fn text(id: &str, value: &str) -> ProviderOptionSelection {
        ProviderOptionSelection {
            id: id.into(),
            value: ProviderOptionSelectionValue::Text(value.into()),
        }
    }

    fn flag(id: &str, value: bool) -> ProviderOptionSelection {
        ProviderOptionSelection {
            id: id.into(),
            value: ProviderOptionSelectionValue::Flag(value),
        }
    }

    fn selection(model: &str, options: Vec<ProviderOptionSelection>) -> ModelSelection {
        ModelSelection {
            instance_id: ProviderInstanceId::new("claude_test"),
            model: model.into(),
            options: Some(options),
        }
    }

    fn setting(compiled: &Compiled, key: &str) -> Option<bool> {
        compiled
            .settings
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| *v)
    }

    // The cases of v1 apps/server/src/claudeModelOptions.test.ts (916b5ccc1b2) on the bundled
    // catalog; v1's custom-model catalog case is not ported (no scoped catalog here).

    #[test]
    fn compiles_context_effort_and_settings_together() {
        let compiled = compile(&selection(
            "claude-opus-4-6",
            vec![
                text("contextWindow", "1m"),
                text("effort", "max"),
                flag("fastMode", true),
            ],
        ));
        assert_eq!(compiled.api_model_id, "claude-opus-4-6[1m]");
        assert_eq!(compiled.effort.as_deref(), Some("max"));
        assert_eq!(setting(&compiled, "fastMode"), Some(true));
    }

    #[test]
    fn runs_ultracode_at_the_chosen_effort_and_reads_the_old_ultracode_effort_as_xhigh() {
        let both = compile(&selection(
            "claude-opus-5-5",
            vec![text("effort", "high"), flag("ultracode", true)],
        ));
        assert_eq!(both.effort.as_deref(), Some("high"));
        assert_eq!(setting(&both, "ultracode"), Some(true));
        let legacy = compile(&selection(
            "claude-opus-5-5",
            vec![text("effort", "ultracode")],
        ));
        assert_eq!(legacy.effort.as_deref(), Some("xhigh"));
        assert_eq!(setting(&legacy, "ultracode"), Some(true));
        let turned_off = compile(&selection(
            "claude-opus-5-5",
            vec![text("effort", "ultracode"), flag("ultracode", false)],
        ));
        assert_eq!(turned_off.effort.as_deref(), Some("xhigh"));
        assert_eq!(setting(&turned_off, "ultracode"), Some(false));
        let plain = compile(&selection("claude-opus-5-5", vec![text("effort", "high")]));
        assert_eq!(setting(&plain, "ultracode"), None);
    }

    #[test]
    fn uses_the_model_default_effort_alongside_prompt_injected_effort() {
        let compiled = compile(&selection(
            "claude-sonnet-4-6",
            vec![text("effort", "ultrathink")],
        ));
        assert_eq!(compiled.effort.as_deref(), Some("high"));
        assert_eq!(compiled.prompt_effort.as_deref(), Some("ultrathink"));
    }

    #[test]
    fn keeps_explicit_effort_for_models_missing_from_the_local_catalog() {
        let explicit = compile(&selection(
            "claude-pool-model-not-in-catalog",
            vec![text("effort", "max")],
        ));
        assert_eq!(explicit.effort.as_deref(), Some("max"));
        let none = compile(&selection("claude-pool-model-not-in-catalog", vec![]));
        assert_eq!(none.effort, None);
    }

    #[test]
    fn enables_ultracode_with_the_selected_effort_on_sonnet_and_haiku_5_5() {
        for model in ["claude-sonnet-5-5", "claude-haiku-5-5"] {
            let compiled = compile(&selection(
                model,
                vec![text("effort", "high"), flag("ultracode", true)],
            ));
            assert_eq!(compiled.effort.as_deref(), Some("high"), "{model}");
            assert_eq!(setting(&compiled, "ultracode"), Some(true), "{model}");
        }
    }

    #[test]
    fn keeps_explicit_thinking_for_an_unlisted_claude_route() {
        for model in ["gateway-route", "gateway-route[1m]"] {
            for value in [true, false] {
                let compiled = compile(&selection(model, vec![flag("thinking", value)]));
                assert_eq!(compiled.api_model_id, model);
                assert_eq!(setting(&compiled, "alwaysThinkingEnabled"), Some(value));
            }
            let none = compile(&selection(model, vec![]));
            assert_eq!(setting(&none, "alwaysThinkingEnabled"), None);
        }
    }

    #[test]
    fn omits_the_thinking_choice_when_the_catalog_model_does_not_support_it() {
        for model in ["claude-opus-5-5", "claude-opus-5-5[1m]"] {
            let compiled = compile(&selection(model, vec![flag("thinking", false)]));
            assert_eq!(setting(&compiled, "alwaysThinkingEnabled"), None, "{model}");
        }
    }

    #[test]
    fn maps_efforts_the_cli_rejects_through_the_catalog_effort_map() {
        // opus-4-7 supports native xhigh (claude 2.1.358); sonnet-4-6 runs max as high (manifest effortMap).
        let opus = compile(&selection("claude-opus-4-7", vec![text("effort", "xhigh")]));
        assert_eq!(opus.effort.as_deref(), Some("xhigh"));
        let sonnet = compile(&selection("claude-sonnet-4-6", vec![text("effort", "max")]));
        assert_eq!(sonnet.effort.as_deref(), Some("high"));
        // An alias resolves to its catalog model.
        assert_eq!(
            compile(&selection("opus", vec![])).api_model_id,
            "claude-opus-5-6"
        );
        assert_eq!(
            compile(&selection("sonnet", vec![])).api_model_id,
            "claude-sonnet-5-6"
        );
    }

    #[test]
    fn compiles_unlisted_future_claude_models_with_explicit_options_and_1m_suffix() {
        let future = compile(&selection(
            "claude-opus-6-0",
            vec![
                text("effort", "ultracode"),
                text("contextWindow", "1m"),
                flag("fastMode", true),
            ],
        ));
        assert_eq!(future.api_model_id, "claude-opus-6-0[1m]");
        assert_eq!(future.effort.as_deref(), Some("xhigh"));
        assert_eq!(setting(&future, "ultracode"), Some(true));
        assert_eq!(setting(&future, "fastMode"), Some(true));

        let ultrathink = compile(&selection(
            "claude-sonnet-6-0",
            vec![text("effort", "ultrathink")],
        ));
        assert_eq!(ultrathink.api_model_id, "claude-sonnet-6-0");
        assert_eq!(ultrathink.effort, None);
        assert_eq!(ultrathink.prompt_effort.as_deref(), Some("ultrathink"));
    }

    #[test]
    fn ultrathink_rides_on_the_prompt_but_never_on_a_slash_command() {
        assert_eq!(
            apply_prompt_effort("  fix it ", Some("ultrathink")),
            "Ultrathink:\nfix it"
        );
        assert_eq!(
            apply_prompt_effort("/compact now", Some("ultrathink")),
            "/compact now"
        );
        assert_eq!(
            apply_prompt_effort("Ultrathink: already", Some("ultrathink")),
            "Ultrathink: already"
        );
        assert_eq!(
            apply_prompt_effort("/a/b path", Some("ultrathink")),
            "Ultrathink:\n/a/b path"
        );
        assert_eq!(apply_prompt_effort("plain", None), "plain");
    }

    #[test]
    fn compiles_live_expanded_effort_fast_mode_and_native_opus_4_7_xhigh() {
        // Opus 4.7 supports native xhigh on claude 2.1.358 (stale xhigh->max remap removed).
        let opus47 = compile(&selection("claude-opus-4-7", vec![text("effort", "xhigh")]));
        assert_eq!(opus47.effort.as_deref(), Some("xhigh"));

        // Manifest model gaining fastMode live still compiles an explicit fastMode selection.
        let opus56_fast = compile(&selection(
            "claude-opus-5-6",
            vec![text("effort", "high"), flag("fastMode", true)],
        ));
        assert_eq!(setting(&opus56_fast, "fastMode"), Some(true));
        // Offline default (no fastMode selected) still emits no fastMode setting on opus-5-6.
        let opus56_default = compile(&selection("claude-opus-5-6", vec![text("effort", "high")]));
        assert_eq!(setting(&opus56_default, "fastMode"), None);

        // Manifest model gaining a canonical effort level live (e.g. opus-4-6 + xhigh) compiles it.
        let opus46_xhigh = compile(&selection("claude-opus-4-6", vec![text("effort", "xhigh")]));
        assert_eq!(opus46_xhigh.effort.as_deref(), Some("xhigh"));

        // Non-adaptive manifest models without promptInjectedValues never prompt-inject ultrathink.
        let opus45_ut = compile(&selection(
            "claude-opus-4-5",
            vec![text("effort", "ultrathink")],
        ));
        assert_eq!(opus45_ut.prompt_effort, None);
    }
}
