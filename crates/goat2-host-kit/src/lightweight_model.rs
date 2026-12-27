//! The lightweight model catalog and the Auto ranker that every background model choice shares:
//! Memory Dreaming (goat2-host-memory `dream::model_rank` and `dream::model_tier`) and background
//! text generation (thread titles, next-prompt suggestions, commit and PR text: goat2-host-worktree
//! `text_generation_route`). Only the catalog and the ranking live here. Each caller keeps its own
//! setting (`memoryDreamModel`, `textGenerationModelSelection`), permission class and runtime, and
//! narrows the pool by its own policy before ranking.
//!
//! The per-driver tables mirror packages/contracts/src/model.ts, and `lightweight_model_tests`
//! reads that file and fails on any drift. A newly released light model needs no edit: the ranker
//! reads the live catalogs (`ServerProviderEntry.probe.models` slugs and aliases), and
//! [is_lightweight_model_id] knows the light families by name.

/// model.ts `DEFAULT_TEXT_GENERATION_MODEL`: Codex's light model, the default background model.
pub const DEFAULT_TEXT_GENERATION_MODEL: &str = "gpt-6-luna";

/// Claude's light model (model.ts `DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER.claudeAgent`).
const CLAUDE_TEXT_GENERATION_MODEL: &str = "claude-haiku-5-5";

/// model.ts's `"default"` model: the driver keeps the model configured in that tool or account (OmO, Muse, Pi, fx,
/// ACP Registry). Never a catalog model id.
pub const CONFIGURED_MODEL: &str = "default";

/// model.ts `DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER`: the model each driver's background text
/// runs on.
pub const TEXT_GENERATION_MODEL_BY_DRIVER: &[(&str, &str)] = &[
    ("codex", DEFAULT_TEXT_GENERATION_MODEL),
    // The official Antigravity session's current model; never sent to ACP as a model id.
    ("antigravity", "antigravity-default"),
    ("claudeAgent", CLAUDE_TEXT_GENERATION_MODEL),
    ("cursor", "composer-2"),
    // OmO's text generation keeps the model OmO is configured with.
    ("omo", CONFIGURED_MODEL),
    // mhc, like OmO, keeps the model it is configured with.
    ("mhc", CONFIGURED_MODEL),
    ("opencode", "opencode/big-pickle"),
];

/// model.ts `DEFAULT_MODEL_BY_PROVIDER`: the model a new session of each driver starts on.
pub const DEFAULT_MODEL_BY_DRIVER: &[(&str, &str)] = &[
    ("codex", "gpt-6-astra"),
    ("claudeAgent", "claude-opus-5-6"),
    ("cursor", "auto"),
    ("grok", "grok-build"),
    ("fx", CONFIGURED_MODEL),
    ("muse", CONFIGURED_MODEL),
    ("acpRegistry", CONFIGURED_MODEL),
    ("pi", CONFIGURED_MODEL),
    ("opencode", "openai/gpt-5"),
    ("antigravity", "antigravity-default"),
    // goat2-aside-acp `ASIDE_NORMAL_MODEL_ID`: Aside's own default, sent to ACP as is.
    ("aside", "aside/normal"),
];

fn lookup(table: &'static [(&'static str, &'static str)], driver: &str) -> Option<&'static str> {
    table.iter().find(|(d, _)| *d == driver).map(|(_, m)| *m)
}

/// The model the driver's background text runs on ([TEXT_GENERATION_MODEL_BY_DRIVER]).
pub fn text_generation_model(driver: &str) -> Option<&'static str> {
    lookup(TEXT_GENERATION_MODEL_BY_DRIVER, driver)
}

/// The model a new session of the driver starts on ([DEFAULT_MODEL_BY_DRIVER]).
pub fn default_model(driver: &str) -> Option<&'static str> {
    lookup(DEFAULT_MODEL_BY_DRIVER, driver)
}

/// Whether background text on the driver keeps the model configured in that tool: its text model, else its
/// default model, is [CONFIGURED_MODEL]. Auto never picks a catalog model for such a driver.
pub fn keeps_configured_model(driver: &str) -> bool {
    text_generation_model(driver).or_else(|| default_model(driver)) == Some(CONFIGURED_MODEL)
}

