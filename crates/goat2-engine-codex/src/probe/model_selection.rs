//! Dynamic Codex default selection and legacy supersession.
//!
//! Avoids downgrading newer flagship models (e.g. `gpt-6.3-astra`, `gpt-6.4-astra`) to older
//! hardcoded slugs while preserving preferred tier ordering (`astra` > `sol` > `terra`) and
//! automatically marking superseded GPT versions as legacy.

use std::collections::{HashMap, HashSet};

use goat2_contracts::ServerProviderModel;

use super::models::model_family;

pub(super) fn codex_commands(_managed: bool) -> Vec<goat2_contracts::ServerProviderSlashCommand> {
    use goat2_contracts::ServerProviderSlashCommand as Command;
    vec![
        Command {
            name: "compact".into(),
            description: Some("Summarize the conversation and reduce context usage".into()),
            input: None,
        },
        Command {
            name: "goal".into(),
            description: Some("Set a goal Codex keeps working toward until it is done".into()),
            input: Some(goat2_contracts::ServerProviderSlashCommandInput {
                hint: "Objective, or pause, resume, clear".into(),
            }),
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PreferredTier {
    Astra,
    Sol,
    Terra,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedGptSlug {
    major: u32,
    minor: u32,
    tier: Option<String>,
}

impl ParsedGptSlug {
    fn version_key(&self) -> (u32, u32) {
        (self.major, self.minor)
    }

    fn preferred_tier(&self) -> Option<PreferredTier> {
        match self.tier.as_deref()? {
            "astra" => Some(PreferredTier::Astra),
            "sol" => Some(PreferredTier::Sol),
            "terra" => Some(PreferredTier::Terra),
            _ => None,
        }
    }
}

/// Parse an OpenAI GPT model slug such as `gpt-6.3-astra`, `gpt-6-astra`, `gpt-5.6-sol`,
/// `openai.gpt-6.1-terra`, or `gpt-6-luna`.
fn parse_gpt_slug(slug: &str) -> Option<ParsedGptSlug> {
    let family = model_family(slug.trim()).to_ascii_lowercase();
    let rest = family.strip_prefix("gpt-")?;
    let (ver_str, tier) = match rest.split_once('-') {
        Some((v, t)) if !t.is_empty() => (v, Some(t.to_owned())),
        Some(_) => return None,
        None => (rest, None),
    };
    let mut parts = ver_str.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor = match parts.next() {
        Some(m) => m.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(ParsedGptSlug { major, minor, tier })
}

/// Choose the default Codex model without downgrading newer flagships:
/// 1. Rank preferred tiers (`astra` > `sol` > `terra`) within the highest GPT major version
///    present among non-custom, non-hidden models (picking highest minor within the winning tier).
/// 2. If Codex's own live `isDefault: true` GPT model has a strictly higher major version than
///    that candidate (e.g. a future `gpt-7-nova` or `gpt-7-sol` flagship), keep Codex's live
///    default regardless of tier.
/// 3. If no preferred tier is present, keep Codex's own `isDefault: true`.
pub(super) fn preferred_default(
    mut models: Vec<ServerProviderModel>,
    hidden_slugs: &HashSet<String>,
) -> Vec<ServerProviderModel> {
    let live_default_major = models
        .iter()
        .find(|m| !m.is_custom && m.is_default == Some(true) && !hidden_slugs.contains(&m.slug))
        .and_then(|m| parse_gpt_slug(&m.slug))
        .map(|p| p.major);

    let chosen = models
        .iter()
        .filter(|m| !m.is_custom && !hidden_slugs.contains(&m.slug))
        .filter_map(|m| {
            let parsed = parse_gpt_slug(&m.slug)?;
            let tier_rank = match parsed.preferred_tier()? {
                PreferredTier::Astra => 3u8,
                PreferredTier::Sol => 2u8,
                PreferredTier::Terra => 1u8,
            };
            Some(((parsed.major, tier_rank, parsed.minor), m.slug.as_str()))
        })
        .max_by(|(key_a, _), (key_b, _)| key_a.cmp(key_b))
        .map(|((major, _, _), slug)| (major, slug.to_owned()));

    if let Some((chosen_major, slug)) = chosen {
        // Never downgrade a strictly newer live GPT major generation (e.g. gpt-7-* > gpt-6-*).
        if live_default_major.is_some_and(|live_major| live_major > chosen_major) {
            return models;
        }
        for model in &mut models {
            model.is_default = (model.slug == slug).then_some(true);
        }
    }
    models
}

/// Mark hidden models, models whose `upgrade_target_slug` is present in the catalog, and older
/// versions superseded by a strictly newer non-hidden sibling of the same GPT tier as legacy.
pub(super) fn apply_dynamic_legacy(
    mut models: Vec<ServerProviderModel>,
    hidden_slugs: &HashSet<String>,
) -> Vec<ServerProviderModel> {
    let visible_slugs: HashSet<String> = models
        .iter()
        .filter(|m| !m.is_custom && !hidden_slugs.contains(&m.slug))
        .map(|m| m.slug.clone())
        .collect();

    let mut highest_by_tier: HashMap<Option<String>, (u32, u32)> = HashMap::new();
    for model in &models {
        if model.is_custom || hidden_slugs.contains(&model.slug) {
            continue;
        }
        if let Some(parsed) = parse_gpt_slug(&model.slug) {
            let ver = parsed.version_key();
            let entry = highest_by_tier.entry(parsed.tier).or_insert(ver);
            if ver > *entry {
                *entry = ver;
            }
        }
    }

    for model in &mut models {
        if model.is_custom || model.is_default == Some(true) {
            continue;
        }
        let is_hidden = hidden_slugs.contains(&model.slug);
        let has_present_upgrade = model
            .capabilities
            .as_ref()
            .and_then(|c| c.upgrade_target_slug.as_deref())
            .is_some_and(|target| target != model.slug && visible_slugs.contains(target));
        let superseded_sibling = parse_gpt_slug(&model.slug).is_some_and(|parsed| {
            highest_by_tier
                .get(&parsed.tier)
                .is_some_and(|highest| parsed.version_key() < *highest)
        });
        if is_hidden || has_present_upgrade || superseded_sibling {
            model.is_legacy = Some(true);
        }
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(slug: &str, is_default: bool) -> ServerProviderModel {
        ServerProviderModel {
            slug: slug.into(),
            name: slug.into(),
            short_name: None,
            sub_provider: None,
            aliases: None,
            badge: None,
            is_custom: false,
            is_default: is_default.then_some(true),
            is_legacy: None,
            supports_text_generation: None,
            capabilities: None,
        }
    }

    #[test]
    fn picks_newest_astra_instead_of_downgrading_to_gpt_6_astra() {
        let models = vec![
            mk("gpt-6-astra", false),
            mk("gpt-6.3-astra", true),
            mk("gpt-6.2-sol", false),
            mk("gpt-6.1-terra", false),
        ];
        let hidden = HashSet::new();
        let selected = preferred_default(models, &hidden);
        let default: Vec<_> = selected
            .iter()
            .filter(|m| m.is_default == Some(true))
            .map(|m| m.slug.as_str())
            .collect();
        assert_eq!(default, ["gpt-6.3-astra"]);

        let classified = apply_dynamic_legacy(selected, &hidden);
        assert_eq!(
            classified
                .iter()
                .find(|m| m.slug == "gpt-6-astra")
                .unwrap()
                .is_legacy,
            Some(true)
        );
        assert_eq!(
            classified
                .iter()
                .find(|m| m.slug == "gpt-6.3-astra")
                .unwrap()
                .is_legacy,
            None
        );
    }

    #[test]
    fn auto_upgrades_future_gpt_6_4_astra_and_respects_newer_major_live_default() {
        let hidden = HashSet::new();
        let future_minor = preferred_default(
            vec![mk("gpt-6.3-astra", true), mk("gpt-6.4-astra", false)],
            &hidden,
        );
        assert_eq!(
            future_minor
                .iter()
                .find(|m| m.is_default == Some(true))
                .unwrap()
                .slug,
            "gpt-6.4-astra"
        );

        let future_major_unlisted = preferred_default(
            vec![mk("gpt-6.3-astra", false), mk("gpt-7-nova", true)],
            &hidden,
        );
        assert_eq!(
            future_major_unlisted
                .iter()
                .find(|m| m.is_default == Some(true))
                .unwrap()
                .slug,
            "gpt-7-nova"
        );

        let future_major_preferred_tier = preferred_default(
            vec![mk("gpt-6-astra", false), mk("gpt-7-sol", true)],
            &hidden,
        );
        assert_eq!(
            future_major_preferred_tier
                .iter()
                .find(|m| m.is_default == Some(true))
                .unwrap()
                .slug,
            "gpt-7-sol"
        );
    }

    #[test]
    fn prefers_sol_over_terra_within_same_major_without_downgrading_newer_major() {
        let hidden = HashSet::new();
        let same_major = preferred_default(
            vec![mk("gpt-6.1-terra", true), mk("gpt-6.2-sol", false)],
            &hidden,
        );
        assert_eq!(
            same_major
                .iter()
                .find(|m| m.is_default == Some(true))
                .unwrap()
                .slug,
            "gpt-6.2-sol"
        );

        let newer_major_live = preferred_default(
            vec![mk("gpt-6.1-terra", true), mk("gpt-5.6-sol", false)],
            &hidden,
        );
        assert_eq!(
            newer_major_live
                .iter()
                .find(|m| m.is_default == Some(true))
                .unwrap()
                .slug,
            "gpt-6.1-terra"
        );
    }
}
