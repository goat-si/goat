//! Tier 1 `Auto` model ranking: non-chat filtering, the context-window floor, input-cost order and
//! the lightweight keyword fallback.

use super::*;

/// Smallest known context window (tokens) a Tier 1 `Auto` model may have.
pub const DREAM_TIER1_MIN_CONTEXT_TOKENS: u64 = 131_072;

/// Converts an input price in USD per million tokens to micro-USD (invalid prices are unknown).
pub(super) fn input_cost_micros(input_usd_per_mtok: Option<f64>) -> Option<u64> {
    input_usd_per_mtok
        .filter(|usd| usd.is_finite() && *usd >= 0.0)
        .map(|usd| (usd * 1_000_000.0).round() as u64)
}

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
    const KEYWORDS: &[&str] = &[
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
    model_id_tokens(model_id).any(|t| KEYWORDS.contains(&t.as_str()))
}

/// Matches the user-specified Agentic Dreaming Auto priority chain:
/// - Priority 1 (rank 0): `codex` / `gpt-6-luna`
/// - Priority 2 (rank 1): `claudeAgent` / `claude-haiku-5-5` (or `claude-haiku-5.5`)
/// - Priority 3 (rank 2): `antigravity` / `gemini-4-hydrogen` (or `antigravity-hydrogen`)
pub fn priority_auto_dream_rank(
    driver_kind: &str,
    provider_instance_id: &str,
    model_id: &str,
) -> Option<(u8, &'static str)> {
    let model = model_id.trim().to_ascii_lowercase();
    let stripped = model
        .strip_prefix("openai.")
        .or_else(|| model.strip_prefix("anthropic."))
        .or_else(|| model.strip_prefix("google."))
        .unwrap_or(&model);

    let is_codex = driver_kind == "codex" || provider_instance_id == "codex";
    if is_codex && stripped == "gpt-6-luna" {
        return Some((0, "priority_1_gpt_6_luna"));
    }

    let is_claude = driver_kind == "claudeAgent" || provider_instance_id == "claudeAgent";
    if is_claude && matches!(stripped, "claude-haiku-5-5" | "claude-haiku-5.5") {
        return Some((1, "priority_2_claude_haiku_5_5"));
    }

    let is_antigravity = driver_kind == "antigravity" || provider_instance_id == "antigravity";
    if is_antigravity && matches!(stripped, "gemini-4-hydrogen" | "antigravity-hydrogen") {
        return Some((2, "priority_3_gemini_4_hydrogen"));
    }

    None
}

/// Returns `false` for model ids that name a non-chat model family (embeddings, speech, audio,
/// image or video generation, moderation, reranking, realtime voice). Families match anywhere in
/// the lowercased id so compounds count too (`whisperlarge`, `text-to-speech`, `audioonly`);
/// `stt` matches only as a whole token.
pub fn is_chat_model_id(model_id: &str) -> bool {
    const FAMILIES: &[&str] = &[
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
    let lower = model_id.to_ascii_lowercase();
    !FAMILIES.iter().any(|f| lower.contains(f)) && !model_id_tokens(model_id).any(|t| t == "stt")
}

/// Whether a model may serve Tier 1 `Auto` Dreaming: a chat model whose context window, when
/// known, holds at least [`DREAM_TIER1_MIN_CONTEXT_TOKENS`].
pub fn is_tier1_eligible_model(model: &DreamModelDescriptor) -> bool {
    is_chat_model_id(&model.id)
        && model
            .context_window_tokens
            .is_none_or(|w| w >= DREAM_TIER1_MIN_CONTEXT_TOKENS)
}

/// Ranking key: known input cost first (cheapest first), then lightweight keyword, `cost_rank`, id.
pub(super) fn model_rank_key(m: &DreamModelDescriptor) -> (bool, u64, bool, u32, &str) {
    (
        m.input_cost_micros_per_mtok.is_none(),
        m.input_cost_micros_per_mtok.unwrap_or(u64::MAX),
        !(m.is_lightweight || is_lightweight_model_id(&m.id)),
        m.cost_rank.unwrap_or(u32::MAX),
        m.id.as_str(),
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