/// One step of the Auto chain: a driver (or the default instance named after it) and the model ids
/// that satisfy it, matched case-insensitively against a catalog slug or alias after a vendor
/// prefix (`openai.`, `anthropic.`, `google.`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoStep {
    pub driver: &'static str,
    pub models: &'static [&'static str],
}

impl AutoStep {
    /// The telemetry id of the `index`th step: `priority_<index + 1>_<first model>`, e.g.
    /// `priority_1_gpt_6_luna`.
    pub fn reason(&self, index: usize) -> String {
        let model = self
            .models
            .first()
            .map_or_else(String::new, |m| m.replace(['-', '.'], "_"));
        format!("priority_{}_{model}", index + 1)
    }
}

/// The Auto chain, best first: Codex's `gpt-6-luna`, Claude's `claude-haiku-5-5`, then
/// Antigravity's `gemini-4-hydrogen`. After it comes the lowest-tier model ([pick_auto]).
pub const AUTO_CHAIN: &[AutoStep] = &[
    AutoStep {
        driver: "codex",
        models: &[DEFAULT_TEXT_GENERATION_MODEL],
    },
    AutoStep {
        driver: "claudeAgent",
        models: &[CLAUDE_TEXT_GENERATION_MODEL, "claude-haiku-5.5"],
    },
    AutoStep {
        driver: "antigravity",
        models: &["gemini-4-hydrogen", "antigravity-hydrogen"],
    },
];

const VENDOR_PREFIXES: &[&str] = &["openai.", "anthropic.", "google."];

/// Whole model id tokens that name a lightweight, fast or low-cost variant.
pub const LIGHTWEIGHT_KEYWORDS: &[&str] = &[
    "luna",
    "hydrogen",
    "mini",
    "nano",
    "flash",
    "lite",
    "haiku",
    "fast",
    "small",
    "tiny",
    "light",
    "turbo",
    "highspeed",
];

/// Non-chat model families (embeddings, speech, audio, image or video generation, moderation,
/// reranking, realtime voice), matched anywhere in the lowercased id.
const NON_CHAT_FAMILIES: &[&str] = &[
    "embed",
    "rerank",
    "whisper",
    "transcri",
    "moderation",
    "tts",
    "speech",
    "audio",
    "image",
    "dall-e",
    "dalle",
    "imagen",
    "realtime",
    "video",
];

fn model_id_tokens(model_id: &str) -> impl Iterator<Item = String> + '_ {
    model_id
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_ascii_lowercase)
}

/// Returns `true` if a model slug names a lightweight/fast/low-cost variant. Keywords match whole
/// id tokens (`gpt-4o-mini`, `gemini-2.0-flash-lite`, `gpt-6-luna`, `gemini-4-hydrogen`), never
/// substrings (`gemini` is not `mini`).
pub fn is_lightweight_model_id(model_id: &str) -> bool {
    model_id_tokens(model_id).any(|t| LIGHTWEIGHT_KEYWORDS.contains(&t.as_str()))
}

/// Returns `false` for model ids that name a non-chat model family. Families match anywhere in the
/// lowercased id so compounds count too (`whisperlarge`, `text-to-speech`, `audioonly`); `stt`
/// matches only as a whole token.
pub fn is_chat_model_id(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    !NON_CHAT_FAMILIES.iter().any(|f| lower.contains(f))
        && !model_id_tokens(model_id).any(|t| t == "stt")
}

fn without_vendor_prefix(model_id: &str) -> String {
    let lower = model_id.trim().to_ascii_lowercase();
    VENDOR_PREFIXES
        .iter()
        .find_map(|p| lower.strip_prefix(p))
        .map_or_else(|| lower.clone(), str::to_owned)
}

