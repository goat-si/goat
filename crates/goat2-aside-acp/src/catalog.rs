//! Dynamic Aside model catalog, connected provider sources, effort/speed clamping,
//! and ACP `configOptions` / `modes` projection.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::config::UserModelsFile;
use crate::errors::AsideDiagnostic;
use crate::local_models::{LocalAsideModels, PreferredModel};
use crate::usage::AsideUsageSummary;

pub const DEFAULT_MODEL_ID: &str = "default";
pub const ASIDE_NORMAL_MODEL_ID: &str = "aside/normal";
pub const ASIDE_INSTANT_MODEL_ID: &str = "aside/instant";

pub const EFFORT_ULTRABROWSE: &str = "ultrabrowse";
pub const SPEED_STANDARD: &str = "standard";
pub const SPEED_FAST: &str = "fast";
pub const SPEED_ULTRAFAST: &str = "ultrafast";

pub const MODE_GUARD: &str = "guard";
pub const MODE_FULL_ACCESS: &str = "full-access";

pub const ALL_EFFORT_LEVELS: [&str; 8] = [
    "off",
    "minimal",
    "low",
    "medium",
    "high",
    "xhigh",
    "max",
    EFFORT_ULTRABROWSE,
];

/// One connected model source inside Aside (e.g. `Opencodex`, `Aside Free 100%`, `ChatGPT`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideProviderSource {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_percent: Option<u8>,
    pub available: bool,
}

/// One model exposed by Aside through Remote Control or local configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideModelEntry {
    /// Wire value used in ACP `model` config option (e.g. `opencodex/gpt-6.1-terra`, `aside/normal`, `default`).
    pub id: String,
    /// Display name in the model picker.
    pub name: String,
    /// Optional concise label for the composer chip.
    pub short_name: Option<String>,
    /// Underlying Aside provider slug (e.g. `opencodex`, `aside`, `openai-codex`, `anthropic`).
    pub provider: String,
    /// Human label for the connected provider source dropdown (`Opencodex`, `Aside Free`, ...).
    pub source_label: String,
    /// Context window size in tokens when known.
    pub context_window_tokens: Option<u64>,
    /// Supported thinking levels in ascending order (always ends with `ultrabrowse` when supported).
    pub efforts: Vec<String>,
    /// Supported speed tiers (`standard`, optionally `fast`, optionally `ultrafast`).
    pub speeds: Vec<String>,
    /// Whether this model supports `ultrabrowse` proactive browsing mode.
    pub supports_ultrabrowse: bool,
}

/// Combined catalog of connected provider sources and their models.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AsideCatalog {
    pub sources: Vec<AsideProviderSource>,
    pub models: Vec<AsideModelEntry>,
    pub usage: Option<AsideUsageSummary>,
    pub transport_mode: TransportMode,
    /// True when models/auth were verified by Remote Control or a live `aside usage` CLI call.
    pub catalog_verified: bool,
    /// Redacted Remote Control probe error when Remote Control failed and fell back.
    pub remote_error: Option<String>,
    /// Why the Aside CLI did not answer (closed browser, signed out, ...).
    pub diagnostic: Option<AsideDiagnostic>,
    /// The model a new session starts with; the first one when unset or not in the catalog.
    pub preferred: Option<PreferredModel>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TransportMode {
    RemoteControl,
    #[default]
    CliFallback,
}

impl TransportMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RemoteControl => "remote_control",
            Self::CliFallback => "cli_fallback",
        }
    }
}

/// Active per-session configuration options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSelection {
    pub model: String,
    pub effort: String,
    pub speed: String,
    pub mode: String,
}

impl Default for SessionSelection {
    fn default() -> Self {
        Self {
            model: ASIDE_NORMAL_MODEL_ID.to_owned(),
            effort: "high".to_owned(),
            speed: SPEED_STANDARD.to_owned(),
            mode: MODE_FULL_ACCESS.to_owned(),
        }
    }
}

