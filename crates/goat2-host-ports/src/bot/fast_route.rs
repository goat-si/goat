//! B-13 Part A: opt-in fast-tier model routing. A person's quick message (the unchanged
//! [super::fast_tier::classify_fast_tier] already says [TurnTier::FastTier]) may run on a fast
//! sibling model of the bot's **own provider instance**, or on a lower reasoning effort of the
//! bot's own model, only when the bot's [BotFastRoutingConfig::enabled] is true.
//!
//! [resolve_fast_route] answers None ("keep the primary model") whenever any rule says no:
//!
//! - the turn is not a person's own quick message (automated, agent, child, routine, webhook,
//!   peer and briefed turns all keep the primary), or the person pinned this thread's model or
//!   this reply's model;
//! - the classifier says [TurnTier::Standard];
//! - the message holds more than [MAX_QUESTION_MARKS] question marks, or starts with a
//!   continuation phrase ([CONTINUATION_PHRASES]: "yes", "ok", "continue", "계속", ...), which
//!   usually asks the bot to carry on with real work;
//! - no candidate passes: an explicit [BotFastRoutingConfig::fast_model] must be in the same
//!   instance's catalog and not refused; otherwise the first non-custom,
//!   non-refused catalog model whose slug carries a fast marker ([FAST_MODEL_MARKERS]) as a
//!   whole token is taken. Either way the session's context must fit in
//!   [MAX_CONTEXT_SHARE] of the candidate's context window. Never another instance, never a
//!   vendor-prefix guess.
//!
//! Switching models drops the parent's effort/variant options ([DROPPED_OPTION_IDS]) and keeps
//! only options the candidate offers. The effort-only fallback ([FastRouteKind::EffortDowngrade])
//! needs [BotFastRoutingConfig::allow_effort_downgrade], no effort the person pinned, and a
//! `low` (else `none`) value the model's catalog offers.
//!
//! A fast route never means a faster billing tier: every routed selection runs on the standard
//! service tier ([STANDARD_SERVICE_TIER]). The primary's billing options ([BILLING_OPTION_IDS]:
//! `serviceTier`, where Codex Fast is `priority` or `fast`, and the `fastMode` switch, which
//! Codex and Claude read as Fast) are never carried. A model whose catalog offers a tier menu gets
//! the standard tier pinned, and a model that offers the `fastMode` switch gets it pinned off. A
//! model whose tier menu lacks the standard tier, or whose `fastMode` is not a plain switch, is
//! never a route.
//!
//! The rules are the same for every thread kind: a thread routes only when its owner opted in
//! with an enabled config. Today the only opt-in source is a bot's
//! `BotProfile.fastRouting`; every other thread (coding threads included) has none and keeps
//! its model and tier untouched.

use goat2_contracts::{
    BotFastRoutingConfig, FallbackKind, FallbackReason, ModelSelection, ProviderInstanceId,
    ProviderOptionSelection, ProviderOptionSelectionValue,
};

use super::fast_tier::TurnTier;

/// The fullest a candidate's context window may be for a fast route.
pub const MAX_CONTEXT_SHARE: f64 = 0.60;
/// More question marks than this is a list of questions, not a quick one.
pub const MAX_QUESTION_MARKS: usize = 2;
/// A message starting with one of these usually asks the bot to carry on with work.
pub const CONTINUATION_PHRASES: &[&str] =
    &["yes", "ok", "continue", "proceed", "응", "계속", "진행해"];
/// Whole slug tokens that mark a fast model.
pub const FAST_MODEL_MARKERS: &[&str] = &[
    "haiku", "flash", "mini", "nano", "lite", "small", "fast", "instant", "spark", "turbo", "air",
];
/// The option id of a model's reasoning effort.
pub const EFFORT_OPTION_ID: &str = "reasoningEffort";
/// The option id of a model's billing tier (Codex Fast is its `priority` choice).
pub const SERVICE_TIER_OPTION_ID: &str = "serviceTier";
/// The tier every fast-routed turn runs on.
pub const STANDARD_SERVICE_TIER: &str = "default";
/// The option id of the boolean Fast switch (Codex reads `true` as the `fast` tier).
pub const FAST_MODE_OPTION_ID: &str = "fastMode";
/// Options that choose how a turn is billed; a fast route never carries the primary's.
pub const BILLING_OPTION_IDS: &[&str] = &[SERVICE_TIER_OPTION_ID, FAST_MODE_OPTION_ID];
/// Parent options a switched model never inherits.
pub const DROPPED_OPTION_IDS: &[&str] = &[
    EFFORT_OPTION_ID,
    "variant",
    "thinking",
    SERVICE_TIER_OPTION_ID,
    FAST_MODE_OPTION_ID,
];
/// The effort values the fallback tries, in order.
pub const DOWNGRADE_EFFORTS: &[&str] = &["low", "none"];

/// One option a catalog model offers: a select's choice ids, or `None` for a boolean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogOption {
    pub id: String,
    pub choices: Option<Vec<String>>,
}