/// The first [AUTO_CHAIN] step (its index and the step) that a model of this driver or instance
/// satisfies by its id or one of its catalog aliases.
pub fn chain_step(
    driver: &str,
    instance_id: &str,
    model_id: &str,
    aliases: &[String],
) -> Option<(usize, &'static AutoStep)> {
    let ids: Vec<String> = std::iter::once(model_id)
        .chain(aliases.iter().map(String::as_str))
        .map(without_vendor_prefix)
        .collect();
    AUTO_CHAIN.iter().enumerate().find(|(_, step)| {
        (driver == step.driver || instance_id == step.driver)
            && step.models.iter().any(|m| ids.iter().any(|id| id == m))
    })
}

/// The lowest-tier order: a known input price first (cheapest first), then a light model, then the
/// caller's `cost_rank`, then the id.
pub type LowestTierKey<'a> = (bool, u64, bool, u32, &'a str);

/// The [LowestTierKey] of one model.
pub fn lowest_tier_key(
    input_cost_micros_per_mtok: Option<u64>,
    lightweight: bool,
    cost_rank: Option<u32>,
    id: &str,
) -> LowestTierKey<'_> {
    (
        input_cost_micros_per_mtok.is_none(),
        input_cost_micros_per_mtok.unwrap_or(u64::MAX),
        !lightweight,
        cost_rank.unwrap_or(u32::MAX),
        id,
    )
}

/// One model a caller may run, as the ranker reads it. The caller lists candidates in its own
/// preference order, which breaks every tie the ranking leaves.
#[derive(Debug, Clone, Copy, Default)]
pub struct AutoCandidate<'a> {
    pub driver: &'a str,
    pub instance_id: &'a str,
    pub model_id: &'a str,
    /// Other ids the provider's catalog lists for the model.
    pub aliases: &'a [String],
    /// The caller's own light mark, on top of the id keywords.
    pub lightweight: bool,
    pub input_cost_micros_per_mtok: Option<u64>,
    /// The caller's own rank (lower first) after a known price and the light mark: Dreaming's catalog cost rank,
    /// or text generation's preference order.
    pub cost_rank: Option<u32>,
}

impl AutoCandidate<'_> {
    /// Marked light by the caller, or light by its id or an alias ([is_lightweight_model_id]).
    pub fn is_lightweight(&self) -> bool {
        self.lightweight
            || is_lightweight_model_id(self.model_id)
            || self.aliases.iter().any(|a| is_lightweight_model_id(a))
    }

    pub fn lowest_tier_key(&self) -> LowestTierKey<'_> {
        lowest_tier_key(
            self.input_cost_micros_per_mtok,
            self.is_lightweight(),
            self.cost_rank,
            self.model_id,
        )
    }
}

/// Why [pick_auto] chose a candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoChoice {
    /// It satisfies the `index`th step of [AUTO_CHAIN].
    Chain {
        index: usize,
        step: &'static AutoStep,
    },
    /// No candidate satisfies a chain step and it comes first by [LowestTierKey]. It may be a heavy
    /// model: callers that only want light ones check [AutoCandidate::is_lightweight].
    LowestTier,
}

/// The Auto pick among `candidates` (its position and why): the earliest [AUTO_CHAIN] step, else the
/// lowest tier; ties keep the candidates' order. None for an empty pool.
pub fn pick_auto(candidates: &[AutoCandidate<'_>]) -> Option<(usize, AutoChoice)> {
    let chained = candidates
        .iter()
        .enumerate()
        .filter_map(|(at, c)| {
            chain_step(c.driver, c.instance_id, c.model_id, c.aliases)
                .map(|(index, step)| (index, at, step))
        })
        .min_by_key(|(index, at, _)| (*index, *at));
    if let Some((index, at, step)) = chained {
        return Some((at, AutoChoice::Chain { index, step }));
    }
    candidates
        .iter()
        .enumerate()
        .min_by(|(a_at, a), (b_at, b)| {
            a.lowest_tier_key()
                .cmp(&b.lowest_tier_key())
                .then(a_at.cmp(b_at))
        })
        .map(|(at, _)| (at, AutoChoice::LowestTier))
}

#[cfg(test)]
#[path = "lightweight_model_tests.rs"]
mod tests;
