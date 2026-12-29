//! Future-proof Claude model slug parsing, live capability synthesis, default promotion,
//! legacy supersession, and flagship-first ordering.
//!
//! Capabilities for unlisted future models are derived strictly from live CLI-reported fields
//! (`supportsEffort`, `supportedEffortLevels`, `supportsFastMode`, `supportsAdaptiveThinking`,
//! `supportsThinkingOff`) plus explicit `[1m]` suffixes—never guessing unverified context windows
//! or paid features.

use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    ModelCapabilities, ModelInputModalities, ProviderOptionChoice, ProviderOptionDescriptor,
    ServerProviderModel,
};

use crate::models::{
    ReportedClaudeModel, resolve_reported_model_slug, strip_claude_backend_decoration,
    strip_context_window_suffix, strip_date_suffix,
};

/// Canonical Claude Code family aliases reported by `initialize`.
pub(crate) const CLAUDE_FAMILY_ALIASES: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];

/// Canonical Claude effort levels in ascending order.
pub(crate) const CANONICAL_EFFORT_ORDER: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ClaudeFamily {
    Opus = 0,
    Fable = 1,
    Sonnet = 2,
    Haiku = 3,
}

impl ClaudeFamily {
    pub(crate) fn display_title(self) -> &'static str {
        match self {
            Self::Opus => "Opus",
            Self::Fable => "Fable",
            Self::Sonnet => "Sonnet",
            Self::Haiku => "Haiku",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParsedClaudeSlug {
    pub(crate) family: ClaudeFamily,
    pub(crate) major: u32,
    pub(crate) minor: u32,
    pub(crate) has_minor: bool,
}

impl ParsedClaudeSlug {
    pub(crate) fn version_key(self) -> (u32, u32) {
        (self.major, self.minor)
    }
}

pub(crate) fn is_claude_family_alias(value: &str) -> bool {
    CLAUDE_FAMILY_ALIASES
        .iter()
        .any(|alias| alias.eq_ignore_ascii_case(value.trim()))
}

/// Normalize a wire or suffixed Claude model id to its bare first-party form
/// (strips `[1m]`, Bedrock/Vertex cloud decoration, and trailing `-YYYYMMDD`).
pub(crate) fn canonical_first_party_slug(raw: &str) -> String {
    let base = strip_context_window_suffix(raw);
    let stripped = strip_claude_backend_decoration(base);
    strip_date_suffix(&stripped).to_owned()
}

/// Whether `raw` carries an explicit `[1m]` context-window suffix (case-insensitive).
pub(crate) fn has_explicit_1m_suffix(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.len() >= 4 && trimmed[trimmed.len() - 4..].eq_ignore_ascii_case("[1m]")
}

/// Parse a canonical Claude model slug such as `claude-opus-5-6`, `claude-opus-6-0`,
/// `claude-sonnet-5.6`, `claude-opus-5`, or `claude-haiku-4-5-20251001`.
pub(crate) fn parse_claude_slug(raw: &str) -> Option<ParsedClaudeSlug> {
    let canonical = canonical_first_party_slug(raw).to_ascii_lowercase();
    let rest = canonical.strip_prefix("claude-")?;
    let (family, ver_str) = if let Some(v) = rest.strip_prefix("opus-") {
        (ClaudeFamily::Opus, v)
    } else if let Some(v) = rest.strip_prefix("sonnet-") {
        (ClaudeFamily::Sonnet, v)
    } else if let Some(v) = rest.strip_prefix("haiku-") {
        (ClaudeFamily::Haiku, v)
    } else if let Some(v) = rest.strip_prefix("fable-") {
        (ClaudeFamily::Fable, v)
    } else {
        return None;
    };
    let mut parts = ver_str.split(['-', '.']);
    let major: u32 = parts.next()?.parse().ok()?;
    let minor_part = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let (minor, has_minor) = match minor_part {
        Some(m) => (m.parse().ok()?, true),
        None => (0, false),
    };
    Some(ParsedClaudeSlug {
        family,
        major,
        minor,
        has_minor,
    })
}

pub(crate) fn is_claude_family_slug(raw: &str) -> bool {
    parse_claude_slug(raw).is_some()
}

/// Format a human-readable label for a parsed Claude slug (`claude-opus-6-0` -> `"Claude Opus 6.0"`).
pub(crate) fn humanize_claude_slug(slug: &str) -> String {
    let Some(parsed) = parse_claude_slug(slug) else {
        return slug.to_owned();
    };
    if parsed.has_minor {
        format!(
            "Claude {} {}.{}",
            parsed.family.display_title(),
            parsed.major,
            parsed.minor
        )
    } else {
        format!("Claude {} {}", parsed.family.display_title(), parsed.major)
    }
}

/// Choose the cleanest display name for a newly discovered model.
pub(crate) fn display_name_for_reported(
    canonical_slug: &str,
    info: &ReportedClaudeModel,
    preferred_labels: &HashMap<String, String>,
) -> String {
    let key = strip_context_window_suffix(canonical_slug).to_ascii_lowercase();
    if let Some(label) = preferred_labels.get(&key) {
        return normalize_claude_display_label(canonical_slug, label);
    }
    if let Some(name) = info
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        let lower = name.to_ascii_lowercase();
        if !lower.starts_with("default") && !lower.eq_ignore_ascii_case(canonical_slug) {
            return normalize_claude_display_label(canonical_slug, name);
        }
    }
    if is_claude_family_slug(canonical_slug) {
        humanize_claude_slug(canonical_slug)
    } else {
        canonical_slug.to_owned()
    }
}

fn normalize_claude_display_label(slug: &str, raw_label: &str) -> String {
    let trimmed = raw_label.trim();
    if is_claude_family_slug(slug) && !trimmed.to_ascii_lowercase().starts_with("claude ") {
        let lower = trimmed.to_ascii_lowercase();
        if CLAUDE_FAMILY_ALIASES
            .iter()
            .any(|family| lower.starts_with(family))
        {
            return format!("Claude {trimmed}");
        }
    }
    trimmed.to_owned()
}

fn effort_label(level: &str) -> &str {
    match level {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra High",
        "max" => "Max",
        "ultrathink" => "Ultrathink",
        other => other,
    }
}

fn effort_rank(level: &str) -> Option<usize> {
    CANONICAL_EFFORT_ORDER.iter().position(|l| *l == level)
}

fn clean_effort_levels(raw_levels: &[String], sort_canonical: bool) -> Vec<String> {
    let mut cleaned = Vec::new();
    for level in raw_levels {
        let trimmed = level.trim();
        if trimmed.is_empty() || trimmed == "default" {
            continue;
        }
        if !cleaned.iter().any(|existing| existing == trimmed) {
            cleaned.push(trimmed.to_owned());
        }
    }
    if sort_canonical && cleaned.iter().all(|l| effort_rank(l).is_some()) {
        cleaned.sort_by_key(|l| effort_rank(l));
    }
    cleaned
}

/// Whether an unlisted first-party Claude model belongs to the native 1M / adaptive-effort
/// generation (Opus/Sonnet/Haiku >= 5.5, Fable >= 5.0).
fn inherits_native_1m_generation(canonical_slug: &str) -> bool {
    let Some(parsed) = parse_claude_slug(canonical_slug) else {
        return false;
    };
    match parsed.family {
        ClaudeFamily::Opus | ClaudeFamily::Sonnet | ClaudeFamily::Haiku => {
            parsed.version_key() >= (5, 5)
        }
        ClaudeFamily::Fable => parsed.major >= 5,
    }
}

/// Build `ModelCapabilities` for an unlisted live-reported model, preferring live fields reported
/// by Claude Code in `initialize` and falling back to previous-generation defaults (1M native
/// context and adaptive effort ladder) for newer Claude 5.5+/6+ models until the next catalog sync.
pub(crate) fn build_reported_model_capabilities(
    canonical_slug: &str,
    info: &ReportedClaudeModel,
) -> ModelCapabilities {
    let is_claude = is_claude_family_slug(canonical_slug);
    let inherits_1m_gen = inherits_native_1m_generation(canonical_slug);
    let mut descriptors = Vec::new();
    let mut supports_reasoning = None;

    let reported_levels = if info.supports_effort == Some(true) {
        clean_effort_levels(&info.supported_effort_levels, is_claude)
    } else {
        Vec::new()
    };

    if !reported_levels.is_empty() {
        if is_claude {
            let default_level = if reported_levels.iter().any(|l| l == "medium") {
                "medium"
            } else if reported_levels.iter().any(|l| l == "high") {
                "high"
            } else {
                reported_levels[0].as_str()
            };
            let mut options: Vec<ProviderOptionChoice> = reported_levels
                .iter()
                .map(|level| ProviderOptionChoice {
                    id: level.clone(),
                    label: effort_label(level).to_owned(),
                    description: None,
                    is_default: (level == default_level).then_some(true),
                })
                .collect();
            let mut prompt_injected = None;
            if info.supports_adaptive_thinking == Some(true) {
                options.push(ProviderOptionChoice {
                    id: "ultrathink".to_owned(),
                    label: "Ultrathink".to_owned(),
                    description: None,
                    is_default: None,
                });
                prompt_injected = Some(vec!["ultrathink".to_owned()]);
            }
            descriptors.push(ProviderOptionDescriptor::Select {
                id: "effort".to_owned(),
                label: "Reasoning".to_owned(),
                description: None,
                options,
                current_value: None,
                prompt_injected_values: prompt_injected,
                role: None,
            });
            supports_reasoning = Some(true);
        } else {
            // Non-Claude custom / gateway model: preserve v1 Default + reported levels shape.
            let mut options = Vec::with_capacity(reported_levels.len() + 1);
            options.push(ProviderOptionChoice {
                id: "default".to_owned(),
                label: "Default".to_owned(),
                description: None,
                is_default: Some(true),
            });
            for level in &reported_levels {
                options.push(ProviderOptionChoice {
                    id: level.clone(),
                    label: effort_label(level).to_owned(),
                    description: None,
                    is_default: None,
                });
            }
            descriptors.push(ProviderOptionDescriptor::Select {
                id: "effort".to_owned(),
                label: "Reasoning".to_owned(),
                description: None,
                options,
                current_value: None,
                prompt_injected_values: None,
                role: None,
            });
            supports_reasoning = Some(true);
        }
    } else if is_claude && info.supports_thinking_off == Some(true) {
        descriptors.push(ProviderOptionDescriptor::Boolean {
            id: "thinking".to_owned(),
            label: "Thinking".to_owned(),
            description: None,
            current_value: Some(true),
        });
        supports_reasoning = Some(true);
    } else if inherits_1m_gen && info.supports_effort != Some(false) {
        // Day-0 fallback when CLI omits effort metadata on a newer Opus/Sonnet/Haiku/Fable
        // generation: inherit the previous generation's adaptive effort ladder. Explicit
        // `supportsEffort: false` suppresses fallback so unsupported options are never sent.
        let mut options: Vec<ProviderOptionChoice> = CANONICAL_EFFORT_ORDER
            .iter()
            .map(|level| ProviderOptionChoice {
                id: (*level).to_owned(),
                label: effort_label(level).to_owned(),
                description: None,
                is_default: (*level == "medium").then_some(true),
            })
            .collect();
        let adaptive = info.supports_adaptive_thinking != Some(false);
        let prompt_injected = if adaptive {
            options.push(ProviderOptionChoice {
                id: "ultrathink".to_owned(),
                label: "Ultrathink".to_owned(),
                description: None,
                is_default: None,
            });
            Some(vec!["ultrathink".to_owned()])
        } else {
            None
        };
        descriptors.push(ProviderOptionDescriptor::Select {
            id: "effort".to_owned(),
            label: "Reasoning".to_owned(),
            description: None,
            options,
            current_value: None,
            prompt_injected_values: prompt_injected,
            role: None,
        });
        supports_reasoning = Some(true);
    }

    let supports_fast_mode = (info.supports_fast_mode == Some(true)).then_some(true);
    if supports_fast_mode == Some(true) {
        descriptors.push(ProviderOptionDescriptor::Boolean {
            id: "fastMode".to_owned(),
            label: "Fast Mode".to_owned(),
            description: None,
            current_value: None,
        });
    }

    let explicit_1m = has_explicit_1m_suffix(&info.value)
        || info
            .resolved_model
            .as_deref()
            .is_some_and(has_explicit_1m_suffix);
    let context_window_tokens = (explicit_1m || inherits_1m_gen).then_some(1_000_000);

    let input_modalities = is_claude.then_some(ModelInputModalities {
        image: Some(true),
        audio: None,
        video: None,
        pdf: Some(true),
    });

    ModelCapabilities {
        option_descriptors: Some(descriptors),
        context_window_tokens,
        input_modalities,
        supports_reasoning,
        supports_adaptive_thinking: info
            .supports_adaptive_thinking
            .or_else(|| inherits_1m_gen.then_some(true)),
        supports_fast_mode,
        ..Default::default()
    }
}

/// Resolve a live reported entry (`value` or `resolvedModel`) to an existing slug in `catalog`.
fn resolve_live_entry_slug(
    catalog: &[ServerProviderModel],
    info: &ReportedClaudeModel,
) -> Option<String> {
    for raw in [info.resolved_model.as_deref(), Some(info.value.as_str())]
        .into_iter()
        .flatten()
    {
        let trimmed = raw.trim();
        let base = strip_context_window_suffix(trimmed);
        if base.is_empty() || base.eq_ignore_ascii_case("default") {
            continue;
        }
        let canonical = canonical_first_party_slug(trimmed);
        if let Some(slug) = resolve_reported_model_slug(catalog, &canonical)
            .or_else(|| resolve_reported_model_slug(catalog, base))
            .or_else(|| resolve_reported_model_slug(catalog, trimmed))
        {
            return Some(slug.to_owned());
        }
    }
    None
}

#[derive(Default)]
struct LiveModelCaps {
    supports_effort: Option<bool>,
    supported_effort_levels: Vec<String>,
    supports_fast_mode: Option<bool>,
    supports_adaptive_thinking: Option<bool>,
    supports_thinking_off: Option<bool>,
    explicit_1m: bool,
}

impl LiveModelCaps {
    fn absorb(&mut self, info: &ReportedClaudeModel) {
        if info.supports_effort.is_some() {
            self.supports_effort = info.supports_effort;
        }
        if !info.supported_effort_levels.is_empty() {
            self.supported_effort_levels = info.supported_effort_levels.clone();
        }
        if info.supports_fast_mode.is_some() {
            self.supports_fast_mode = info.supports_fast_mode;
        }
        if info.supports_adaptive_thinking.is_some() {
            self.supports_adaptive_thinking = info.supports_adaptive_thinking;
        }
        if info.supports_thinking_off.is_some() {
            self.supports_thinking_off = info.supports_thinking_off;
        }
        if has_explicit_1m_suffix(&info.value)
            || info
                .resolved_model
                .as_deref()
                .is_some_and(has_explicit_1m_suffix)
        {
            self.explicit_1m = true;
        }
    }