impl AsideCatalog {
    /// Build a fallback catalog from built-in managed Aside models, live `aside usage --json`,
    /// optional user-configured `~/.config/aside-acp/models.toml` (which wins), and the models connected
    /// in Aside on this machine.
    pub fn fallback(
        usage: Option<AsideUsageSummary>,
        user_file: Option<&UserModelsFile>,
        local: LocalAsideModels,
    ) -> Self {
        let mut sources = Vec::new();
        let mut models = Vec::new();
        let mut seen_sources = HashSet::new();
        let mut seen_models = HashSet::new();

        if let Some(user) = user_file {
            for src in &user.sources {
                if seen_sources.insert(src.id.clone()) {
                    sources.push(AsideProviderSource {
                        id: src.id.clone(),
                        label: src.label.clone(),
                        status: src.status.clone(),
                        remaining_percent: None,
                        available: src.available,
                    });
                }
            }
            for entry in &user.models {
                if !seen_models.insert(entry.id.clone()) {
                    continue;
                }
                let provider = entry
                    .provider
                    .clone()
                    .or_else(|| split_provider_model(&entry.id).map(|(p, _)| p.to_owned()))
                    .unwrap_or_else(|| "custom".to_owned());
                let source_label = entry
                    .source_label
                    .clone()
                    .or_else(|| {
                        sources
                            .iter()
                            .find(|s| s.id == provider)
                            .map(|s| s.label.clone())
                    })
                    .unwrap_or_else(|| human_provider_label(&provider, None));
                if seen_sources.insert(provider.clone()) {
                    sources.push(AsideProviderSource {
                        id: provider.clone(),
                        label: source_label.clone(),
                        status: None,
                        remaining_percent: None,
                        available: true,
                    });
                }
                let efforts = normalize_efforts(&entry.efforts, true);
                let speeds = normalize_speeds(&entry.speeds);
                models.push(AsideModelEntry {
                    id: entry.id.clone(),
                    name: entry.name.clone().unwrap_or_else(|| entry.id.clone()),
                    short_name: entry.short_name.clone(),
                    provider,
                    source_label,
                    context_window_tokens: entry.context_window_tokens,
                    efforts,
                    speeds,
                    supports_ultrabrowse: true,
                });
            }
        }

        let first_user_model = models.first().map(|m: &AsideModelEntry| m.id.clone());
        let aside_label = aside_source_label(usage.as_ref());
        // Only models Aside manages: a provider the person connected has another prefix.
        let removed = |id: &str| {
            id.strip_prefix("aside/")
                .is_some_and(|name| local.removed.iter().any(|r| r == id || r == name))
        };
        for mut model in local.models {
            if removed(&model.id) || !seen_models.insert(model.id.clone()) {
                continue;
            }
            if model.provider == "aside" {
                model.source_label = aside_label.clone();
            } else if let Some(source) = sources.iter().find(|s| s.id == model.provider) {
                model.source_label = source.label.clone();
            } else {
                seen_sources.insert(model.provider.clone());
                sources.push(AsideProviderSource {
                    id: model.provider.clone(),
                    label: model.source_label.clone(),
                    status: None,
                    remaining_percent: None,
                    available: true,
                });
            }
            models.push(model);
        }

        let aside_remaining = usage.as_ref().and_then(|u| u.remaining_percent);
        let aside_status = usage.as_ref().and_then(AsideUsageSummary::status_label);
        let is_free = usage
            .as_ref()
            .and_then(|u| u.plan_slug.as_deref())
            .is_some_and(|slug| slug.eq_ignore_ascii_case("free"));

        if seen_sources.insert("aside".to_owned()) {
            sources.push(AsideProviderSource {
                id: "aside".to_owned(),
                label: aside_label.clone(),
                status: aside_status,
                remaining_percent: aside_remaining,
                available: true,
            });
        }

        let normal_speeds = if is_free {
            vec![SPEED_STANDARD.to_owned()]
        } else {
            vec![SPEED_STANDARD.to_owned(), SPEED_FAST.to_owned()]
        };

        let keep_all =
            models.is_empty() && removed(ASIDE_NORMAL_MODEL_ID) && removed(ASIDE_INSTANT_MODEL_ID);
        for builtin in [
            AsideModelEntry {
                id: ASIDE_NORMAL_MODEL_ID.to_owned(),
                name: "Normal".to_owned(),
                short_name: Some("Aside Normal".to_owned()),
                provider: "aside".to_owned(),
                source_label: aside_label.clone(),
                context_window_tokens: Some(200_000),
                efforts: vec![
                    "low".to_owned(),
                    "medium".to_owned(),
                    "high".to_owned(),
                    "max".to_owned(),
                    EFFORT_ULTRABROWSE.to_owned(),
                ],
                speeds: normal_speeds,
                supports_ultrabrowse: true,
            },
            AsideModelEntry {
                id: ASIDE_INSTANT_MODEL_ID.to_owned(),
                name: "Instant".to_owned(),
                short_name: Some("Aside Instant".to_owned()),
                provider: "aside".to_owned(),
                source_label: aside_label,
                context_window_tokens: Some(200_000),
                efforts: vec!["off".to_owned(), "low".to_owned(), "medium".to_owned()],
                speeds: vec![SPEED_STANDARD.to_owned()],
                supports_ultrabrowse: false,
            },
        ] {
            if (keep_all || !removed(&builtin.id)) && seen_models.insert(builtin.id.clone()) {
                models.push(builtin);
            }
        }

        let preferred = local
            .default_model
            .filter(|default| models.iter().any(|m| m.id == default.id))
            .unwrap_or_else(|| PreferredModel {
                id: first_user_model.unwrap_or_else(|| ASIDE_NORMAL_MODEL_ID.to_owned()),
                ..PreferredModel::default()
            });
        let catalog_verified = usage.is_some();
        Self {
            sources,
            models,
            usage,
            transport_mode: TransportMode::CliFallback,
            catalog_verified,
            remote_error: None,
            diagnostic: None,
            preferred: Some(preferred),
        }
    }

