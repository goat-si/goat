//! Live `supportedModels` merging and Bedrock / Vertex wire-model routing for Claude Code.
//!
//! Ported from GOAT v1 (`origin/dev` `916b5ccc1b2`):
//! - `apps/server/src/provider/ClaudeModelCatalog.ts:169-219` (`stripClaudeBackendDecoration`,
//!   `withClaudeCodeModelRoutes`, `resolveClaudeReportedModelSlug`)
//! - `apps/server/src/provider/ClaudeReportedModels.ts:1-81` (`claudeReportedModels`)

use std::collections::{BTreeMap, HashSet};

use goat2_contracts::{
    ModelCapabilities, ProviderOptionChoice, ProviderOptionDescriptor, ServerProviderModel,
};
use serde_json::Value;

/// One model entry reported by Claude Code's `initialize` control response (`init.models`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportedClaudeModel {
    pub value: String,
    pub display_name: Option<String>,
    pub resolved_model: Option<String>,
    pub supports_effort: bool,
    pub supported_effort_levels: Vec<String>,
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
            let supports_effort = obj
                .get("supportsEffort")
                .and_then(Value::as_bool)
                .unwrap_or(false);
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
            Some(ReportedClaudeModel {
                value: value.to_owned(),
                display_name,
                resolved_model,
                supports_effort,
                supported_effort_levels,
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

fn effort_label(level: &str) -> &str {
    match level {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra High",
        "max" => "Max",
        other => other,
    }
}

/// Merge live models reported by Claude Code's `initialize` response with the bundled catalog
/// (`manifest_models`), returning `(merged_models, canonical_to_wire_routes)`.
///
/// - Decorated Bedrock / Vertex models that correspond to a catalog model are mapped back to the
///   canonical catalog slug via `routes` instead of duplicating the catalog entry.
/// - Non-catalog / custom gateway models are preserved verbatim with their display name and
///   reported effort capabilities (v1 `ClaudeReportedModels.ts:22-81`).
pub fn merge_reported_models(
    mut catalog: Vec<ServerProviderModel>,
    reported: &[ReportedClaudeModel],
) -> (Vec<ServerProviderModel>, BTreeMap<String, String>) {
    if reported.is_empty() {
        return (catalog, BTreeMap::new());
    }
    let routes = claude_model_routes(&catalog, reported);

    let mut known: HashSet<String> = HashSet::new();
    for model in &catalog {
        known.insert(strip_context_window_suffix(&model.slug).to_ascii_lowercase());
        if let Some(aliases) = &model.aliases {
            for alias in aliases {
                known.insert(strip_context_window_suffix(alias).to_ascii_lowercase());
            }
        }
    }

    let mut extra_models = Vec::new();
    for info in reported {
        let slug = info.value.trim();
        // `default` is Claude Code's pointer at its own default model, not a model.
        if slug.is_empty() || slug == "default" {
            continue;
        }
        let value_id = strip_context_window_suffix(slug).to_ascii_lowercase();
        let resolved_id = info
            .resolved_model
            .as_deref()
            .map(|r| strip_context_window_suffix(r).to_ascii_lowercase())
            .unwrap_or_default();

        // Check both raw ids and backend-decorated forms (Bedrock/Vertex) against catalog/known.
        let mut already_known =
            known.contains(&value_id) || (!resolved_id.is_empty() && known.contains(&resolved_id));
        if !already_known {
            for candidate in [&value_id, &resolved_id] {
                if candidate.is_empty() {
                    continue;
                }
                let stripped = strip_claude_backend_decoration(candidate);
                if resolve_reported_model_slug(&catalog, &stripped).is_some()
                    || known.contains(&stripped)
                {
                    already_known = true;
                    break;
                }
            }
        }
        if already_known {
            continue;
        }

        known.insert(value_id);
        if !resolved_id.is_empty() {
            known.insert(resolved_id);
        }

        let option_descriptors = if info.supports_effort && !info.supported_effort_levels.is_empty()
        {
            let mut options = Vec::with_capacity(info.supported_effort_levels.len() + 1);
            options.push(ProviderOptionChoice {
                id: "default".to_owned(),
                label: "Default".to_owned(),
                description: None,
                is_default: Some(true),
            });
            for level in &info.supported_effort_levels {
                if level == "default" {
                    continue;
                }
                options.push(ProviderOptionChoice {
                    id: level.clone(),
                    label: effort_label(level).to_owned(),
                    description: None,
                    is_default: None,
                });
            }
            if options.len() > 1 {
                vec![ProviderOptionDescriptor::Select {
                    id: "effort".to_owned(),
                    label: "Reasoning".to_owned(),
                    description: None,
                    options,
                    current_value: None,
                    prompt_injected_values: None,
                    role: None,
                }]
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        extra_models.push(ServerProviderModel {
            slug: slug.to_owned(),
            name: info
                .display_name
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or(slug)
                .to_owned(),
            short_name: None,
            sub_provider: None,
            aliases: None,
            badge: None,
            is_custom: false,
            is_default: None,
            is_legacy: None,
            supports_text_generation: None,
            capabilities: Some(ModelCapabilities {
                option_descriptors: Some(option_descriptors),
                ..Default::default()
            }),
        });
    }

    catalog.extend(extra_models);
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
                    supports_effort: true,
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
}
