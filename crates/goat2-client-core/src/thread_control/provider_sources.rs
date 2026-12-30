//! Shared multi-source provider grouping and filtering rules.
//!
//! Keeps Native iOS and Native Android 1:1 with Web's `ProviderSourceSwitcher.tsx`
//! and `ModelPickerPanel.tsx`.
//! Pure, deterministic, sync-only, zero `.unwrap()`/`.expect()` in production paths.

use super::trim_non_empty;

/// Maximum number of provider sources processed per provider entry.
pub const MAX_PROVIDER_SOURCES: usize = 64;

/// Connected upstream model source advertised by a multi-source provider (e.g., Aside).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderModelSourceRecord {
    pub id: String,
    pub label: String,
    pub status: Option<String>,
    pub remaining_percent: Option<u8>,
    pub available: bool,
}

/// Minimal model descriptor needed to match and filter models by upstream provider source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSourceModelRef {
    pub id: String,
    pub sub_provider: Option<String>,
}

/// Combined active-source resolution and visible model filtering outcome for a provider tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSourceSelection {
    pub active_source: Option<ProviderModelSourceRecord>,
    pub visible_model_ids: Vec<String>,
}

/// Normalize and bound a wire `providerSources` list, dropping empty ids/labels and deduplicating
/// by case-insensitive id while preserving host order.
pub fn normalize_provider_sources(
    sources: &[ProviderModelSourceRecord],
) -> Vec<ProviderModelSourceRecord> {
    let mut out = Vec::with_capacity(sources.len().min(MAX_PROVIDER_SOURCES));
    let mut seen_ids = std::collections::HashSet::new();
    for source in sources {
        if out.len() >= MAX_PROVIDER_SOURCES {
            break;
        }
        let Some(id) = trim_non_empty(&source.id) else {
            continue;
        };
        let Some(label) = trim_non_empty(&source.label) else {
            continue;
        };
        if !seen_ids.insert(id.to_ascii_lowercase()) {
            continue;
        }
        out.push(ProviderModelSourceRecord {
            id: id.to_owned(),
            label: label.to_owned(),
            status: source
                .status
                .as_deref()
                .and_then(trim_non_empty)
                .map(str::to_owned),
            remaining_percent: source.remaining_percent.map(|p| p.min(100)),
            available: source.available,
        });
    }
    out
}