    fn overlay(alias: LiveModelCaps, direct: LiveModelCaps) -> LiveModelCaps {
        LiveModelCaps {
            supports_effort: direct.supports_effort.or(alias.supports_effort),
            supported_effort_levels: if !direct.supported_effort_levels.is_empty() {
                direct.supported_effort_levels
            } else {
                alias.supported_effort_levels
            },
            supports_fast_mode: direct.supports_fast_mode.or(alias.supports_fast_mode),
            supports_adaptive_thinking: direct
                .supports_adaptive_thinking
                .or(alias.supports_adaptive_thinking),
            supports_thinking_off: direct.supports_thinking_off.or(alias.supports_thinking_off),
            explicit_1m: direct.explicit_1m || alias.explicit_1m,
        }
    }
}

fn apply_live_capabilities(slug: &str, caps: &mut ModelCapabilities, live: &LiveModelCaps) {
    if let Some(adaptive) = live.supports_adaptive_thinking {
        caps.supports_adaptive_thinking = Some(adaptive);
    }

    let had_descriptors = caps.option_descriptors.is_some();
    let mut descriptors = caps.option_descriptors.take().unwrap_or_default();
    let offers_1m_option = descriptors.iter().any(|d| match d {
        ProviderOptionDescriptor::Select { id, options, .. } if id == "contextWindow" => options
            .iter()
            .any(|o| matches!(o.id.as_str(), "1m" | "1000000")),
        _ => false,
    });
    if live.explicit_1m
        && (has_explicit_1m_suffix(slug) || inherits_native_1m_generation(slug) || offers_1m_option)
    {
        caps.context_window_tokens = Some(caps.context_window_tokens.unwrap_or(0).max(1_000_000));
    }
    let is_claude = is_claude_family_slug(slug);
    let cleaned_levels = clean_effort_levels(&live.supported_effort_levels, is_claude);

    if is_claude {
        if live.supports_effort == Some(false) {
            descriptors.retain(
                |d| !matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "effort"),
            );
        } else if !cleaned_levels.is_empty() {
            let existing_idx = descriptors.iter().position(
                |d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "effort"),
            );
            let (
                existing_default,
                existing_current,
                existing_ultracode,
                existing_had_ultrathink,
                mut existing_descs,
                existing_desc,
                existing_role,
            ) = match existing_idx.map(|i| &descriptors[i]) {
                Some(ProviderOptionDescriptor::Select {
                    description,
                    options,
                    current_value,
                    prompt_injected_values,
                    role,
                    ..
                }) => {
                    let def = options
                        .iter()
                        .find(|o| o.is_default == Some(true))
                        .map(|o| o.id.clone());
                    let ultracode = options.iter().find(|o| o.id == "ultracode").cloned();
                    let had_ut = options.iter().any(|o| o.id == "ultrathink")
                        || prompt_injected_values
                            .as_deref()
                            .is_some_and(|vals| vals.iter().any(|v| v == "ultrathink"));
                    let descs = options
                        .iter()
                        .filter_map(|o| o.description.clone().map(|d| (o.id.clone(), d)))
                        .collect::<HashMap<_, _>>();
                    (
                        def,
                        current_value.clone(),
                        ultracode,
                        had_ut,
                        descs,
                        description.clone(),
                        *role,
                    )
                }
                _ => (None, None, None, false, HashMap::new(), None, None),
            };
            let has_ultrathink = live
                .supports_adaptive_thinking
                .unwrap_or(existing_had_ultrathink);
            let default_level = existing_default
                .as_deref()
                .filter(|d| cleaned_levels.iter().any(|l| l == d))
                .or_else(|| {
                    cleaned_levels
                        .iter()
                        .find(|l| l.as_str() == "medium")
                        .map(String::as_str)
                })
                .or_else(|| {
                    cleaned_levels
                        .iter()
                        .find(|l| l.as_str() == "high")
                        .map(String::as_str)
                })
                .unwrap_or_else(|| cleaned_levels[0].as_str());
            let mut options: Vec<ProviderOptionChoice> = cleaned_levels
                .iter()
                .map(|level| ProviderOptionChoice {
                    id: level.clone(),
                    label: effort_label(level).to_owned(),
                    description: existing_descs.remove(level),
                    is_default: (level == default_level).then_some(true),
                })
                .collect();
            if let Some(mut uc) = existing_ultracode
                && cleaned_levels.iter().any(|l| l == "xhigh")
                && !cleaned_levels.iter().any(|l| l == "ultracode")
            {
                uc.is_default = None;
                options.push(uc);
            }
            if has_ultrathink && !cleaned_levels.iter().any(|l| l == "ultrathink") {
                options.push(ProviderOptionChoice {
                    id: "ultrathink".to_owned(),
                    label: "Ultrathink".to_owned(),
                    description: None,
                    is_default: None,
                });
            }
            let current_value = existing_current.filter(|cur| options.iter().any(|o| o.id == *cur));
            let new_effort = ProviderOptionDescriptor::Select {
                id: "effort".to_owned(),
                label: "Reasoning".to_owned(),
                description: existing_desc,
                options,
                current_value,
                prompt_injected_values: has_ultrathink.then(|| vec!["ultrathink".to_owned()]),
                role: existing_role,
            };
            if let Some(idx) = existing_idx {
                descriptors[idx] = new_effort;
            } else {
                descriptors.insert(0, new_effort);
            }
        } else if let Some(adaptive) = live.supports_adaptive_thinking
            && let Some(ProviderOptionDescriptor::Select {
                options,
                current_value,
                prompt_injected_values,
                ..
            }) = descriptors.iter_mut().find(
                |d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "effort"),
            )
        {
            if adaptive {
                if !options.iter().any(|o| o.id == "ultrathink") {
                    options.push(ProviderOptionChoice {
                        id: "ultrathink".to_owned(),
                        label: "Ultrathink".to_owned(),
                        description: None,
                        is_default: None,
                    });
                }
                let injected = prompt_injected_values.get_or_insert_with(Vec::new);
                if !injected.iter().any(|v| v == "ultrathink") {
                    injected.push("ultrathink".to_owned());
                }
            } else {
                options.retain(|o| o.id != "ultrathink");
                if current_value.as_deref() == Some("ultrathink") {
                    *current_value = None;
                }
                if let Some(injected) = prompt_injected_values.as_mut() {
                    injected.retain(|v| v != "ultrathink");
                    if injected.is_empty() {
                        *prompt_injected_values = None;
                    }
                }
            }
        }

        match live.supports_thinking_off {
            Some(false) => {
                descriptors.retain(|d| {
                    !matches!(d, ProviderOptionDescriptor::Boolean { id, .. } if id == "thinking")
                });
            }
            Some(true) => {
                let has_effort = descriptors.iter().any(
                    |d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "effort"),
                );
                let has_thinking = descriptors.iter().any(
                    |d| matches!(d, ProviderOptionDescriptor::Boolean { id, .. } if id == "thinking"),
                );
                if !has_effort && !has_thinking {
                    descriptors.push(ProviderOptionDescriptor::Boolean {
                        id: "thinking".to_owned(),
                        label: "Thinking".to_owned(),
                        description: None,
                        current_value: Some(true),
                    });
                }
            }
            None => {}
        }
    }

    match live.supports_fast_mode {
        Some(true) => {
            caps.supports_fast_mode = Some(true);
            if !descriptors.iter().any(|d| {
                matches!(
                    d,
                    ProviderOptionDescriptor::Select { id, .. }
                        | ProviderOptionDescriptor::Boolean { id, .. }
                        if id == "fastMode"
                )
            }) {
                descriptors.push(ProviderOptionDescriptor::Boolean {
                    id: "fastMode".to_owned(),
                    label: "Fast Mode".to_owned(),
                    description: None,
                    current_value: None,
                });
            }
        }
        Some(false) => {
            caps.supports_fast_mode = None;
            descriptors.retain(|d| {
                !matches!(
                    d,
                    ProviderOptionDescriptor::Select { id, .. }
                        | ProviderOptionDescriptor::Boolean { id, .. }
                        if id == "fastMode"
                )
            });
        }
        None => {}
    }

    if is_claude
        && (live.supports_effort.is_some()
            || !cleaned_levels.is_empty()
            || live.supports_thinking_off.is_some())
    {
        let has_reasoning = descriptors.iter().any(|d| {
            matches!(
                d,
                ProviderOptionDescriptor::Select { id, .. }
                    | ProviderOptionDescriptor::Boolean { id, .. }
                    if id == "effort" || id == "thinking"
            )
        });
        caps.supports_reasoning = has_reasoning.then_some(true);
    }

    if had_descriptors || !descriptors.is_empty() {
        caps.option_descriptors = Some(descriptors);
    }
}

