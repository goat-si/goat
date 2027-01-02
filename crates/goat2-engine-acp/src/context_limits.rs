//! How big an ACP session's context is, so `ThreadTokenUsageSnapshot.max_tokens` (and, where the
//! agent compacts on its own, `auto_compact_threshold`) is known for the context gauge, the bot's
//! fast tier and its context-budget rotation.
//!
//! The agent's own report wins: an ACP `usage_update` carries `size`, the session's context
//! window in tokens (ACP schema `UsageUpdate { used, size, cost }`). Without one, a known model
//! takes its documented window from [model_limits]; any other model stays unknown (`None`), never
//! guessed.
//!
//! Sources (verified 2026-12-29):
//! - Directly probed via live `agy acp` 1.6.5 `usage_update.size` notifications on session start
//!   and model switches:
//!   - `gemini-4-neon`, `gemini-4-carbon`, `gemini-helium`, `gemini-4-hydrogen`,
//!     `gemini-pro-orchestrator-neon`, `gemini-pro-orchestrator`: `1_048_576` tokens (matching the
//!     Google DeepMind Gemini 4 model cards and superseding the older 512K bullet in
//!     `antigravity.google/docs/models.md`).
//!   - `claude-opus-5-5`, `claude-sonnet-5-5`: `1_000_000` tokens.
//! - Documented Antigravity aliases / Enterprise models (<https://antigravity.google/docs/business/models.md>,
//!   Google DeepMind model cards, and `goat2-engine-claude` `catalog_context_window`):
//!   - `gemini-4-helium`, `gemini-4-argon`, `gemini-pro-orchestrator-*` variants,
//!     `gemini-3.8-flash`, `gemini-3.7-flash`, `gemini-3.6-flash`, `gemini-3.1-pro`: `1_048_576`
//!     tokens.
//!   - `claude-opus-5-6`, `claude-sonnet-5-6`, `claude-fable-5-2`: `1_000_000` tokens.
//! - Working context compaction budgets:
//!   - 1M Gemini 4 / Helium / Orchestrator models default to a 512K `auto_compact_threshold`
//!     (overridable via `AGY_CLI_AUTO_COMPACT_OVERRIDE` when set).
//!   - Claude 5.5 / 5.6 / Fable models default to an 840K `auto_compact_threshold`, while live
//!     runtime overrides already present on the snapshot always take precedence.

use goat2_contracts::ThreadTokenUsageSnapshot;

/// Environment variable allowing operators to override Antigravity CLI's default auto-compact
/// threshold for known models.
pub const AGY_CLI_AUTO_COMPACT_OVERRIDE_ENV: &str = "AGY_CLI_AUTO_COMPACT_OVERRIDE";

/// Default auto-compaction threshold for 1M Gemini 4 / Helium / Orchestrator sessions.
pub const GEMINI_4_AUTO_COMPACT_THRESHOLD: u64 = 512_000;

/// Default auto-compaction threshold for 1M Claude 5.5 / 5.6 / Fable sessions.
pub const CLAUDE_1M_AUTO_COMPACT_THRESHOLD: u64 = 840_000;

/// A session's context limits; `None` where unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextLimits {
    pub max_tokens: Option<u64>,
    pub auto_compact_threshold: Option<u64>,
}