    /// Build a live catalog from Remote Control `models.listAvailable` plus `/billing/v2/subscription`.
    pub fn from_remote_models(remote_models: &[Value], usage: Option<AsideUsageSummary>) -> Self {
        let mut by_provider: BTreeMap<String, Vec<AsideModelEntry>> = BTreeMap::new();
        let mut provider_order: Vec<String> = Vec::new();
        let mut seen_ids = HashSet::new();

        for raw in remote_models {
            let Some(model_id) = raw
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(provider) = raw
                .get("provider")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(full_id) =
                wire_model_id(provider, model_id).filter(|id| seen_ids.insert(id.clone()))
            else {
                continue;
            };
            let source_label = human_provider_label(provider, usage.as_ref());
            let name = raw
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(model_id)
                .to_owned();
            let short_name = Some(short_model_label(provider, model_id, &name));
            let context_window_tokens = raw.get("contextWindow").and_then(Value::as_u64);

            let mut efforts: Vec<String> = raw
                .get("availableThinkingLevels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let reasoning = raw
                .get("reasoning")
                .and_then(Value::as_bool)
                .unwrap_or(!efforts.is_empty());
            if reasoning && efforts.is_empty() {
                efforts = vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()];
            }
            let supports_ultrabrowse =
                reasoning && !full_id.eq_ignore_ascii_case(ASIDE_INSTANT_MODEL_ID);
            if supports_ultrabrowse && !efforts.iter().any(|e| e == EFFORT_ULTRABROWSE) {
                efforts.push(EFFORT_ULTRABROWSE.to_owned());
            }
            if efforts.is_empty() {
                efforts.push("off".to_owned());
            }

            let mut speeds = vec![SPEED_STANDARD.to_owned()];
            if raw
                .get("supportsFastMode")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                speeds.push(SPEED_FAST.to_owned());
            }
            if raw
                .get("supportsUltrafastMode")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                speeds.push(SPEED_ULTRAFAST.to_owned());
            }