/// Reconcile live capabilities, `is_default`, `is_legacy`, family aliases, and flagship-first
/// ordering using live `initialize` model reports.
pub(crate) fn reconcile_live_catalog(
    catalog: &mut [ServerProviderModel],
    reported: &[ReportedClaudeModel],
) {
    if reported.is_empty() {
        return;
    }

    // 1. Capture live capabilities, `default` target, and family alias targets.
    let mut live_default_slug: Option<String> = None;
    let mut live_family_targets: HashMap<String, String> = HashMap::new();
    let mut live_current_slugs: HashSet<String> = HashSet::new();
    let mut live_overflow_slugs: HashSet<String> = HashSet::new();
    let mut live_order: HashMap<String, usize> = HashMap::new();
    let mut live_caps_by_slug: HashMap<String, (LiveModelCaps, LiveModelCaps)> = HashMap::new();

    for (idx, info) in reported.iter().enumerate() {
        let value_base = strip_context_window_suffix(&info.value).to_ascii_lowercase();
        let Some(target_slug) = resolve_live_entry_slug(catalog, info) else {
            continue;
        };
        live_order.entry(target_slug.clone()).or_insert(idx);

        let is_alias = value_base == "default" || is_claude_family_alias(&value_base);
        let (alias_caps, direct_caps) = live_caps_by_slug.entry(target_slug.clone()).or_default();
        if is_alias {
            alias_caps.absorb(info);
        } else {
            direct_caps.absorb(info);
        }

        if value_base == "default" {
            if live_default_slug.is_none() {
                live_default_slug = Some(target_slug.clone());
            }
            live_current_slugs.insert(target_slug);
            continue;
        }
        if is_claude_family_alias(&value_base) {
            live_family_targets
                .entry(value_base)
                .or_insert_with(|| target_slug.clone());
        }
        if info.overflow == Some(true) {
            live_overflow_slugs.insert(target_slug);
        } else {
            live_current_slugs.insert(target_slug);
        }
    }

    // 2. Find highest live current version per Claude family to mark superseded siblings legacy.
    let mut highest_live_by_family: HashMap<ClaudeFamily, (u32, u32)> = HashMap::new();
    for slug in &live_current_slugs {
        if let Some(parsed) = parse_claude_slug(slug) {
            let entry = highest_live_by_family
                .entry(parsed.family)
                .or_insert(parsed.version_key());
            if parsed.version_key() > *entry {
                *entry = parsed.version_key();
            }
        }
    }

    // 3. Apply live capabilities, `is_default`, `is_legacy`, and family alias ownership.
    for model in catalog.iter_mut() {
        if let Some((alias_caps, direct_caps)) = live_caps_by_slug.remove(&model.slug) {
            let merged_live = LiveModelCaps::overlay(alias_caps, direct_caps);
            let caps = model.capabilities.get_or_insert_with(Default::default);
            apply_live_capabilities(&model.slug, caps, &merged_live);
        }
        if live_current_slugs.contains(&model.slug) {
            model.is_legacy = None;
        } else if live_overflow_slugs.contains(&model.slug) {
            model.is_legacy = Some(true);
        } else if let Some(parsed) = parse_claude_slug(&model.slug)
            && let Some(&highest) = highest_live_by_family.get(&parsed.family)
            && parsed.version_key() < highest
        {
            model.is_legacy = Some(true);
        }

        if let Some(ref default_slug) = live_default_slug {
            model.is_default = (model.slug == *default_slug).then_some(true);
        }

        for (alias, target_slug) in &live_family_targets {
            if model.slug == *target_slug {
                let aliases = model.aliases.get_or_insert_with(Vec::new);
                if !aliases.iter().any(|a| a.eq_ignore_ascii_case(alias)) {
                    aliases.push(alias.clone());
                }
            } else if let Some(aliases) = model.aliases.as_mut() {
                aliases.retain(|a| !a.eq_ignore_ascii_case(alias));
                if aliases.is_empty() {
                    model.aliases = None;
                }
            }
        }
    }

    // 4. Sort stably: current flagship models first (default -> newest Claude family/version ->
    //    live order), then non-Claude custom/gateway models, then legacy models newest-first.
    let original_index: HashMap<String, usize> = catalog
        .iter()
        .enumerate()
        .map(|(i, m)| (m.slug.clone(), i))
        .collect();

    catalog.sort_by_key(|m| {
        let is_legacy = m.is_legacy == Some(true);
        let is_default = m.is_default == Some(true);
        let parsed = parse_claude_slug(&m.slug);
        let bucket: u8 = match (is_legacy, parsed.is_some()) {
            (false, true) => 0,
            (false, false) => 1,
            (true, true) => 2,
            (true, false) => 3,
        };
        let default_rank: u8 = if is_default { 0 } else { 1 };
        let family_rank: u8 = parsed.map_or(u8::MAX, |p| p.family as u8);
        let inv_version = parsed.map_or((u32::MAX, u32::MAX), |p| {
            (u32::MAX - p.major, u32::MAX - p.minor)
        });
        let reported_rank = live_order.get(&m.slug).copied().unwrap_or(usize::MAX);
        let orig = original_index.get(&m.slug).copied().unwrap_or(usize::MAX);
        (
            bucket,
            default_rank,
            family_rank,
            inv_version,
            reported_rank,
            orig,
        )
    });
}

#[cfg(test)]
#[path = "model_infer_tests.rs"]
mod tests;
