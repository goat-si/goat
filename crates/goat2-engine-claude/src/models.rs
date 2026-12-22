//! Live `supportedModels` merging and Bedrock / Vertex wire-model routing for Claude Code.
//!
//! Ported from GOAT v1 (`origin/dev` `916b5ccc1b2`):
//! - `apps/server/src/provider/ClaudeModelCatalog.ts:169-219` (`stripClaudeBackendDecoration`,
//!   `withClaudeCodeModelRoutes`, `resolveClaudeReportedModelSlug`)
//! - `apps/server/src/provider/ClaudeReportedModels.ts:1-81` (`claudeReportedModels`)

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use goat2_contracts::ServerProviderModel;
use serde_json::Value;

use crate::model_infer::{
    build_reported_model_capabilities, canonical_first_party_slug, display_name_for_reported,
    is_claude_family_alias, is_claude_family_slug, reconcile_live_catalog,
};

/// One model entry reported by Claude Code's `initialize` control response (`init.models`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportedClaudeModel {
    pub value: String,
    pub display_name: Option<String>,
    pub resolved_model: Option<String>,
    pub supports_effort: Option<bool>,
    pub supported_effort_levels: Vec<String>,
    pub supports_fast_mode: Option<bool>,
    pub supports_adaptive_thinking: Option<bool>,
    pub supports_thinking_off: Option<bool>,
    pub overflow: Option<bool>,
}

/// Parse `models` from a Claude `initialize` control response.
pub fn parse_reported_models(init_response: &Value) -> Vec<ReportedClaudeModel> {
    let Some(entries) = init_response.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let obj = entry.as_object()?;
            let value = obj.get("value")?.as_str()?.trim();
            if value.is_empty() {
                return None;
            }
            let display_name = obj
                .get("displayName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let resolved_model = obj
                .get("resolvedModel")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let supports_effort = obj.get("supportsEffort").and_then(Value::as_bool);
            let supported_effort_levels = obj
                .get("supportedEffortLevels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let supports_fast_mode = obj.get("supportsFastMode").and_then(Value::as_bool);
            let supports_adaptive_thinking =
                obj.get("supportsAdaptiveThinking").and_then(Value::as_bool);
            let supports_thinking_off = obj.get("supportsThinkingOff").and_then(Value::as_bool);
            let overflow = obj.get("overflow").and_then(Value::as_bool);
            Some(ReportedClaudeModel {
                value: value.to_owned(),
                display_name,
                resolved_model,
                supports_effort,
                supported_effort_levels,
                supports_fast_mode,
                supports_adaptive_thinking,
                supports_thinking_off,
                overflow,
            })
        })
        .collect()
}

/// Strip a trailing `[...]` context window suffix (e.g. `[1m]`), matching v1
/// `stripClaudeContextWindowSuffix` (`ClaudeReportedModels.ts:16-18`, `/\[[^\]]*\]$/`).
pub fn strip_context_window_suffix(value: &str) -> &str {
    let trimmed = value.trim();
    if let Some(open) = trimmed.rfind('[')
        && trimmed.ends_with(']')
        && !trimmed[open + 1..trimmed.len() - 1].contains(']')
    {
        return trimmed[..open].trim();
    }
    trimmed
}

/// Split a trailing `[1m]` suffix case-insensitively, returning `(base, suffix)`.
fn split_1m_suffix(value: &str) -> (&str, &str) {
    let trimmed = value.trim();
    if trimmed.len() >= 4 && trimmed[trimmed.len() - 4..].eq_ignore_ascii_case("[1m]") {
        (&trimmed[..trimmed.len() - 4], &trimmed[trimmed.len() - 4..])
    } else {
        (trimmed, "")
    }
}