            if !by_provider.contains_key(provider) {
                provider_order.push(provider.to_owned());
            }
            by_provider
                .entry(provider.to_owned())
                .or_default()
                .push(AsideModelEntry {
                    id: full_id,
                    name,
                    short_name,
                    provider: provider.to_owned(),
                    source_label,
                    context_window_tokens,
                    efforts,
                    speeds,
                    supports_ultrabrowse,
                });
        }

        // Order non-managed connected providers first (matching Aside's picker when custom/OAuth
        // providers are connected), followed by Aside's own managed tier.
        provider_order.sort_by_key(|p| if p == "aside" { 1 } else { 0 });

        let mut sources = Vec::new();
        let mut models = Vec::new();
        for provider in provider_order {
            let label = human_provider_label(&provider, usage.as_ref());
            let own_usage = usage.as_ref().filter(|_| provider == "aside");
            let remaining = own_usage.and_then(|u| u.remaining_percent);
            sources.push(AsideProviderSource {
                id: provider.clone(),
                label,
                status: own_usage.and_then(AsideUsageSummary::status_label),
                remaining_percent: remaining,
                available: true,
            });
            if let Some(mut list) = by_provider.remove(&provider) {
                models.append(&mut list);
            }
        }

        if models.is_empty() {
            let mut fallback = Self::fallback(usage, None, LocalAsideModels::default());
            fallback.transport_mode = TransportMode::RemoteControl;
            fallback.catalog_verified = false;
            fallback.remote_error =
                Some("Aside Remote Control returned no usable models.".to_owned());
            return fallback;
        }

        Self {
            sources,
            models,
            usage,
            transport_mode: TransportMode::RemoteControl,
            catalog_verified: true,
            remote_error: None,
            diagnostic: None,
            preferred: None,
        }
    }

    pub fn find_model(&self, id: &str) -> Option<&AsideModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }

    pub fn default_selection(&self) -> SessionSelection {
        let preferred = self
            .preferred
            .clone()
            .filter(|p| self.find_model(&p.id).is_some())
            .or_else(|| {
                self.models.first().map(|m| PreferredModel {
                    id: m.id.clone(),
                    ..PreferredModel::default()
                })
            })
            .unwrap_or_else(|| PreferredModel {
                id: DEFAULT_MODEL_ID.to_owned(),
                ..PreferredModel::default()
            });
        let mut sel = SessionSelection {
            model: preferred.id,
            effort: preferred.effort.unwrap_or_else(|| "high".to_owned()),
            speed: preferred.speed.unwrap_or_else(|| SPEED_STANDARD.to_owned()),
            mode: MODE_FULL_ACCESS.to_owned(),
        };
        self.clamp_selection(&mut sel);
        sel
    }

    /// Clamp effort and speed to the active model's advertised capabilities.
    pub fn clamp_selection(&self, sel: &mut SessionSelection) {
        if let Some(model) = self.find_model(&sel.model) {
            sel.effort = clamp_effort(&sel.effort, &model.efforts);
            sel.speed = clamp_speed(&sel.speed, &model.speeds);
        } else {
            if !ALL_EFFORT_LEVELS.contains(&sel.effort.as_str()) {
                sel.effort = "high".to_owned();
            }
            if !matches!(
                sel.speed.as_str(),
                SPEED_STANDARD | SPEED_FAST | SPEED_ULTRAFAST
            ) {
                sel.speed = SPEED_STANDARD.to_owned();
            }
        }
        if sel.mode != MODE_GUARD && sel.mode != MODE_FULL_ACCESS {
            sel.mode = MODE_FULL_ACCESS.to_owned();
        }
    }

    /// Build the ACP `configOptions` array reflecting the catalog and current session selection.
    pub fn build_config_options(&self, sel: &SessionSelection) -> Vec<Value> {
        let mut grouped: BTreeMap<String, Vec<&AsideModelEntry>> = BTreeMap::new();
        let mut group_order: Vec<String> = Vec::new();
        for model in &self.models {
            if !grouped.contains_key(&model.source_label) {
                group_order.push(model.source_label.clone());
            }
            grouped
                .entry(model.source_label.clone())
                .or_default()
                .push(model);
        }

        let model_groups: Vec<Value> = group_order
            .into_iter()
            .filter_map(|group_name| {
                let entries = grouped.remove(&group_name)?;
                let options: Vec<Value> = entries
                    .into_iter()
                    .map(|m| {
                        let mut meta = Map::new();
                        meta.insert("subProvider".to_owned(), json!(m.source_label));
                        meta.insert("sourceId".to_owned(), json!(m.provider));
                        if let Some(short) = &m.short_name {
                            meta.insert("shortName".to_owned(), json!(short));
                        }
                        if let Some(ctx) = m.context_window_tokens {
                            meta.insert("contextWindowTokens".to_owned(), json!(ctx));
                        }
                        meta.insert("reasoningEfforts".to_owned(), json!(m.efforts));
                        meta.insert("speeds".to_owned(), json!(m.speeds));
                        json!({
                            "value": m.id,
                            "name": m.name,
                            "_meta": meta,
                        })
                    })
                    .collect();
                Some(json!({
                    "group": group_name,
                    "name": group_name,
                    "options": options,
                }))
            })
            .collect();

        let current_model = self.find_model(&sel.model);
        let efforts: Vec<String> = current_model
            .map(|m| m.efforts.clone())
            .unwrap_or_else(|| ALL_EFFORT_LEVELS.iter().map(|s| (*s).to_owned()).collect());
        let speeds: Vec<String> = current_model
            .map(|m| m.speeds.clone())
            .unwrap_or_else(|| vec![SPEED_STANDARD.to_owned(), SPEED_FAST.to_owned()]);

        let effort_options: Vec<Value> = efforts
            .iter()
            .map(|level| {
                json!({
                    "value": level,
                    "name": effort_label(level),
                    "description": effort_description(level),
                })
            })
            .collect();

        let speed_options: Vec<Value> = speeds
            .iter()
            .map(|tier| {
                json!({
                    "value": tier,
                    "name": speed_label(tier),
                    "description": speed_description(tier),
                })
            })
            .collect();

        let mut model_meta = Map::new();
        model_meta.insert("providerSources".to_owned(), json!(self.sources));
        model_meta.insert("transport".to_owned(), json!(self.transport_mode.as_str()));
        model_meta.insert("catalogVerified".to_owned(), json!(self.catalog_verified));
        if let Some(err) = &self.remote_error {
            model_meta.insert("remoteError".to_owned(), json!(err));
        }
        if let Some(diagnostic) = &self.diagnostic {
            model_meta.insert("diagnostic".to_owned(), json!(diagnostic));
        }
        if let Some(usage) = &self.usage {
            model_meta.insert("usage".to_owned(), json!(usage));
        }

        let mut out = vec![
            json!({
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": sel.model,
                "options": model_groups,
                "_meta": model_meta,
            }),
            json!({
                "id": "thought_level",
                "name": "Thinking",
                "category": "thought_level",
                "type": "select",
                "currentValue": sel.effort,
                "options": effort_options,
            }),
        ];

        if speed_options.len() > 1 {
            out.push(json!({
                "id": "serviceTier",
                "name": "Speed",
                "category": "speed",
                "type": "select",
                "currentValue": sel.speed,
                "options": speed_options,
            }));
        }

        out.push(json!({
            "id": "mode",
            "name": "Permissions",
            "category": "mode",
            "type": "select",
            "currentValue": sel.mode,
            "options": [
                {
                    "value": MODE_GUARD,
                    "name": "Guard",
                    "description": "Ask before modifying files or running outside the workspace."
                },
                {
                    "value": MODE_FULL_ACCESS,
                    "name": "Full Access",
                    "description": "Allow Aside tools without interactive permission prompts."
                }
            ]
        }));

        out
    }

    /// Build the ACP `modes` object for `session/new` / `session/load`.
    pub fn build_modes(sel: &SessionSelection) -> Value {
        json!({
            "currentModeId": sel.mode,
            "availableModes": [
                {
                    "id": MODE_GUARD,
                    "name": "Guard",
                    "description": "Ask before accessing files or actions outside the workspace."
                },
                {
                    "id": MODE_FULL_ACCESS,
                    "name": "Full Access",
                    "description": "Run Aside tools with full access."
                }
            ]
        })
    }
}