/// One model of the bot's own provider instance catalog, as the host sees it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogModel {
    pub slug: String,
    pub is_custom: bool,
    /// The host's model policy would refuse it now (retired, unavailable, ...).
    pub refused: bool,
    pub context_window_tokens: Option<u64>,
    pub options: Vec<CatalogOption>,
}

/// What the routing looks at for one turn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FastRouteTurn<'a> {
    /// The unchanged classifier's answer for this message.
    pub tier: TurnTier,
    pub text: &'a str,
    /// One person's own message (local UI or a chat channel), never an agent's or a routine's.
    pub from_person: bool,
    /// The turn carries the bot's session brief.
    pub briefed: bool,
    /// The person chose this thread's model (it differs from the bot's default) or this reply's.
    pub model_pinned: bool,
    /// The person chose the reasoning effort the turn would run with.
    pub effort_pinned: bool,
    /// Tokens the session's context holds, when known.
    pub used_tokens: Option<u64>,
}

/// How a fast route changes the turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastRouteKind {
    /// A fast sibling model of the same provider instance.
    SiblingModel,
    /// The bot's own model at a lower reasoning effort.
    EffortDowngrade,
}

/// The selection a quick message runs on instead of the primary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastRoute {
    pub selection: ModelSelection,
    pub kind: FastRouteKind,
}

/// What a fast-routed turn runs on, and the reason `run.accepted.actualExecution` records.
pub type FastPick = (ModelSelection, FallbackReason);

/// Why a turn keeps its primary model before any candidate is looked at (None: look).
pub fn skip_reason(
    config: &BotFastRoutingConfig,
    turn: &FastRouteTurn<'_>,
) -> Option<&'static str> {
    if !config.enabled {
        return Some("off");
    }
    if !turn.from_person || turn.briefed {
        return Some("not_a_person_quick_turn");
    }
    if turn.model_pinned {
        return Some("model_pinned");
    }
    if turn.tier != TurnTier::FastTier {
        return Some("standard_tier");
    }
    if turn.text.matches('?').count() > MAX_QUESTION_MARKS {
        return Some("many_questions");
    }
    if starts_with_continuation(turn.text) {
        return Some("continuation");
    }
    None
}

/// Whether the message, trimmed and lowercased, starts with a continuation phrase. ASCII phrases
/// need a word boundary after them ("ok!" and "ok go" match, "okra" does not); Korean phrases
/// match as a prefix, since Korean attaches endings ("계속해", "응응").
pub fn starts_with_continuation(text: &str) -> bool {
    let lower = text.trim().to_lowercase();
    let lower = lower.trim_start_matches(|c: char| !c.is_alphanumeric());
    CONTINUATION_PHRASES.iter().any(|phrase| {
        let Some(rest) = lower.strip_prefix(phrase) else {
            return false;
        };
        !phrase.is_ascii() || !rest.chars().next().is_some_and(|c| c.is_alphanumeric())
    })
}

/// Whether `slug` carries a fast marker as a whole token: preceded by the start or one of
/// `-_/. `, followed by the end, one of `-_/. ` or a digit ("claude-haiku-4", "gpt-5-mini",
/// "gemini-2.5-flash", "o4-mini", "flash2"; never "gemini" or "airline").
pub fn has_fast_marker(slug: &str) -> bool {
    let lower = slug.to_lowercase();
    let sep = |c: char| matches!(c, '-' | '_' | '/' | '.' | ' ');
    FAST_MODEL_MARKERS.iter().any(|marker| {
        lower.match_indices(marker).any(|(at, _)| {
            let before = lower[..at].chars().next_back();
            let after = lower[at + marker.len()..].chars().next();
            before.is_none_or(sep) && after.is_none_or(|c| sep(c) || c.is_ascii_digit())
        })
    })
}

fn fits(model: &CatalogModel, used_tokens: Option<u64>) -> bool {
    match (model.context_window_tokens, used_tokens) {
        (Some(window), Some(used)) if window > 0 => {
            used as f64 <= window as f64 * MAX_CONTEXT_SHARE
        }
        _ => false,
    }
}

fn option_value_str(value: &ProviderOptionSelectionValue) -> Option<String> {
    match value {
        ProviderOptionSelectionValue::Text(text) => Some(text.clone()),
        ProviderOptionSelectionValue::Flag(_) => None,
    }
}

fn offers(model: &CatalogModel, option: &ProviderOptionSelection) -> bool {
    model.options.iter().any(|o| {
        o.id == option.id
            && match &o.choices {
                None => true,
                Some(choices) => {
                    option_value_str(&option.value).is_some_and(|v| choices.contains(&v))
                }
            }
    })
}