/// Strip cloud backend decoration from a wire model id so Bedrock and Vertex ids match
/// canonical first-party catalog slugs (v1 `stripClaudeBackendDecoration`,
/// `ClaudeModelCatalog.ts:181-186`):
/// - Bedrock region/vendor prefix: `^(?:[a-z-]+\.)?anthropic\.`
/// - Bedrock version suffix: `-v\d+(?::\d+)?$`
/// - Vertex date/version suffix: `@[^@]*$`
pub fn strip_claude_backend_decoration(wire_model: &str) -> String {
    let mut s = wire_model;

    // 1. Optional `[a-z-]+\.` prefix followed by `anthropic.`
    if let Some(rest) = s.strip_prefix("anthropic.") {
        s = rest;
    } else if let Some((prefix, rest)) = s.split_once(".anthropic.")
        && !prefix.is_empty()
        && prefix.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
    {
        s = rest;
    }

    // 2. Trailing `-v\d+(?::\d+)?$`
    if let Some((head, version)) = s.rsplit_once("-v") {
        let valid_version = match version.split_once(':') {
            Some((major, minor)) => {
                !major.is_empty()
                    && !minor.is_empty()
                    && major.bytes().all(|b| b.is_ascii_digit())
                    && minor.bytes().all(|b| b.is_ascii_digit())
            }
            None => !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit()),
        };
        if valid_version {
            s = head;
        }
    }

    // 3. Trailing `@[^@]*$`
    if let Some((head, _)) = s.rsplit_once('@') {
        s = head;
    }

    s.to_owned()
}

/// Strip a trailing `-YYYYMMDD` date suffix (8 ASCII digits).
pub(crate) fn strip_date_suffix(value: &str) -> &str {
    if let Some((head, tail)) = value.rsplit_once('-')
        && tail.len() == 8
        && tail.bytes().all(|b| b.is_ascii_digit())
    {
        return head;
    }
    value
}

fn find_catalog_model<'a>(
    catalog: &'a [ServerProviderModel],
    slug_or_alias: &str,
) -> Option<&'a ServerProviderModel> {
    let value = slug_or_alias.trim();
    if value.is_empty() {
        return None;
    }
    catalog
        .iter()
        .find(|m| m.slug == value)
        .or_else(|| catalog.iter().find(|m| m.slug.eq_ignore_ascii_case(value)))
        .or_else(|| {
            catalog.iter().find(|m| {
                m.aliases
                    .as_ref()
                    .is_some_and(|aliases| aliases.iter().any(|a| a.eq_ignore_ascii_case(value)))
            })
        })
}

/// Match a reported first-party model id back to a catalog slug (exact, alias, or without
/// trailing `-YYYYMMDD` date suffix), matching v1 `resolveClaudeReportedModelSlug`
/// (`ClaudeModelCatalog.ts:211-219`).
pub fn resolve_reported_model_slug<'a>(
    catalog: &'a [ServerProviderModel],
    reported: &str,
) -> Option<&'a str> {
    if let Some(model) = find_catalog_model(catalog, reported) {
        return Some(model.slug.as_str());
    }
    let without_date = strip_date_suffix(reported);
    if without_date != reported
        && let Some(model) = find_catalog_model(catalog, without_date)
    {
        return Some(model.slug.as_str());
    }
    None
}

/// Build a canonical-slug -> wire-model route map for Bedrock / Vertex backends, matching v1
/// `withClaudeCodeModelRoutes` (`ClaudeModelCatalog.ts:189-207`).
///
/// Only entries whose wire model carries backend decoration (i.e. `strip_claude_backend_decoration`
/// changes it) and resolves to a catalog model produce a route. First-party ids stay unrouted.
pub fn claude_model_routes(
    catalog: &[ServerProviderModel],
    reported: &[ReportedClaudeModel],
) -> BTreeMap<String, String> {
    let mut routes = BTreeMap::new();
    for info in reported {
        let value = info.value.trim();
        if value.is_empty() || value == "default" {
            continue;
        }
        let wire_raw = info
            .resolved_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(value);
        let (wire_model, _) = split_1m_suffix(wire_raw);
        let first_party_id = strip_claude_backend_decoration(wire_model);
        if first_party_id == wire_model {
            continue;
        }
        let Some(slug) = resolve_reported_model_slug(catalog, &first_party_id) else {
            continue;
        };
        let (route_value, _) = split_1m_suffix(value);
        routes
            .entry(slug.to_owned())
            .or_insert_with(|| route_value.to_owned());
    }
    routes
}