/// "<provider>/<model>" for a model that may have slashes of its own, or name its provider already.
pub(crate) fn wire_model_id(provider: &str, model_id: &str) -> Option<String> {
    let model = model_id
        .strip_prefix(provider)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(model_id);
    if model.trim_matches('/').trim().is_empty() {
        return None;
    }
    let id = format!("{provider}/{model}");
    split_provider_model(&id).is_some().then_some(id)
}

pub fn split_provider_model(model: &str) -> Option<(&str, &str)> {
    let (provider, rest) = model.split_once('/')?;
    if provider.trim().is_empty() || rest.trim().is_empty() {
        return None;
    }
    Some((provider.trim(), rest.trim()))
}

pub fn clamp_effort(requested: &str, supported: &[String]) -> String {
    if supported.iter().any(|s| s == requested) {
        return requested.to_owned();
    }
    if supported.is_empty() {
        return "high".to_owned();
    }
    let rank = |lvl: &str| {
        ALL_EFFORT_LEVELS
            .iter()
            .position(|&x| x == lvl)
            .unwrap_or(4)
    };
    let target = rank(requested);
    supported
        .iter()
        .min_by_key(|cand| rank(cand).abs_diff(target))
        .cloned()
        .unwrap_or_else(|| supported[0].clone())
}

pub fn clamp_speed(requested: &str, supported: &[String]) -> String {
    let normalized = if requested.eq_ignore_ascii_case("default") {
        SPEED_STANDARD
    } else {
        requested
    };
    if supported.iter().any(|s| s == normalized) {
        return normalized.to_owned();
    }
    if normalized == SPEED_ULTRAFAST && supported.iter().any(|s| s == SPEED_FAST) {
        return SPEED_FAST.to_owned();
    }
    SPEED_STANDARD.to_owned()
}

