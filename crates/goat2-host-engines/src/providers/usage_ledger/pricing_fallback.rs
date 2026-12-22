//! Day-0 previous-generation pricing fallback for strictly newer frontier model releases
//! (owner directive 2026-12-22). Remote LiteLLM pricing and user JSON overrides still take
//! precedence in `PricingCatalog`, while older unlisted versions and distinct tiers (e.g.
//! `claude-opus-4-8`, `gpt-5.2-pro`, `gpt-6.4-astra-preview-mini`, `o3-deep-research`) remain
//! `None`.

use super::{
    DISALLOWED_FALLBACK_SUFFIX_TOKENS, MODEL_PRICING, ModelPricing, is_safe_prefix_suffix,
    strip_date_suffix,
};

/// Verify the entire trailing suffix (not only its first token) is safe for fallback and does not
/// hide a distinct tier token like `-preview-mini` or `-beta-fast`.
fn is_safe_fallback_tail(tail: &str) -> bool {
    if tail.is_empty() {
        return true;
    }
    if !is_safe_prefix_suffix(tail) {
        return false;
    }
    tail[1..]
        .split(['-', '.', '_'])
        .filter(|tok| !tok.is_empty())
        .all(|tok| !DISALLOWED_FALLBACK_SUFFIX_TOKENS.contains(&tok))
}

/// Parse a leading `<major>` or `<major>(.|-)minor` at a token boundary, returning
/// `(major, minor, rest)`.
fn parse_frontier_version(input: &str) -> Option<(u32, u32, &str)> {
    let major_end = input.bytes().take_while(u8::is_ascii_digit).count();
    if major_end == 0 {
        return None;
    }
    let major: u32 = input[..major_end].parse().ok()?;
    let after = &input[major_end..];
    if let Some(sep) = after.as_bytes().first().copied()
        && matches!(sep, b'.' | b'-')
    {
        let tail = &after[1..];
        let minor_end = tail.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=3).contains(&minor_end) {
            let after_minor = &tail[minor_end..];
            if after_minor.is_empty() || after_minor.starts_with('-') {
                let minor: u32 = tail[..minor_end].parse().ok()?;
                return Some((major, minor, after_minor));
            }
        }
    }
    if after.is_empty() || after.starts_with('-') {
        return Some((major, 0, after));
    }
    None
}

/// If `slug` is a strictly newer version of a known frontier `(family, tier)`, return the newest
/// pinned pricing entry for that same `(family, tier)`.
pub(super) fn lookup_previous_generation_fallback(slug: &str) -> Option<&'static ModelPricing> {
    let stripped = strip_date_suffix(slug);
    let (family_prefix, version, tier_suffix) = if let Some(rest) = stripped.strip_prefix("claude-")
    {
        let (family, ver_rest) = rest.split_once('-')?;
        if !matches!(family, "opus" | "sonnet" | "haiku" | "fable") {
            return None;
        }
        let (major, minor, tail) = parse_frontier_version(ver_rest)?;
        if !is_safe_fallback_tail(tail) {
            return None;
        }
        (format!("claude-{family}-"), (major, minor), "")
    } else if let Some(rest) = stripped.strip_prefix("gpt-") {
        let (major, minor, tail) = parse_frontier_version(rest)?;
        let tier = tail.strip_prefix('-')?;
        let tier_token = tier.split('-').next().unwrap_or_default();
        if !matches!(tier_token, "astra" | "sol" | "terra") {
            return None;
        }
        let after_tier = &tier[tier_token.len()..];
        if !is_safe_fallback_tail(after_tier) {
            return None;
        }
        ("gpt-".to_owned(), (major, minor), tier_token)
    } else if let Some(rest) = stripped.strip_prefix("gemini-") {
        let (major, minor, tail) = parse_frontier_version(rest)?;
        let tier = tail.strip_prefix('-')?;
        let tier_token = tier.split('-').next().unwrap_or_default();
        if !matches!(tier_token, "neon" | "argon" | "carbon" | "hydrogen") {
            return None;
        }
        let after_tier = &tier[tier_token.len()..];
        if !is_safe_fallback_tail(after_tier) {
            return None;
        }
        ("gemini-".to_owned(), (major, minor), tier_token)
    } else if let Some(rest) = stripped.strip_prefix("grok-") {
        let (major, minor, tail) = parse_frontier_version(rest)?;
        if !is_safe_fallback_tail(tail) {
            return None;
        }
        ("grok-".to_owned(), (major, minor), "")
    } else {
        return None;
    };

    let mut best: Option<((u32, u32), &'static ModelPricing)> = None;
    for entry in MODEL_PRICING {
        let Some(rest) = entry.canonical_model.strip_prefix(family_prefix.as_str()) else {
            continue;
        };
        let Some((e_major, e_minor, e_tail)) = parse_frontier_version(rest) else {
            continue;
        };
        let entry_tier = e_tail.strip_prefix('-').unwrap_or("");
        if entry_tier != tier_suffix {
            continue;
        }
        let e_ver = (e_major, e_minor);
        if best.is_none_or(|(prev, _)| e_ver > prev) {
            best = Some((e_ver, entry));
        }
    }
    let (latest_ver, latest_entry) = best?;
    (version > latest_ver).then_some(latest_entry)
}