/// The billing options a fast-routed turn on `model` runs with: the standard tier when the
/// model's catalog has a tier menu offering it, `fastMode` off when it offers that switch, and
/// Err when its tier menu lacks the standard tier or its `fastMode` is not a plain switch (the
/// route could run on a faster, dearer tier).
fn standard_billing(model: &CatalogModel) -> Result<Vec<ProviderOptionSelection>, ()> {
    let mut pinned = Vec::new();
    for option in &model.options {
        match (option.id.as_str(), &option.choices) {
            (SERVICE_TIER_OPTION_ID, Some(choices))
                if choices.iter().any(|c| c == STANDARD_SERVICE_TIER) =>
            {
                pinned.push(ProviderOptionSelection {
                    id: SERVICE_TIER_OPTION_ID.into(),
                    value: ProviderOptionSelectionValue::Text(STANDARD_SERVICE_TIER.into()),
                });
            }
            (FAST_MODE_OPTION_ID, None) => pinned.push(ProviderOptionSelection {
                id: FAST_MODE_OPTION_ID.into(),
                value: ProviderOptionSelectionValue::Flag(false),
            }),
            (id, _) if BILLING_OPTION_IDS.contains(&id) => return Err(()),
            _ => {}
        }
    }
    Ok(pinned)
}

/// The primary's options a switched model keeps: never effort, variant or billing, only those it
/// offers; plus the model's standard billing ([standard_billing]).
fn carried_options(
    primary: &ModelSelection,
    to: &CatalogModel,
) -> Option<Vec<ProviderOptionSelection>> {
    let mut kept: Vec<_> = primary
        .options
        .iter()
        .flatten()
        .filter(|o| !DROPPED_OPTION_IDS.contains(&o.id.as_str()) && offers(to, o))
        .cloned()
        .collect();
    kept.extend(standard_billing(to).unwrap_or_default());
    (!kept.is_empty()).then_some(kept)
}

/// Decides the fast route of one turn (see the module docs); None keeps the primary.
/// `catalog_instance` names the instance `catalog` belongs to: any other instance than the
/// primary's answers None.
pub fn resolve_fast_route(
    config: &BotFastRoutingConfig,
    turn: &FastRouteTurn<'_>,
    primary: &ModelSelection,
    catalog_instance: &ProviderInstanceId,
    catalog: &[CatalogModel],
) -> Option<FastRoute> {
    if skip_reason(config, turn).is_some() || *catalog_instance != primary.instance_id {
        return None;
    }
    let usable = |m: &&CatalogModel| {
        m.slug != primary.model
            && !m.refused
            && fits(m, turn.used_tokens)
            && standard_billing(m).is_ok()
    };
    let candidate = match &config.fast_model {
        Some(explicit) => catalog.iter().filter(|m| &m.slug == explicit).find(usable),
        // A primary that is already a fast model has no faster sibling to look for.
        None if has_fast_marker(&primary.model) => None,
        None => catalog
            .iter()
            .filter(|m| !m.is_custom && has_fast_marker(&m.slug))
            .find(usable),
    };
    if let Some(model) = candidate {
        return Some(FastRoute {
            selection: ModelSelection {
                instance_id: primary.instance_id.clone(),
                model: model.slug.clone(),
                options: carried_options(primary, model),
            },
            kind: FastRouteKind::SiblingModel,
        });
    }
    effort_downgrade(config, turn, primary, catalog)
}

fn effort_downgrade(
    config: &BotFastRoutingConfig,
    turn: &FastRouteTurn<'_>,
    primary: &ModelSelection,
    catalog: &[CatalogModel],
) -> Option<FastRoute> {
    if !config.allow_effort_downgrade || turn.effort_pinned {
        return None;
    }
    let own = catalog
        .iter()
        .find(|m| m.slug == primary.model && !m.refused)?;
    let billing = standard_billing(own).ok()?;
    let choices = own
        .options
        .iter()
        .find(|o| o.id == EFFORT_OPTION_ID)?
        .choices
        .as_ref()?;
    let target = DOWNGRADE_EFFORTS
        .iter()
        .find(|e| choices.iter().any(|c| c == *e))?;
    let current = primary
        .options
        .iter()
        .flatten()
        .find(|o| o.id == EFFORT_OPTION_ID)
        .and_then(|o| option_value_str(&o.value));
    if current
        .as_deref()
        .is_some_and(|c| DOWNGRADE_EFFORTS.contains(&c))
    {
        return None;
    }
    let mut options: Vec<ProviderOptionSelection> = primary
        .options
        .iter()
        .flatten()
        .filter(|o| o.id != EFFORT_OPTION_ID && !BILLING_OPTION_IDS.contains(&o.id.as_str()))
        .cloned()
        .collect();
    options.push(ProviderOptionSelection {
        id: EFFORT_OPTION_ID.into(),
        value: ProviderOptionSelectionValue::Text((*target).into()),
    });
    options.extend(billing);
    Some(FastRoute {
        selection: ModelSelection {
            instance_id: primary.instance_id.clone(),
            model: primary.model.clone(),
            options: Some(options),
        },
        kind: FastRouteKind::EffortDowngrade,
    })
}

/// `why` when it says the run was fast-routed.
pub fn fast_why(why: Option<&FallbackReason>) -> Option<&FallbackReason> {
    why.filter(|why| why.kind == FallbackKind::FastRoute)
}

#[cfg(test)]
#[path = "fast_route_tests.rs"]
mod tests;