pub fn effort_label(level: &str) -> &'static str {
    match level {
        "off" => "Off",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "XHigh",
        "max" => "Max",
        EFFORT_ULTRABROWSE => "Ultrabrowse",
        _ => "High",
    }
}

fn effort_description(level: &str) -> &'static str {
    match level {
        "off" => "No extended reasoning",
        "minimal" => "Minimal reasoning",
        "low" => "Fast reasoning",
        "medium" => "Balanced reasoning",
        "high" => "Deep reasoning",
        "xhigh" => "Extra-high reasoning",
        "max" => "Maximum reasoning",
        EFFORT_ULTRABROWSE => "Maximum reasoning with proactive multi-step browsing",
        _ => "Reasoning level",
    }
}

pub fn speed_label(speed: &str) -> &'static str {
    match speed {
        SPEED_FAST => "Fast",
        SPEED_ULTRAFAST => "Ultrafast",
        _ => "Standard",
    }
}

fn speed_description(speed: &str) -> &'static str {
    match speed {
        SPEED_FAST => "Priority inference tier",
        SPEED_ULTRAFAST => "Lowest latency inference tier",
        _ => "Standard inference tier",
    }
}

fn aside_source_label(usage: Option<&AsideUsageSummary>) -> String {
    match usage.and_then(AsideUsageSummary::plan_label) {
        Some(plan) => format!("Aside {plan}"),
        None => "Aside".to_owned(),
    }
}

pub fn human_provider_label(provider: &str, usage: Option<&AsideUsageSummary>) -> String {
    match provider {
        "aside" => aside_source_label(usage),
        "openai-codex" => "ChatGPT".to_owned(),
        "openai" => "OpenAI".to_owned(),
        "anthropic" => "Anthropic".to_owned(),
        "claude-code" => "Claude Code".to_owned(),
        "google" => "Google".to_owned(),
        "opencodex" => "Opencodex".to_owned(),
        "openrouter" => "OpenRouter".to_owned(),
        "ollama" => "Ollama".to_owned(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => "Aside".to_owned(),
            }
        }
    }
}

pub(crate) fn short_model_label(provider: &str, model_id: &str, display_name: &str) -> String {
    if provider == "aside" {
        return format!("Aside {display_name}");
    }
    let stripped = display_name
        .strip_suffix(" (native)")
        .unwrap_or(display_name);
    if !stripped.trim().is_empty() {
        stripped.trim().to_owned()
    } else {
        model_id.to_owned()
    }
}

fn normalize_efforts(efforts: &[String], include_ultrabrowse: bool) -> Vec<String> {
    let mut out: Vec<String> = efforts
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| ALL_EFFORT_LEVELS.contains(&s.as_str()))
        .collect();
    if out.is_empty() {
        out = vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()];
    }
    if include_ultrabrowse && !out.iter().any(|s| s == EFFORT_ULTRABROWSE) {
        out.push(EFFORT_ULTRABROWSE.to_owned());
    }
    out
}