/// Known model families: (id prefix, context window, the agent's own compaction point).
/// A thinking suffix (`gemini-4-neon-high`) or a dated id keeps its family's limits.
const KNOWN: &[(&str, u64, Option<u64>)] = &[
    (
        "gemini-4-neon",
        1_048_576,
        Some(GEMINI_4_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "gemini-4-carbon",
        1_048_576,
        Some(GEMINI_4_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "gemini-helium",
        1_048_576,
        Some(GEMINI_4_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "gemini-4-helium",
        1_048_576,
        Some(GEMINI_4_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "gemini-4-hydrogen",
        1_048_576,
        Some(GEMINI_4_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "gemini-4-argon",
        1_048_576,
        Some(GEMINI_4_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "gemini-pro-orchestrator",
        1_048_576,
        Some(GEMINI_4_AUTO_COMPACT_THRESHOLD),
    ),
    ("gemini-3.8-flash", 1_048_576, None),
    ("gemini-3.7-flash", 1_048_576, None),
    ("gemini-3.6-flash", 1_048_576, None),
    ("gemini-3.1-pro", 1_048_576, None),
    (
        "claude-opus-5-6",
        1_000_000,
        Some(CLAUDE_1M_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "claude-sonnet-5-6",
        1_000_000,
        Some(CLAUDE_1M_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "claude-fable-5-2",
        1_000_000,
        Some(CLAUDE_1M_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "claude-opus-5-5",
        1_000_000,
        Some(CLAUDE_1M_AUTO_COMPACT_THRESHOLD),
    ),
    (
        "claude-sonnet-5-5",
        1_000_000,
        Some(CLAUDE_1M_AUTO_COMPACT_THRESHOLD),
    ),
];

/// Parse a leading `<major>` or `<major>(-|.)<minor>` version at a token boundary.
fn parse_leading_version(rest: &str) -> Option<(u32, u32, &str)> {
    let major_end = rest.bytes().take_while(u8::is_ascii_digit).count();
    if major_end == 0 {
        return None;
    }
    let major: u32 = rest[..major_end].parse().ok()?;
    let after_major = &rest[major_end..];
    let Some(sep) = after_major.as_bytes().first().copied() else {
        return Some((major, 0, ""));
    };
    if matches!(sep, b'-' | b'.') {
        let tail = &after_major[1..];
        let minor_end = tail.bytes().take_while(u8::is_ascii_digit).count();
        // Exclude 8-digit YYYYMMDD date stamps from being parsed as minor versions.
        if (1..=3).contains(&minor_end) {
            let after_minor = &tail[minor_end..];
            if after_minor.is_empty() || after_minor.starts_with(['-', '@', '[', ':']) {
                let minor: u32 = tail[..minor_end].parse().ok()?;
                return Some((major, minor, after_minor));
            }
        }
    }
    if after_major.starts_with(['-', '@', '[', ':']) {
        return Some((major, 0, after_major));
    }
    None
}

/// Suffix tokens indicating a distinct model tier or modality rather than a variant/date tag.
const DISALLOWED_CONTEXT_TIER_TOKENS: &[&str] = &[
    "pro",
    "mini",
    "nano",
    "lite",
    "flash",
    "ultra",
    "heavy",
    "max",
    "codex",
    "deep",
    "research",
    "turbo",
    "realtime",
    "audio",
    "image",
    "video",
    "search",
    "embed",
    "embedding",
    "fast",
    "haiku",
    "sonnet",
    "opus",
    "fable",
];

/// Ensure every trailing suffix token (outside `[1m]`) is a benign variant/snapshot tag and does
/// not name a distinct model tier like `-mini`, `-lite`, or `-preview-fast`.
fn has_safe_context_suffix(tail: &str) -> bool {
    if tail.is_empty() {
        return true;
    }
    let without_1m = tail.strip_suffix("[1m]").unwrap_or(tail);
    if without_1m.is_empty() {
        return true;
    }
    if !without_1m.starts_with(['-', '@', ':']) {
        return false;
    }
    without_1m
        .split(['-', '.', '_', '@', ':', '[', ']'])
        .filter(|tok| !tok.is_empty())
        .all(|tok| !DISALLOWED_CONTEXT_TIER_TOKENS.contains(&tok))
}

/// Day-0 previous-generation fallback for strictly newer frontier releases not yet in [KNOWN]
/// (owner directive 2026-12-22). Agent-reported `usage_update.size` still always wins in [apply].
fn fallback_frontier_limits(id: &str) -> Option<ContextLimits> {
    if let Some(rest) = id.strip_prefix("claude-") {
        let (family, ver_rest) = rest.split_once('-')?;
        let (major, minor, after) = parse_leading_version(ver_rest)?;
        if !has_safe_context_suffix(after) {
            return None;
        }
        let strictly_newer = match family {
            "opus" | "sonnet" => (major, minor) > (5, 6),
            "fable" => (major, minor) > (5, 2),
            _ => false,
        };
        if strictly_newer {
            return Some(ContextLimits {
                max_tokens: Some(1_000_000),
                auto_compact_threshold: Some(CLAUDE_1M_AUTO_COMPACT_THRESHOLD),
            });
        }
    }
    if let Some(rest) = id.strip_prefix("gemini-")
        && let Some((major, _, after)) = parse_leading_version(rest)
        && major > 4
        && let Some(tier_rest) = after.strip_prefix('-')
    {
        for (tier, max) in [
            ("hydrogen", 1_048_576),
            ("neon", 1_048_576),
            ("carbon", 1_048_576),
            ("helium", 1_048_576),
            ("argon", 1_048_576),
        ] {
            if let Some(tail) = tier_rest.strip_prefix(tier)
                && has_safe_context_suffix(tail)
            {
                return Some(ContextLimits {
                    max_tokens: Some(max),
                    auto_compact_threshold: Some(GEMINI_4_AUTO_COMPACT_THRESHOLD),
                });
            }
        }
    }
    None
}

/// Parse a positive token count from `AGY_CLI_AUTO_COMPACT_OVERRIDE` (accepting plain integers or
/// optional `k`/`m` shorthand suffixes such as `512000` or `600k`). Returns `None` on empty,
/// zero, negative, or malformed input.
pub fn parse_auto_compact_override(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (digits, multiplier) = if let Some(prefix) = lower.strip_suffix('k') {
        (prefix.trim(), 1_000u64)
    } else if let Some(prefix) = lower.strip_suffix('m') {
        (prefix.trim(), 1_000_000u64)
    } else {
        (lower.as_str(), 1u64)
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
        return None;
    }
    let compact: String = digits.chars().filter(|c| *c != '_').collect();
    if compact.is_empty() {
        return None;
    }
    compact
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(multiplier))
        .filter(|n| *n > 0)
}

/// The documented limits of `model` (an ACP model id, any case), honoring
/// `AGY_CLI_AUTO_COMPACT_OVERRIDE` from the process environment when set.
pub fn model_limits(model: &str) -> ContextLimits {
    model_limits_with_env(model, &|key| std::env::var(key).ok())
}

/// Like [`model_limits`], using an injectable environment lookup for deterministic tests.
pub fn model_limits_with_env(model: &str, env: &dyn Fn(&str) -> Option<String>) -> ContextLimits {
    let id = model.trim().to_ascii_lowercase();
    let mut limits = KNOWN
        .iter()
        .find(|(prefix, _, _)| {
            id == *prefix
                || id.strip_prefix(prefix).is_some_and(|rest| {
                    rest.starts_with(['-', '@', '[', ':']) && has_safe_context_suffix(rest)
                })
        })
        .map(|(_, max, compact)| ContextLimits {
            max_tokens: Some(*max),
            auto_compact_threshold: *compact,
        })
        .or_else(|| fallback_frontier_limits(&id))
        .unwrap_or_default();
    if limits.auto_compact_threshold.is_some()
        && let Some(override_tokens) = env(AGY_CLI_AUTO_COMPACT_OVERRIDE_ENV)
            .as_deref()
            .and_then(parse_auto_compact_override)
    {
        limits.auto_compact_threshold = Some(override_tokens);
    }
    limits
}

/// Fills in the limits a usage snapshot lacks: the agent's reported `size` first, else the
/// model's documented limits. Live runtime overrides already present on `usage` are preserved.
/// A threshold at or above the window is dropped (it never fires); one that stays says that the
/// agent compacts by itself, unless the snapshot already says otherwise.
pub fn apply(
    usage: &mut ThreadTokenUsageSnapshot,
    reported_size: Option<u64>,
    model: Option<&str>,
) {
    apply_with_env(usage, reported_size, model, &|key| std::env::var(key).ok());
}

/// Like [`apply`], using an injectable environment lookup for deterministic tests.
pub fn apply_with_env(
    usage: &mut ThreadTokenUsageSnapshot,
    reported_size: Option<u64>,
    model: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
) {
    let known = model
        .map(|m| model_limits_with_env(m, env))
        .unwrap_or_default();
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
    if usage.auto_compact_threshold.is_some() && usage.compacts_automatically.is_none() {
        usage.compacts_automatically = Some(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(used: u64) -> ThreadTokenUsageSnapshot {
        serde_json::from_value(serde_json::json!({ "usedTokens": used })).unwrap()
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn antigravity_models_report_their_context_window() {
        for (model, max, compact) in [
            ("gemini-4-hydrogen", 1_048_576, Some(512_000)),
            ("gemini-4-hydrogen-high", 1_048_576, Some(512_000)),
            ("gemini-4-neon", 1_048_576, Some(512_000)),
            ("Gemini-4-Neon-low", 1_048_576, Some(512_000)),
            ("gemini-4-neon-xhigh", 1_048_576, Some(512_000)),
            ("gemini-4-carbon", 1_048_576, Some(512_000)),
            ("gemini-4-carbon-high", 1_048_576, Some(512_000)),
            ("gemini-helium", 1_048_576, Some(512_000)),
            ("gemini-helium-xhigh", 1_048_576, Some(512_000)),
            ("gemini-4-helium", 1_048_576, Some(512_000)),
            ("gemini-4-helium-high", 1_048_576, Some(512_000)),
            ("gemini-4-argon", 1_048_576, Some(512_000)),
            ("gemini-4-argon-high", 1_048_576, Some(512_000)),
            ("gemini-pro-orchestrator", 1_048_576, Some(512_000)),
            ("gemini-pro-orchestrator-neon", 1_048_576, Some(512_000)),
            ("gemini-pro-orchestrator-carbon", 1_048_576, Some(512_000)),
            ("gemini-3.8-flash", 1_048_576, None),
            ("gemini-3.7-flash", 1_048_576, None),
            ("gemini-3.6-flash", 1_048_576, None),
            ("gemini-3.1-pro-preview", 1_048_576, None),
            ("claude-opus-5-6", 1_000_000, Some(840_000)),
            ("claude-sonnet-5-6", 1_000_000, Some(840_000)),
            ("claude-fable-5-2", 1_000_000, Some(840_000)),
            ("claude-opus-5-5", 1_000_000, Some(840_000)),
            ("claude-opus-5-5-thinking", 1_000_000, Some(840_000)),
            ("claude-sonnet-5-5", 1_000_000, Some(840_000)),
            ("claude-sonnet-5-5-high", 1_000_000, Some(840_000)),
            // Strictly newer frontier versions inherit previous-generation context limits.
            ("claude-opus-6-0", 1_000_000, Some(840_000)),
            ("claude-sonnet-6-0", 1_000_000, Some(840_000)),
            ("claude-fable-5-3", 1_000_000, Some(840_000)),
            ("gemini-5-hydrogen", 1_048_576, Some(512_000)),
            ("gemini-5-neon-high", 1_048_576, Some(512_000)),
            ("gemini-5-carbon-medium", 1_048_576, Some(512_000)),
            ("gemini-5-helium-xhigh", 1_048_576, Some(512_000)),
            ("gemini-5-argon-low", 1_048_576, Some(512_000)),
        ] {
            assert_eq!(
                model_limits_with_env(model, &no_env),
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
            "gemini-4-carbonx",
            "gemini-4-carbon-lite",
            "gemini-heliumx",
            "gemini-helium-lite",
            "gemini-3.1-pro-image",
            "gemini-pro-orchestratorx",
            "orchestrator-neon",
            "grok-5",
            "claude-opus-5",
            "claude-fable-5-1",
            "claude-opus-6-0-mini",
            "claude-sonnet-6-0-preview-fast",
            "gemini-5-neon-lite",
            "gemini-5-carbon-fast",
        ] {
            assert_eq!(
                model_limits_with_env(unknown, &no_env),
                ContextLimits::default(),
                "{unknown}"
            );
        }
    }

    #[test]
    fn the_agents_reported_size_wins_over_the_table() {
        let mut u = usage(192_757);
        apply_with_env(&mut u, Some(400_000), Some("gemini-4-hydrogen"), &no_env);
        assert_eq!(u.max_tokens, Some(400_000));
        // Reported window smaller than 512K drops the compaction threshold.
        assert_eq!(u.auto_compact_threshold, None);

        let mut u = usage(192_757);
        apply_with_env(&mut u, None, Some("gemini-4-hydrogen"), &no_env);
        assert_eq!(u.max_tokens, Some(1_048_576));
        assert_eq!(u.auto_compact_threshold, Some(512_000));

        // A reported window smaller than the table's compaction point drops the threshold.
        let mut u = usage(10);
        apply_with_env(&mut u, Some(200_000), Some("claude-opus-5-5"), &no_env);
        assert_eq!(u.max_tokens, Some(200_000));
        assert_eq!(u.auto_compact_threshold, None);

        let mut u = usage(10);
        apply_with_env(&mut u, None, Some("not-a-model"), &no_env);
        assert_eq!((u.max_tokens, u.auto_compact_threshold), (None, None));
        apply_with_env(&mut u, Some(0), None, &no_env);
        assert_eq!(u.max_tokens, None, "a zero size is no report");
    }

    #[test]
    fn a_known_compaction_point_says_the_agent_compacts_by_itself() {
        let mut u = usage(10);
        apply_with_env(&mut u, None, Some("claude-opus-5-6"), &no_env);
        assert_eq!(u.auto_compact_threshold, Some(840_000));
        assert_eq!(u.compacts_automatically, Some(true));

        let mut u = usage(10);
        apply_with_env(&mut u, None, Some("gemini-4-neon"), &no_env);
        assert_eq!(u.auto_compact_threshold, Some(512_000));
        assert_eq!(u.compacts_automatically, Some(true));

        // What the agent reported stands.
        let mut u = usage(10);
        u.compacts_automatically = Some(false);
        apply_with_env(&mut u, None, Some("claude-opus-5-6"), &no_env);
        assert_eq!(u.compacts_automatically, Some(false));

        // Live runtime threshold override on the snapshot is preserved over static defaults.
        let mut u = usage(10);
        u.auto_compact_threshold = Some(600_000);
        apply_with_env(&mut u, None, Some("claude-opus-5-6"), &no_env);
        assert_eq!(u.auto_compact_threshold, Some(600_000));

        // No point, or one the window never reaches: nothing to say.
        for (size, model) in [
            (None, "gemini-3.8-flash"),
            (Some(200_000), "claude-opus-5-5"),
            (Some(400_000), "gemini-4-hydrogen"),
            (None, "not-a-model"),
        ] {
            let mut u = usage(10);
            apply_with_env(&mut u, size, Some(model), &no_env);
            assert_eq!(u.compacts_automatically, None, "{model}");
        }
    }

    #[test]
    fn agy_cli_auto_compact_override_applies_and_live_override_wins() {
        let env = |k: &str| (k == AGY_CLI_AUTO_COMPACT_OVERRIDE_ENV).then(|| "700000".to_owned());
        for m in [
            "gemini-4-neon",
            "gemini-helium",
            "gemini-pro-orchestrator",
            "claude-opus-5-6",
        ] {
            assert_eq!(
                model_limits_with_env(m, &env).auto_compact_threshold,
                Some(700_000),
                "{m}"
            );
        }
        assert_eq!(
            model_limits_with_env("gemini-3.8-flash", &env).auto_compact_threshold,
            None
        );
        let mut live = usage(100);
        live.auto_compact_threshold = Some(640_000);
        apply_with_env(&mut live, None, Some("gemini-4-neon"), &env);
        assert_eq!(live.auto_compact_threshold, Some(640_000));
        assert_eq!(
            (
                parse_auto_compact_override("512k"),
                parse_auto_compact_override("768_000"),
                parse_auto_compact_override("0"),
                parse_auto_compact_override("-100"),
                parse_auto_compact_override("bogus"),
            ),
            (Some(512_000), Some(768_000), None, None, None)
        );
    }
}
