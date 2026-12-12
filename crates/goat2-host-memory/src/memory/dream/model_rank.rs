//! Tier 1 `Auto` model ranking for Dreaming: the context-window floor, input prices and the Dreaming
//! reason strings. The light keywords, the non-chat filter, the Auto chain and the lowest-tier order
//! are goat2-host-kit `lightweight_model`, which background text generation shares.

use super::*;

use goat2_host_kit::lightweight_model::{AutoCandidate, LowestTierKey, lowest_tier_key};
pub use goat2_host_kit::lightweight_model::{is_chat_model_id, is_lightweight_model_id};

/// Smallest known context window (tokens) a Tier 1 `Auto` model may have.
pub const DREAM_TIER1_MIN_CONTEXT_TOKENS: u64 = 131_072;

/// Converts an input price in USD per million tokens to micro-USD (invalid prices are unknown).
pub(super) fn input_cost_micros(input_usd_per_mtok: Option<f64>) -> Option<u64> {
    input_usd_per_mtok
        .filter(|usd| usd.is_finite() && *usd >= 0.0)
        .map(|usd| (usd * 1_000_000.0).round() as u64)
}

/// Whether a model may serve Tier 1 `Auto` Dreaming: a chat model whose context window, when
/// known, holds at least [`DREAM_TIER1_MIN_CONTEXT_TOKENS`].
pub fn is_tier1_eligible_model(model: &DreamModelDescriptor) -> bool {
    is_chat_model_id(&model.id)
        && model
            .context_window_tokens
            .is_none_or(|w| w >= DREAM_TIER1_MIN_CONTEXT_TOKENS)
}

/// A provider's model as the shared Auto ranker reads it.
pub(super) fn auto_candidate<'a>(
    cand: &'a DreamProviderCandidate,
    m: &'a DreamModelDescriptor,
) -> AutoCandidate<'a> {
    AutoCandidate {
        driver: &cand.driver_kind,
        instance_id: &cand.provider_instance_id,
        model_id: &m.id,
        aliases: &[],
        lightweight: m.is_lightweight,
        input_cost_micros_per_mtok: m.input_cost_micros_per_mtok,
        cost_rank: m.cost_rank,
    }
}

/// Ranking key ([`LowestTierKey`]): known input cost first (cheapest first), then lightweight
/// keyword, `cost_rank`, id.
pub(super) fn model_rank_key(m: &DreamModelDescriptor) -> LowestTierKey<'_> {
    lowest_tier_key(
        m.input_cost_micros_per_mtok,
        m.is_lightweight || is_lightweight_model_id(&m.id),
        m.cost_rank,
        &m.id,
    )
}

/// The best Tier 1 model among `models` (eligible only), by [`model_rank_key`].
pub(super) fn pick_best_model(models: &[DreamModelDescriptor]) -> Option<&DreamModelDescriptor> {
    models
        .iter()
        .filter(|m| is_tier1_eligible_model(m))
        .min_by_key(|m| model_rank_key(m))
}

/// Selection reason for a ranked choice: `<prefix>_lowest_cost` when a known price decided,
/// `<prefix>_lightweight` for a lightweight keyword, `<prefix>_eligible` otherwise.
pub(super) fn ranked_reason(prefix: &str, m: &DreamModelDescriptor) -> String {
    let kind = if m.input_cost_micros_per_mtok.is_some() {
        "lowest_cost"
    } else if m.is_lightweight || is_lightweight_model_id(&m.id) {
        "lightweight"
    } else {
        "eligible"
    };
    format!("{prefix}_{kind}")
}