/// Whether a catalog model belongs to a connected provider source (by `subProvider` or `id` prefix).
///
/// Mirrors `modelMatchesProviderSource` in `apps/web/src/providers/ProviderSourceSwitcher.tsx`.
pub fn model_matches_provider_source(
    model: &ProviderSourceModelRef,
    source: &ProviderModelSourceRecord,
) -> bool {
    let source_id = source.id.trim().to_ascii_lowercase();
    let source_label = source.label.trim().to_ascii_lowercase();
    if let Some(sub) = model.sub_provider.as_deref().and_then(trim_non_empty) {
        let sub_lower = sub.to_ascii_lowercase();
        if (!source_label.is_empty() && sub_lower == source_label)
            || (!source_id.is_empty() && sub_lower == source_id)
        {
            return true;
        }
    }
    if source_id.is_empty() {
        return false;
    }
    let slug_lower = model.id.trim().to_ascii_lowercase();
    slug_lower
        .strip_prefix(&source_id)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Find the connected provider source owning `model`, or `None` if none match.
///
/// Mirrors `sourceForModel` in `apps/web/src/providers/ProviderSourceSwitcher.tsx`.
pub fn source_for_model(
    sources: &[ProviderModelSourceRecord],
    model: &ProviderSourceModelRef,
) -> Option<ProviderModelSourceRecord> {
    if sources.is_empty() {
        return None;
    }
    sources
        .iter()
        .find(|source| model_matches_provider_source(model, source))
        .cloned()
}

/// Resolve the active provider source for a multi-source provider tab:
/// explicit available pick -> selected model's available source (or slug prefix) -> first available
/// -> first source (when all sources are unavailable).
///
/// Mirrors `resolveActiveProviderSource` in `apps/web/src/providers/ProviderSourceSwitcher.tsx`.
pub fn resolve_active_provider_source(
    sources: &[ProviderModelSourceRecord],
    models: &[ProviderSourceModelRef],
    selected_model_id: Option<&str>,
    selected_source_id: Option<&str>,
) -> Option<ProviderModelSourceRecord> {
    if sources.is_empty() {
        return None;
    }
    let has_any_available = sources.iter().any(|s| s.available);

    if let Some(wanted) = selected_source_id.and_then(trim_non_empty)
        && let Some(explicit) = sources.iter().find(|s| s.id.trim() == wanted)
        && (explicit.available || !has_any_available)
    {
        return Some(explicit.clone());
    }

    if let Some(selected_slug) = selected_model_id.and_then(trim_non_empty) {
        if let Some(model) = models.iter().find(|m| m.id.trim() == selected_slug)
            && let Some(matched) = sources
                .iter()
                .find(|s| model_matches_provider_source(model, s))
            && (matched.available || !has_any_available)
        {
            return Some(matched.clone());
        }
        let slug_lower = selected_slug.to_ascii_lowercase();
        if let Some(by_prefix) = sources.iter().find(|s| {
            let id = s.id.trim().to_ascii_lowercase();
            !id.is_empty()
                && slug_lower
                    .strip_prefix(&id)
                    .is_some_and(|rest| rest.starts_with('/'))
        }) && (by_prefix.available || !has_any_available)
        {
            return Some(by_prefix.clone());
        }
    }

    sources
        .iter()
        .find(|s| s.available)
        .or_else(|| sources.first())
        .cloned()
}

/// Filter a provider's model list by the resolved active source, falling back to all models only
/// when no model carries source metadata and the active source is available.
///
/// Mirrors `ModelPickerPanel.tsx:197-205`.
pub fn filter_models_for_provider_source(
    sources: &[ProviderModelSourceRecord],
    models: &[ProviderSourceModelRef],
    selected_model_id: Option<&str>,
    selected_source_id: Option<&str>,
) -> ProviderSourceSelection {
    let normalized = normalize_provider_sources(sources);
    let active_source =
        resolve_active_provider_source(&normalized, models, selected_model_id, selected_source_id);
    let Some(ref active) = active_source else {
        return ProviderSourceSelection {
            active_source: None,
            visible_model_ids: models.iter().map(|m| m.id.clone()).collect(),
        };
    };

    let filtered: Vec<String> = models
        .iter()
        .filter(|m| model_matches_provider_source(m, active))
        .map(|m| m.id.clone())
        .collect();
    let has_source_metadata = models.iter().any(|m| {
        m.sub_provider.as_deref().and_then(trim_non_empty).is_some()
            || normalized
                .iter()
                .any(|src| model_matches_provider_source(m, src))
    });
    let visible_model_ids = if !filtered.is_empty() || !active.available || has_source_metadata {
        filtered
    } else {
        models.iter().map(|m| m.id.clone()).collect()
    };

    ProviderSourceSelection {
        active_source,
        visible_model_ids,
    }
}

/// Map known upstream source ids/labels to official GOAT 2 brand driver identifiers.
///
/// Mirrors `providerSourceBrandDriver` in `apps/web/src/providers/ProviderSourceSwitcher.tsx`.
pub fn provider_source_brand_driver(source_id: &str, source_label: &str) -> Option<&'static str> {
    for raw in [source_id, source_label] {
        let token = raw.trim().to_ascii_lowercase();
        if token.is_empty() {
            continue;
        }
        if token == "aside" || token.starts_with("aside ") || token.starts_with("aside-") {
            return Some("aside");
        }
        if token == "anthropic"
            || token == "claude"
            || token == "claude-code"
            || token.contains("claude")
        {
            return Some("claudeAgent");
        }
        if token == "openai"
            || token == "openai-codex"
            || token == "opencodex"
            || token == "chatgpt"
            || token == "codex"
        {
            return Some("codex");
        }
        if token == "google"
            || token == "gemini"
            || token == "antigravity"
            || token.contains("gemini")
        {
            return Some("antigravity");
        }
        if token == "grok" || token == "xai" || token == "x.ai" {
            return Some("grok");
        }
        if token == "cursor" {
            return Some("cursor");
        }
        if token == "opencode" {
            return Some("opencode");
        }
    }
    None
}