/// The reported models that cannot run with thinking off (`supportsThinkingOff: false`), under
/// every lowercase name a session may use for them.
pub fn mandatory_thinking_models(reported: &[ReportedClaudeModel]) -> BTreeSet<String> {
    reported
        .iter()
        .filter(|info| info.supports_thinking_off == Some(false))
        .flat_map(|info| [Some(info.value.as_str()), info.resolved_model.as_deref()])
        .flatten()
        .flat_map(thinking_names)
        .filter(|name| !name.is_empty())
        .collect()
}

/// A model id without its context suffix, and its first-party name, both lowercase.
pub(crate) fn thinking_names(model_id: &str) -> [String; 2] {
    [
        strip_context_window_suffix(model_id).to_ascii_lowercase(),
        canonical_first_party_slug(model_id).to_ascii_lowercase(),
    ]
}

/// Merge live models reported by Claude Code's `initialize` response with the bundled catalog
/// (`manifest_models`), returning `(merged_models, canonical_to_wire_routes)`.
///
/// - Family aliases (`opus`, `sonnet`, `haiku`, `fable`) and `default` whose `resolvedModel`
///   points at a newly released model not in the static manifest are unwrapped so future Claude
///   versions (e.g. `claude-opus-5-6`, `claude-opus-6-0`) appear automatically.
/// - Decorated Bedrock / Vertex models (including newly discovered future models) are normalized
///   to canonical slugs and routed via `routes` computed *after* merging.
/// - Non-catalog / custom gateway models are preserved verbatim with their display name and
///   reported effort capabilities (v1 `ClaudeReportedModels.ts:22-81`).
pub fn merge_reported_models(
    mut catalog: Vec<ServerProviderModel>,
    reported: &[ReportedClaudeModel],
) -> (Vec<ServerProviderModel>, BTreeMap<String, String>) {
    if reported.is_empty() {
        return (catalog, BTreeMap::new());
    }

    // Collect explicit display names from non-alias rows (T3 Code #59315) so an alias row
    // targeting the same model inherits the cleaner picker label.
    let mut preferred_labels: HashMap<String, String> = HashMap::new();
    for info in reported {
        let value = info.value.trim();
        let id = strip_context_window_suffix(value).to_ascii_lowercase();
        let Some(label) = info
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case(value))
        else {
            continue;
        };
        if id == "default" || is_claude_family_alias(&id) {
            continue;
        }
        let canonical = canonical_first_party_slug(value).to_ascii_lowercase();
        preferred_labels
            .entry(canonical)
            .or_insert_with(|| label.to_owned());
        preferred_labels
            .entry(id)
            .or_insert_with(|| label.to_owned());
    }

    let mut known_slugs: HashSet<String> = HashSet::new();
    let mut known_aliases: HashSet<String> = HashSet::new();
    for model in &catalog {
        known_slugs.insert(strip_context_window_suffix(&model.slug).to_ascii_lowercase());
        if let Some(aliases) = &model.aliases {
            for alias in aliases {
                known_aliases.insert(strip_context_window_suffix(alias).to_ascii_lowercase());
            }
        }
    }

    let mut extra_models = Vec::new();
    for info in reported {
        let raw_value = info.value.trim();
        if raw_value.is_empty() {
            continue;
        }
        let value_base = strip_context_window_suffix(raw_value);
        let value_id = value_base.to_ascii_lowercase();
        let resolved_raw = info
            .resolved_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let resolved_base = resolved_raw.map(strip_context_window_suffix);
        let resolved_id = resolved_base
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();

        // `default` and bare family aliases (`opus`, `sonnet`, `haiku`, `fable`) never appear as
        // bare alias rows, BUT if their `resolvedModel` names a new model absent from the static
        // catalog (e.g. `claude-opus-6-0` or `global.anthropic.claude-opus-6-0-v1`), unwrap it so
        // the new model enters the catalog automatically.
        let is_alias_or_default = value_id == "default" || is_claude_family_alias(&value_id);
        let target_slug = if is_alias_or_default {
            let Some(resolved) = resolved_raw else {
                continue;
            };
            let canonical = canonical_first_party_slug(resolved);
            let canonical_lower = canonical.to_ascii_lowercase();
            let resolved_matches_catalog = resolve_reported_model_slug(&catalog, &canonical)
                .is_some()
                || resolve_reported_model_slug(&catalog, strip_context_window_suffix(resolved))
                    .is_some()
                || known_slugs.contains(&canonical_lower)
                || known_slugs.contains(&resolved_id);
            if resolved_matches_catalog || canonical.is_empty() {
                continue;
            }
            if is_claude_family_slug(&canonical) {
                canonical
            } else {
                strip_context_window_suffix(resolved).to_owned()
            }
        } else {
            let mut already_known = known_slugs.contains(&value_id)
                || known_aliases.contains(&value_id)
                || (!resolved_id.is_empty()
                    && (known_slugs.contains(&resolved_id)
                        || known_aliases.contains(&resolved_id)));
            if !already_known {
                for candidate in [&value_id, &resolved_id] {
                    if candidate.is_empty() {
                        continue;
                    }
                    let stripped = strip_claude_backend_decoration(candidate);
                    let without_date = strip_date_suffix(&stripped);
                    if resolve_reported_model_slug(&catalog, &stripped).is_some()
                        || known_slugs.contains(&stripped)
                        || known_slugs.contains(without_date)
                    {
                        already_known = true;
                        break;
                    }
                }
            }
            if already_known {
                continue;
            }
            let canonical_from_wire = canonical_first_party_slug(resolved_raw.unwrap_or(raw_value));
            let wire_decorated = strip_claude_backend_decoration(value_base) != value_base
                || resolved_base.is_some_and(|r| strip_claude_backend_decoration(r) != r);
            if wire_decorated && is_claude_family_slug(&canonical_from_wire) {
                canonical_from_wire
            } else {
                raw_value.to_owned()
            }
        };

        let target_key = strip_context_window_suffix(&target_slug).to_ascii_lowercase();
        if !known_slugs.insert(target_key) {
            continue;
        }
        if !is_alias_or_default {
            known_slugs.insert(value_id);
        }
        if !resolved_id.is_empty() {
            known_slugs.insert(resolved_id);
        }

        let name = display_name_for_reported(&target_slug, info, &preferred_labels);
        let capabilities = build_reported_model_capabilities(&target_slug, info);

        extra_models.push(ServerProviderModel {
            slug: target_slug,
            name,
            short_name: None,
            sub_provider: None,
            aliases: None,
            badge: None,
            is_custom: false,
            is_default: None,
            is_legacy: (info.overflow == Some(true)).then_some(true),
            supports_text_generation: None,
            capabilities: Some(capabilities),
        });
    }

    catalog.extend(extra_models);
    reconcile_live_catalog(&mut catalog, reported);
    // Compute Bedrock / Vertex routes AFTER merging newly discovered models so future
    // cloud-decorated Claude slugs resolve to their actual wire model id.
    let routes = claude_model_routes(&catalog, reported);
    (catalog, routes)
}

