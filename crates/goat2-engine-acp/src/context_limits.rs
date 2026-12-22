//! How big an ACP session's context is, so `ThreadTokenUsageSnapshot.max_tokens` (and, where the
//! agent compacts on its own, `auto_compact_threshold`) is known for the context gauge, the bot's
//! fast tier and its context-budget rotation.
//!
//! The agent's own report wins: an ACP `usage_update` carries `size`, the session's context
//! window in tokens (ACP schema `UsageUpdate { used, size, cost }`). Without one, a known model
//! takes its documented window from [model_limits]; any other model stays unknown (`None`), never
//! guessed.
//!
//! Sources (read 2026-12-07):
//! - `gemini-4-hydrogen`: 1,048,576-token unified context window (Google DeepMind model card,
//!   <https://deepmind.google/models/model-cards/gemini-4-hydrogen/>).
//! - `gemini-4-neon`: 512K tokens in Antigravity (Antigravity "Choose a model",
//!   <https://antigravity.google/docs/models/>); the general API card says up to 1M, Antigravity's
//!   own limit is the one a session runs into.
//! - `claude-opus-5-5`: 1M-token window (GOAT's Claude catalog, `goat2-engine-claude`
//!   `catalog_context_window`), and Antigravity's shipped binaries compact at about 256K tokens
//!   (one forum report, Desktop 2.29.0 / CLI 1.5.1:
//!   <https://discuss.ai.google.dev/t/1m-advertised-context-vs-a-256k-compaction-clamp-in-the-shipped-binaries-plus-quota-and-agy-p-policy-questions-desktop-2-29-0-cli-1-5-1/198430>),
//!   kept as its `auto_compact_threshold`.

use goat2_contracts::ThreadTokenUsageSnapshot;

/// A session's context limits; `None` where unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextLimits {
    pub max_tokens: Option<u64>,
    pub auto_compact_threshold: Option<u64>,
}

/// Known model families: (id prefix, context window, the agent's own compaction point).
/// A thinking suffix (`gemini-4-neon-high`) or a dated id keeps its family's limits.
const KNOWN: &[(&str, u64, Option<u64>)] = &[
    ("gemini-4-hydrogen", 1_048_576, None),
    ("gemini-4-neon", 524_288, None),
    ("claude-opus-5-6", 1_000_000, Some(256_000)),
    ("claude-sonnet-5-6", 1_000_000, Some(256_000)),
    ("claude-fable-5-2", 1_000_000, Some(256_000)),
    ("claude-opus-5-5", 1_000_000, Some(256_000)),
];

/// The documented limits of `model` (an ACP model id, any case); default (unknown) for any
/// other model.
pub fn model_limits(model: &str) -> ContextLimits {
    let id = model.trim().to_ascii_lowercase();
    KNOWN
        .iter()
        .find(|(prefix, _, _)| {
            id == *prefix
                || id
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with(['-', '@', '[', ':']))
        })
        .map(|(_, max, compact)| ContextLimits {
            max_tokens: Some(*max),
            auto_compact_threshold: *compact,
        })
        .unwrap_or_default()
}

/// Fills in the limits a usage snapshot lacks: the agent's reported `size` first, else the
/// model's documented limits. A threshold at or above the window is dropped (it never fires).
pub fn apply(
    usage: &mut ThreadTokenUsageSnapshot,
    reported_size: Option<u64>,
    model: Option<&str>,
) {
    let known = model.map(model_limits).unwrap_or_default();
    if let Some(size) = reported_size.filter(|s| *s > 0) {
        usage.max_tokens = Some(size);
    } else if usage.max_tokens.is_none() {
        usage.max_tokens = known.max_tokens;
    }
    if usage.auto_compact_threshold.is_none() {
        usage.auto_compact_threshold = known.auto_compact_threshold;
    }
    if let (Some(threshold), Some(max)) = (usage.auto_compact_threshold, usage.max_tokens)
        && threshold >= max
    {
        usage.auto_compact_threshold = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(used: u64) -> ThreadTokenUsageSnapshot {
        serde_json::from_value(serde_json::json!({ "usedTokens": used })).unwrap()
    }

    #[test]
    fn antigravity_models_report_their_context_window() {
        for (model, max, compact) in [
            ("gemini-4-hydrogen", 1_048_576, None),
            ("gemini-4-hydrogen-high", 1_048_576, None),
            ("gemini-4-neon", 524_288, None),
            ("Gemini-4-Neon-low", 524_288, None),
            ("claude-opus-5-6", 1_000_000, Some(256_000)),
            ("claude-sonnet-5-6", 1_000_000, Some(256_000)),
            ("claude-fable-5-2", 1_000_000, Some(256_000)),
            ("claude-opus-5-5", 1_000_000, Some(256_000)),
            ("claude-opus-5-5-thinking", 1_000_000, Some(256_000)),
        ] {
            assert_eq!(
                model_limits(model),
                ContextLimits {
                    max_tokens: Some(max),
                    auto_compact_threshold: compact
                },
                "{model}"
            );
        }
        for unknown in [
            "",
            "gemini-4-neonx",
            "orchestrator-neon",
            "grok-5",
            "claude-opus-5",
        ] {
            assert_eq!(model_limits(unknown), ContextLimits::default(), "{unknown}");
        }
    }

    #[test]
    fn the_agents_reported_size_wins_over_the_table() {
        let mut u = usage(192_757);
        apply(&mut u, Some(400_000), Some("gemini-4-hydrogen"));
        assert_eq!(u.max_tokens, Some(400_000));
        assert_eq!(u.auto_compact_threshold, None);

        let mut u = usage(192_757);
        apply(&mut u, None, Some("gemini-4-hydrogen"));
        assert_eq!(u.max_tokens, Some(1_048_576));

        // A reported window smaller than the table's compaction point drops the threshold.
        let mut u = usage(10);
        apply(&mut u, Some(200_000), Some("claude-opus-5-5"));
        assert_eq!(u.max_tokens, Some(200_000));
        assert_eq!(u.auto_compact_threshold, None);

        let mut u = usage(10);
        apply(&mut u, None, Some("not-a-model"));
        assert_eq!((u.max_tokens, u.auto_compact_threshold), (None, None));
        apply(&mut u, Some(0), None);
        assert_eq!(u.max_tokens, None, "a zero size is no report");
    }
}