fn normalize_speeds(speeds: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for s in speeds {
        let low = s.trim().to_lowercase();
        let mapped = if low == "default" {
            SPEED_STANDARD.to_owned()
        } else {
            low
        };
        if matches!(
            mapped.as_str(),
            SPEED_STANDARD | SPEED_FAST | SPEED_ULTRAFAST
        ) && !out.contains(&mapped)
        {
            out.push(mapped);
        }
    }
    if out.is_empty() {
        out.push(SPEED_STANDARD.to_owned());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_remote_catalog_with_groups_sources_efforts_and_speeds() {
        let remote = vec![
            json!({
                "id": "gpt-6.1-terra",
                "name": "gpt-6.1-terra (native)",
                "provider": "opencodex",
                "reasoning": true,
                "contextWindow": 400000,
                "availableThinkingLevels": ["low", "medium", "high", "xhigh"],
                "supportsFastMode": true,
                "supportsUltrafastMode": true
            }),
            json!({
                "id": "normal",
                "name": "Normal",
                "provider": "aside",
                "reasoning": true,
                "contextWindow": 200000,
                "availableThinkingLevels": ["low", "medium", "high", "max"],
                "supportsFastMode": false
            }),
        ];
        let usage = Some(AsideUsageSummary {
            plan_slug: Some("free".to_owned()),
            plan_name: Some("Free".to_owned()),
            remaining_percent: Some(100),
            ..AsideUsageSummary::default()
        });
        let catalog = AsideCatalog::from_remote_models(&remote, usage);
        assert_eq!(catalog.sources.len(), 2);
        assert_eq!(catalog.sources[0].label, "Opencodex");
        assert_eq!(catalog.sources[1].label, "Aside Free");
        assert_eq!(catalog.sources[1].remaining_percent, Some(100));

        let sel = catalog.default_selection();
        assert_eq!(sel.model, "opencodex/gpt-6.1-terra");
        let opts = catalog.build_config_options(&sel);
        let model_opt = opts.iter().find(|o| o["id"] == "model").expect("model opt");
        assert_eq!(
            model_opt["_meta"]["providerSources"]
                .as_array()
                .map(Vec::len),
            Some(2)
        );
        let speed_opt = opts
            .iter()
            .find(|o| o["id"] == "serviceTier")
            .expect("serviceTier opt");
        assert_eq!(speed_opt["options"].as_array().map(Vec::len), Some(3));
        let thought_opt = opts
            .iter()
            .find(|o| o["id"] == "thought_level")
            .expect("thought_level opt");
        assert_eq!(
            thought_opt["options"]
                .as_array()
                .and_then(|a| a.last())
                .and_then(|v| v["value"].as_str()),
            Some("ultrabrowse")
        );
    }

    #[test]
    fn a_model_id_with_a_slash_keeps_its_provider() {
        let ids = |provider: &str, id: &str| -> Vec<String> {
            AsideCatalog::from_remote_models(&[json!({"id": id, "provider": provider})], None)
                .models
                .into_iter()
                .map(|m| m.id)
                .collect()
        };
        assert_eq!(
            ids("opencodex", "anthropic/claude-opus-5-6"),
            ["opencodex/anthropic/claude-opus-5-6"]
        );
        assert_eq!(
            ids("opencodex", "opencodex/gpt-6.1-terra"),
            ["opencodex/gpt-6.1-terra"]
        );
        assert_eq!(
            ids("openrouter", "google/gemini-4-neon"),
            ["openrouter/google/gemini-4-neon"]
        );
        // Another provider's name that only starts the same.
        assert_eq!(ids("open", "opencodex/m"), ["open/opencodex/m"]);
        assert_eq!(ids("aside", "aside/normal"), ["aside/normal"]);
    }

    #[test]
    fn clamps_unsupported_effort_and_speed() {
        assert_eq!(
            clamp_effort("xhigh", &["low".to_owned(), "medium".to_owned()]),
            "medium"
        );
        assert_eq!(
            clamp_speed("ultrafast", &["standard".to_owned(), "fast".to_owned()]),
            "fast"
        );
        assert_eq!(clamp_speed("fast", &["standard".to_owned()]), "standard");
    }

    #[test]
    fn fallback_marks_catalog_unverified_without_live_usage() {
        let unverified = AsideCatalog::fallback(None, None, LocalAsideModels::default());
        assert!(!unverified.catalog_verified);
        let sel = unverified.default_selection();
        let opts = unverified.build_config_options(&sel);
        let model_opt = opts.iter().find(|o| o["id"] == "model").unwrap();
        assert_eq!(model_opt["_meta"]["catalogVerified"], json!(false));

        let verified = AsideCatalog::fallback(
            Some(AsideUsageSummary {
                plan_slug: Some("pro".to_owned()),
                plan_name: Some("Pro".to_owned()),
                remaining_percent: Some(80),
                ..AsideUsageSummary::default()
            }),
            None,
            LocalAsideModels::default(),
        );
        assert!(verified.catalog_verified);
        let sel2 = verified.default_selection();
        let opts2 = verified.build_config_options(&sel2);
        let model_opt2 = opts2.iter().find(|o| o["id"] == "model").unwrap();
        assert_eq!(model_opt2["_meta"]["catalogVerified"], json!(true));

        let malformed = AsideCatalog::from_remote_models(
            &[
                json!({"id": "", "provider": ""}),
                json!({"id": "/", "provider": "aside"}),
                json!({"id": "  ", "provider": "opencodex"}),
            ],
            None,
        );
        assert!(!malformed.catalog_verified);
        assert!(malformed.remote_error.is_some());
    }
}