/// Resolve a canonical model id (or alias, optionally with `[1m]`) through a per-instance
/// Bedrock / Vertex wire-model route map. Returns the input trimmed when no route applies.
pub fn resolve_routed_model(model_id: &str, routes: &BTreeMap<String, String>) -> String {
    let trimmed = model_id.trim();
    if trimmed.is_empty() || routes.is_empty() {
        return trimmed.to_owned();
    }
    let (base, suffix) = split_1m_suffix(trimmed);
    if let Some(routed) = routes.get(base) {
        return format!("{routed}{suffix}");
    }
    if let Some((_, routed)) = routes.iter().find(|(k, _)| k.eq_ignore_ascii_case(base)) {
        return format!("{routed}{suffix}");
    }
    let catalog = crate::probe::manifest_models(None);
    if let Some(canonical) = find_catalog_model(&catalog, base)
        && let Some(routed) = routes.get(canonical.slug.as_str())
    {
        return format!("{routed}{suffix}");
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::manifest_models;
    use goat2_contracts::ProviderOptionDescriptor;

    #[test]
    fn strip_claude_backend_decoration_matches_bedrock_and_vertex_formats() {
        assert_eq!(
            strip_claude_backend_decoration("us.anthropic.claude-opus-4-6-v1"),
            "claude-opus-4-6"
        );
        assert_eq!(
            strip_claude_backend_decoration("global.anthropic.claude-sonnet-4-6-20250514-v1:0"),
            "claude-sonnet-4-6-20250514"
        );
        assert_eq!(
            strip_claude_backend_decoration("anthropic.claude-haiku-4-5-20251001-v1:0"),
            "claude-haiku-4-5-20251001"
        );
        assert_eq!(
            strip_claude_backend_decoration("claude-opus-4-6@20250514"),
            "claude-opus-4-6"
        );
        assert_eq!(
            strip_claude_backend_decoration("claude-haiku-4-5@20251001"),
            "claude-haiku-4-5"
        );
        assert_eq!(
            strip_claude_backend_decoration("claude-opus-4-6"),
            "claude-opus-4-6"
        );
        assert_eq!(
            strip_claude_backend_decoration("gateway/custom-model"),
            "gateway/custom-model"
        );
    }

    #[test]
    fn claude_model_routes_maps_bedrock_and_vertex_but_leaves_first_party_empty() {
        let catalog = manifest_models(None);

        // Configured Bedrock with family aliases.
        let configured_bedrock = claude_model_routes(
            &catalog,
            &[
                ReportedClaudeModel {
                    value: "default".into(),
                    resolved_model: Some("global.anthropic.claude-opus-5-5".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "sonnet".into(),
                    resolved_model: Some("global.anthropic.claude-sonnet-5-5[1m]".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "opus".into(),
                    resolved_model: Some("global.anthropic.claude-opus-5-5".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "haiku".into(),
                    resolved_model: Some("global.anthropic.claude-haiku-5-5".into()),
                    ..Default::default()
                },
            ],
        );
        assert_eq!(
            resolve_routed_model("claude-haiku-5-5", &configured_bedrock),
            "haiku"
        );
        assert_eq!(
            resolve_routed_model("haiku-5.5", &configured_bedrock),
            "haiku"
        );
        assert_eq!(
            resolve_routed_model("claude-sonnet-5-5", &configured_bedrock),
            "sonnet"
        );
        assert_eq!(
            resolve_routed_model("claude-opus-5-5", &configured_bedrock),
            "opus"
        );
        assert_eq!(
            resolve_routed_model("claude-opus-5", &configured_bedrock),
            "claude-opus-5"
        );

        // Default Bedrock with region/version ids.
        let default_bedrock = claude_model_routes(
            &catalog,
            &[
                ReportedClaudeModel {
                    value: "us.anthropic.claude-opus-4-6-v1".into(),
                    resolved_model: Some("us.anthropic.claude-opus-4-6-v1".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "us.anthropic.claude-opus-4-6-v1[1m]".into(),
                    resolved_model: Some("us.anthropic.claude-opus-4-6-v1[1m]".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "global.anthropic.claude-sonnet-4-6-20250514-v1:0".into(),
                    resolved_model: Some("global.anthropic.claude-sonnet-4-6-20250514-v1:0".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "haiku".into(),
                    resolved_model: Some("us.anthropic.claude-haiku-4-5-20251001-v1:0".into()),
                    ..Default::default()
                },
            ],
        );
        assert_eq!(
            resolve_routed_model("claude-opus-4-6", &default_bedrock),
            "us.anthropic.claude-opus-4-6-v1"
        );
        assert_eq!(
            resolve_routed_model("claude-opus-4-6[1m]", &default_bedrock),
            "us.anthropic.claude-opus-4-6-v1[1m]"
        );
        assert_eq!(
            resolve_routed_model("claude-sonnet-4-6", &default_bedrock),
            "global.anthropic.claude-sonnet-4-6-20250514-v1:0"
        );
        assert_eq!(
            resolve_routed_model("claude-haiku-4-5", &default_bedrock),
            "haiku"
        );

        // Vertex `@date` format.
        let vertex = claude_model_routes(
            &catalog,
            &[
                ReportedClaudeModel {
                    value: "claude-opus-4-6@20250514".into(),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "claude-haiku-4-5@20251001".into(),
                    ..Default::default()
                },
            ],
        );
        assert_eq!(
            resolve_routed_model("claude-opus-4-6", &vertex),
            "claude-opus-4-6@20250514"
        );
        assert_eq!(
            resolve_routed_model("claude-haiku-4-5", &vertex),
            "claude-haiku-4-5@20251001"
        );

        // First-party models need no route overrides.
        let first_party = claude_model_routes(
            &catalog,
            &[
                ReportedClaudeModel {
                    value: "default".into(),
                    resolved_model: Some("claude-opus-5-5".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "opus".into(),
                    resolved_model: Some("claude-opus-5-5".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "haiku".into(),
                    resolved_model: Some("claude-haiku-4-5-20251001".into()),
                    ..Default::default()
                },
            ],
        );
        assert!(first_party.is_empty());
    }

    #[test]
    fn merge_reported_models_dedups_catalog_and_preserves_custom_gateway_models() {
        let base = manifest_models(Some("2.1.332"));
        let base_len = base.len();
        let (merged, routes) = merge_reported_models(
            base,
            &[
                ReportedClaudeModel {
                    value: "default".into(),
                    display_name: Some("Default".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "sonnet".into(),
                    display_name: Some("Sonnet".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "us.anthropic.claude-opus-4-6-v1".into(),
                    display_name: Some("Claude Opus 4.6".into()),
                    resolved_model: Some("us.anthropic.claude-opus-4-6-v1".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "gateway/custom-claude[1m]".into(),
                    display_name: Some("Gateway Custom".into()),
                    supports_effort: Some(true),
                    supported_effort_levels: vec!["low".into(), "xhigh".into()],
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "gateway/custom-claude".into(),
                    display_name: Some("Duplicate Custom".into()),
                    ..Default::default()
                },
            ],
        );
        assert_eq!(merged.len(), base_len + 1);
        assert_eq!(
            routes.get("claude-opus-4-6").map(String::as_str),
            Some("us.anthropic.claude-opus-4-6-v1")
        );
        let custom = merged
            .iter()
            .find(|m| m.slug == "gateway/custom-claude[1m]")
            .expect("custom gateway model preserved verbatim");
        assert_eq!(custom.name, "Gateway Custom");
        let descriptors = custom
            .capabilities
            .as_ref()
            .and_then(|c| c.option_descriptors.as_ref())
            .expect("effort options");
        assert_eq!(descriptors.len(), 1);
        match &descriptors[0] {
            ProviderOptionDescriptor::Select {
                id, label, options, ..
            } => {
                assert_eq!(id, "effort");
                assert_eq!(label, "Reasoning");
                let ids: Vec<(&str, &str, Option<bool>)> = options
                    .iter()
                    .map(|o| (o.id.as_str(), o.label.as_str(), o.is_default))
                    .collect();
                assert_eq!(
                    ids,
                    vec![
                        ("default", "Default", Some(true)),
                        ("low", "Low", None),
                        ("xhigh", "Extra High", None),
                    ]
                );
            }
            other => panic!("expected Select descriptor, got {other:?}"),
        }
    }

    #[test]
    fn merge_unwraps_future_family_alias_models_promotes_default_and_honors_live_flags() {
        let base = manifest_models(Some("2.1.360"));
        let (merged, routes) = merge_reported_models(
            base,
            &[
                ReportedClaudeModel {
                    value: "default".into(),
                    display_name: Some("Default (recommended)".into()),
                    resolved_model: Some("claude-opus-6-0".into()),
                    supports_effort: Some(true),
                    supported_effort_levels: vec![
                        "low".into(),
                        "medium".into(),
                        "high".into(),
                        "xhigh".into(),
                        "max".into(),
                    ],
                    supports_fast_mode: Some(true),
                    supports_adaptive_thinking: Some(true),
                    supports_thinking_off: Some(false),
                    overflow: None,
                },
                ReportedClaudeModel {
                    value: "opus".into(),
                    display_name: Some("Opus 6.0".into()),
                    resolved_model: Some("claude-opus-6-0".into()),
                    supports_effort: Some(true),
                    supported_effort_levels: vec![
                        "low".into(),
                        "medium".into(),
                        "high".into(),
                        "xhigh".into(),
                        "max".into(),
                    ],
                    supports_fast_mode: Some(true),
                    supports_adaptive_thinking: Some(true),
                    supports_thinking_off: Some(false),
                    overflow: None,
                },
                ReportedClaudeModel {
                    value: "sonnet[1m]".into(),
                    display_name: Some("Sonnet 6.0".into()),
                    resolved_model: Some("claude-sonnet-6-0[1m]".into()),
                    supports_effort: Some(true),
                    supported_effort_levels: vec!["low".into(), "medium".into(), "high".into()],
                    supports_fast_mode: Some(false),
                    supports_adaptive_thinking: Some(false),
                    supports_thinking_off: Some(false),
                    overflow: None,
                },
                ReportedClaudeModel {
                    value: "claude-opus-5-6".into(),
                    display_name: Some("Opus 5.6".into()),
                    resolved_model: Some("claude-opus-5-6".into()),
                    overflow: Some(true),
                    ..Default::default()
                },
            ],
        );

        assert!(routes.is_empty(), "first-party ids need no wire routes");
        // Newly discovered claude-opus-6-0 is ranked first and promoted to default.
        assert_eq!(merged[0].slug, "claude-opus-6-0");
        assert_eq!(merged[0].name, "Claude Opus 6.0");
        assert_eq!(merged[0].is_default, Some(true));
        assert_eq!(merged[0].is_legacy, None);
        assert!(
            merged[0]
                .aliases
                .as_deref()
                .is_some_and(|a| a.iter().any(|x| x == "opus"))
        );

        // Capability synthesis: opus-6-0 inherits native 1M context from the 5.5+/5.6 generation
        // even without a [1m] suffix, keeps fastMode=true from CLI, and adds ultrathink.
        let opus6_caps = merged[0].capabilities.as_ref().unwrap();
        assert_eq!(opus6_caps.context_window_tokens, Some(1_000_000));
        assert_eq!(opus6_caps.supports_fast_mode, Some(true));
        assert_eq!(opus6_caps.supports_adaptive_thinking, Some(true));
        assert_eq!(opus6_caps.supports_reasoning, Some(true));

        // sonnet-6-0 carried explicit [1m] and supportsFastMode=false -> 1M context, no fastMode.
        let sonnet6 = merged
            .iter()
            .find(|m| m.slug == "claude-sonnet-6-0")
            .expect("sonnet 6.0 unwrapped from family alias");
        let sonnet6_caps = sonnet6.capabilities.as_ref().unwrap();
        assert_eq!(sonnet6_caps.context_window_tokens, Some(1_000_000));
        assert_eq!(sonnet6_caps.supports_fast_mode, None);

        // Older opus-5-6 and opus-5-5 are marked legacy and no longer default or "opus" alias.
        let opus56 = merged.iter().find(|m| m.slug == "claude-opus-5-6").unwrap();
        assert_eq!(opus56.is_default, None);
        assert_eq!(opus56.is_legacy, Some(true));
        assert!(
            !opus56
                .aliases
                .as_deref()
                .is_some_and(|a| a.iter().any(|x| x == "opus"))
        );
    }

    #[test]
    fn merge_routes_future_bedrock_and_vertex_models_after_adding_canonical_slugs() {
        let base = manifest_models(Some("2.1.360"));
        let (merged, routes) = merge_reported_models(
            base,
            &[
                ReportedClaudeModel {
                    value: "default".into(),
                    resolved_model: Some("global.anthropic.claude-opus-6-0-v1".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "opus".into(),
                    display_name: Some("Opus 6.0".into()),
                    resolved_model: Some("global.anthropic.claude-opus-6-0-v1".into()),
                    supports_effort: Some(true),
                    supported_effort_levels: vec!["low".into(), "high".into()],
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "us.anthropic.claude-sonnet-6-0-20270101-v1:0".into(),
                    display_name: Some("Claude Sonnet 6.0".into()),
                    resolved_model: Some("us.anthropic.claude-sonnet-6-0-20270101-v1:0".into()),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "claude-haiku-6-0@20270101".into(),
                    display_name: Some("Claude Haiku 6.0".into()),
                    ..Default::default()
                },
            ],
        );

        assert!(
            merged
                .iter()
                .any(|m| m.slug == "claude-opus-6-0" && m.is_default == Some(true))
        );
        assert!(merged.iter().any(|m| m.slug == "claude-sonnet-6-0"));
        assert!(merged.iter().any(|m| m.slug == "claude-haiku-6-0"));

        assert_eq!(resolve_routed_model("claude-opus-6-0", &routes), "opus");
        assert_eq!(
            resolve_routed_model("claude-opus-6-0[1m]", &routes),
            "opus[1m]"
        );
        assert_eq!(
            resolve_routed_model("claude-sonnet-6-0", &routes),
            "us.anthropic.claude-sonnet-6-0-20270101-v1:0"
        );
        assert_eq!(
            resolve_routed_model("claude-haiku-6-0", &routes),
            "claude-haiku-6-0@20270101"
        );
    }

    #[test]
    fn explicit_supports_effort_false_overrides_day0_effort_fallback() {
        let base = manifest_models(Some("2.1.360"));
        let (merged, _) = merge_reported_models(
            base,
            &[
                ReportedClaudeModel {
                    value: "claude-opus-6-0".into(),
                    display_name: Some("Opus 6.0".into()),
                    supports_effort: Some(false),
                    ..Default::default()
                },
                ReportedClaudeModel {
                    value: "claude-sonnet-6-0".into(),
                    display_name: Some("Sonnet 6.0".into()),
                    supports_effort: None,
                    ..Default::default()
                },
            ],
        );

        let opus6 = merged.iter().find(|m| m.slug == "claude-opus-6-0").unwrap();
        let opus6_caps = opus6.capabilities.as_ref().unwrap();
        assert_eq!(opus6_caps.supports_reasoning, None);
        assert!(
            !opus6_caps
                .option_descriptors
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(
                    |d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "effort")
                ),
            "explicit supportsEffort=false must suppress Day-0 effort fallback"
        );

        let sonnet6 = merged
            .iter()
            .find(|m| m.slug == "claude-sonnet-6-0")
            .unwrap();
        let sonnet6_caps = sonnet6.capabilities.as_ref().unwrap();
        assert_eq!(sonnet6_caps.supports_reasoning, Some(true));
        assert!(
            sonnet6_caps
                .option_descriptors
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(
                    |d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "effort")
                ),
            "omitted supportsEffort inherits Day-0 adaptive effort fallback"
        );
    }
}
