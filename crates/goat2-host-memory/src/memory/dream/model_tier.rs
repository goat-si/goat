//! Dreaming policy and memory egress controls. Tier 0 compacts and gates claims offline. Tier 1
//! chooses an eligible model automatically and Tier 2 uses a pinned provider and model. Both
//! require authorization, authentication, readiness and isolation. Agentic failures leave the
//! batch for retry.

mod consent;
mod inventory;
mod resolve;
mod semantic;

use super::*;

pub use self::consent::{DreamModelConsentConfig, DreamModelConsentStore};
pub use self::inventory::{
    await_memory_inventory, await_memory_inventory_for, dream_candidates_from_provider_entries,
    dream_candidates_with_metadata, driver_supports_agentic_dream_sandbox,
    driver_supports_tool_disabled_text_generation, fresh_memory_probe, memory_inventory,
    memory_probes_current, memory_probes_current_for,
};
pub(crate) use self::inventory::{ready_for_memory, usable_memory_model};
pub(super) use self::resolve::retry_agentic;
pub use self::resolve::{resolve_agentic_dream_model, resolve_dream_model};
pub use self::semantic::{
    DREAM_SEMANTIC_DEFAULT_TIMEOUT_SECS, DREAM_SEMANTIC_MAX_INPUT_CHARS,
    DREAM_SEMANTIC_MAX_OUTPUT_CHARS, DreamConsolidationBounds, DreamSanitizedDocument,
    DreamSemanticConsolidator, DreamSemanticError, DreamSemanticFileProposal,
    DreamSemanticProposal, DreamSemanticRequest, NoopDreamSemanticConsolidator,
    build_dream_semantic_prompt, build_sanitized_semantic_data_block, dream_semantic_output_schema,
    execute_dream_text_generation, normalize_dream_semantic_json, parse_dream_semantic_response,
};
#[cfg(test)]
pub(super) use self::semantic::{run_optional_semantic_tier, validate_semantic_file_proposal};

/// User/host model selection policy for Dreaming consolidation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DreamModelPolicy {
    /// Model-unpinned default: use Tier 1 if an explicitly authorized, authenticated, ready,
    /// tool-isolated provider is available; otherwise complete cleanly at Tier 0.
    #[default]
    Auto,
    /// Force deterministic Tier 0 only (zero LLM calls).
    DeterministicOnly,
    /// Explicitly pin a specific provider instance and model (Tier 2).
    Pinned {
        provider_instance_id: String,
        model_id: String,
    },
}

impl DreamModelPolicy {
    /// A pin with a missing or blank provider or model falls back to `Auto`.
    pub fn from_contract(cfg: &goat2_contracts::MemoryDreamModelConfig) -> Self {
        match cfg.mode {
            goat2_contracts::MemoryDreamModelMode::Auto => Self::Auto,
            goat2_contracts::MemoryDreamModelMode::DeterministicOnly => Self::DeterministicOnly,
            goat2_contracts::MemoryDreamModelMode::Pinned => match &cfg.selection {
                Some(sel)
                    if !sel.instance_id.as_str().trim().is_empty()
                        && !sel.model.trim().is_empty() =>
                {
                    Self::Pinned {
                        provider_instance_id: sel.instance_id.as_str().trim().to_owned(),
                        model_id: sel.model.trim().to_owned(),
                    }
                }
                _ => Self::Auto,
            },
        }
    }
}

/// Which Dreaming tier executed for a given run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tier", rename_all = "snake_case")]
pub enum DreamExecutionTier {
    Tier0Deterministic,
    Tier1AutoProvider {
        provider_instance_id: String,
        driver_kind: String,
        model_id: String,
        selection_reason: String,
    },
    Tier2PinnedOverride {
        provider_instance_id: String,
        model_id: String,
    },
}

/// Metadata for one model exposed by a provider candidate.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DreamModelDescriptor {
    pub id: String,
    #[serde(default)]
    pub is_lightweight: bool,
    #[serde(default)]
    pub cost_rank: Option<u32>,
    /// Context window in tokens, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<u64>,
    /// Input price in micro-USD per million tokens, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_micros_per_mtok: Option<u64>,
}

/// Snapshot of one provider instance available to the Dreaming resolver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DreamProviderCandidate {
    pub provider_instance_id: String,
    pub driver_kind: String,
    pub authenticated: bool,
    pub ready: bool,
    /// Must be explicitly verified `true` by the provider/runtime before any memory content is
    /// sent (proves tool-disabled, single-turn, no-filesystem-write invocation isolation).
    #[serde(default)]
    pub supports_tool_disabled_isolation: bool,
    /// True when this provider driver supports running an ephemeral multi-turn Agentic Dreaming
    /// session (`RuntimeMode::ApprovalRequired`, empty scratch `cwd`, memory-only loopback MCP
    /// server, all non-MCP tool requests declined).
    #[serde(default)]
    pub supports_agentic_sandbox: bool,
    #[serde(default)]
    pub models: Vec<DreamModelDescriptor>,
}

/// Active session provider hint `(provider_instance_id, optional_model_id)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DreamActiveProviderHint {
    pub provider_instance_id: String,
    pub model_id: Option<String>,
}

impl DreamActiveProviderHint {
    pub fn from_selection(sel: goat2_contracts::ModelSelection) -> Option<Self> {
        let instance = sel.instance_id.as_str().trim();
        (!instance.is_empty()).then(|| Self {
            provider_instance_id: instance.to_owned(),
            model_id: (!sel.model.trim().is_empty()).then_some(sel.model),
        })
    }
}

/// Host provider inventory queried during model-unpinned Dreaming resolution.
#[async_trait]
pub trait DreamProviderPool: Send + Sync {
    async fn refresh_for_memory(&self) {}

    fn list_candidates(&self) -> Vec<DreamProviderCandidate>;

    fn active_provider_hint(&self) -> Option<DreamActiveProviderHint> {
        None
    }
}

/// Default empty provider pool (offline / zero providers → always resolves to Tier 0).
#[derive(Debug, Default, Clone, Copy)]
pub struct EmptyDreamProviderPool;

impl DreamProviderPool for EmptyDreamProviderPool {
    fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
        Vec::new()
    }
}

/// Result of resolving which Dreaming tier/model should run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DreamModelResolution {
    pub tier: DreamExecutionTier,
    pub fallback_reason: Option<String>,
}

/// Extracts the model ID label from a [`DreamExecutionTier`] when Tier 1 or Tier 2 ran.
pub(super) fn resolved_model_for_tier(tier: &DreamExecutionTier) -> Option<String> {
    match tier {
        DreamExecutionTier::Tier0Deterministic => None,
        DreamExecutionTier::Tier1AutoProvider {
            provider_instance_id,
            model_id,
            ..
        }
        | DreamExecutionTier::Tier2PinnedOverride {
            provider_instance_id,
            model_id,
        } => Some(format!("{provider_instance_id}/{model_id}")),
    }
}
