//! The one-hour prompt cache for launches whose turns are expected to be long.
//!
//! Claude Code writes its cache for five minutes when it runs on an API key, a cloud provider or usage
//! credits. A turn that thinks for longer than that pays for its whole context again.
//! `ENABLE_PROMPT_CACHING_1H` asks for an hour (https://code.claude.com/docs/en/prompt-caching). GOAT sets it
//! only when nothing about the cache is configured.

use super::parse::ConfiguredEnv;

pub(super) const ENABLE_1H: &str = "ENABLE_PROMPT_CACHING_1H";

/// Every variable that states a choice about the cache, whichever way.
const CHOICES: [&str; 11] = [
    ENABLE_1H,
    "ENABLE_PROMPT_CACHING_1H_BEDROCK",
    "FORCE_PROMPT_CACHING_5M",
    "CLAUDE_CODE_PROMPT_CACHE_TTL",
    "CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL",
    "DISABLE_PROMPT_CACHING",
    "DISABLE_PROMPT_CACHING_FABLE",
    "DISABLE_PROMPT_CACHING_HAIKU",
    "DISABLE_PROMPT_CACHING_MYTHOS",
    "DISABLE_PROMPT_CACHING_OPUS",
    "DISABLE_PROMPT_CACHING_SONNET",
];

/// Token budgets a person can set. What a model allows by default is not one of them, because it is
/// large for every model and says nothing about this session.
const BUDGETS: [&str; 2] = ["MAX_THINKING_TOKENS", "CLAUDE_CODE_MAX_OUTPUT_TOKENS"];

const LONG_BUDGET: u64 = 16_384;

/// Whether to ask for the one-hour cache for a launch with this effort.
pub(super) fn wants_one_hour(effort: Option<&str>, env: &ConfiguredEnv) -> bool {
    let long = matches!(effort, Some("high" | "xhigh" | "max"))
        || BUDGETS.iter().any(|name| {
            env.get(name)
                .and_then(|value| value.trim().parse::<u64>().ok())
                .is_some_and(|tokens| tokens >= LONG_BUDGET)
        });
    long && !CHOICES.iter().any(|name| env.get(name).is_some())
}
