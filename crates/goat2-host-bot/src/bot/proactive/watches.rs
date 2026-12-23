//! The rules of what to look out for: adding, changing and removing them, and what they find in channel text.
//!
//! Two callers change them. The person in Settings, through [handle_action], and the main bot on the person's own
//! words, through [super::watch_args]. What a page, a feed or a channel says is only ever matched and quoted.

use goat2_contracts::{
    MAX_PROACTIVE_WATCH_TERM_CHARS, MAX_PROACTIVE_WATCH_TERMS, MAX_PROACTIVE_WATCHES,
    MAX_PROACTIVE_WEB_WATCHES, ProactiveAction, ProactiveBotSettings, ProactiveBriefingItem,
    ProactiveItemWatch, ProactiveSourceKind, ProactiveUrgencyTier, ProactiveWatchKind,
    ProactiveWatchRule,
};
use goat2_host_core::core::Host;
use goat2_host_gateway::gateway::outbound_webhooks::NetGuard;

use super::channels::{Refusal, names_channel};
use super::web_watch;
use crate::bot::HostBots;

/// What [normalized] checks, before an id is given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Draft {
    pub terms: Vec<String>,
    pub url: Option<String>,
    pub channels: Vec<String>,
    pub expires_at_ms: Option<i64>,
}

fn invalid(message: impl Into<String>) -> Refusal {
    Refusal::new("invalid_request", message)
}

/// The rule as it is stored, or what is wrong with it.
pub(super) fn normalized(
    guard: &NetGuard,
    draft: Draft,
    now_ms: i64,
) -> Result<ProactiveWatchRule, Refusal> {
    let mut terms: Vec<String> = Vec::new();
    for raw in &draft.terms {
        let term = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        let chars = term.chars().count();
        if !(2..=MAX_PROACTIVE_WATCH_TERM_CHARS).contains(&chars)
            || term.chars().any(char::is_control)
        {
            return Err(invalid(format!(
                "a word to watch has 2 to {MAX_PROACTIVE_WATCH_TERM_CHARS} characters"
            )));
        }
        if !terms
            .iter()
            .any(|t| t.to_lowercase() == term.to_lowercase())
        {
            terms.push(term);
        }
    }
    if terms.len() > MAX_PROACTIVE_WATCH_TERMS {
        return Err(invalid(format!(
            "a rule takes at most {MAX_PROACTIVE_WATCH_TERMS} words"
        )));
    }
    let url = match draft
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        None if terms.is_empty() => {
            return Err(invalid("a rule needs words to watch or a web address"));
        }
        None => None,
        Some(raw) => Some(web_watch::checked_address(guard, raw)?),
    };
    if url.is_some() && !draft.channels.is_empty() {
        return Err(invalid("a web address and channels cannot be in one rule"));
    }
    if draft.expires_at_ms.is_some_and(|end| end <= now_ms) {
        return Err(invalid("the end of a rule must be in the future"));
    }
    Ok(ProactiveWatchRule {
        id: format!("watch_{}", uuid::Uuid::new_v4().simple()),
        terms,
        url,
        channels: draft.channels,
        muted: false,
        added_at_ms: now_ms,
        expires_at_ms: draft.expires_at_ms,
    })
}

/// One change of the rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Change {
    Add(ProactiveWatchRule),
    Mute { id: String, muted: bool },
    End { id: String, at_ms: Option<i64> },
    Remove { id: String },
}

fn rule_mut<'a>(
    rules: &'a mut [ProactiveWatchRule],
    id: &str,
) -> Result<&'a mut ProactiveWatchRule, Refusal> {
    rules.iter_mut().find(|rule| rule.id == id).ok_or_else(|| {
        Refusal::new(
            "watch_not_found",
            "no rule has that id; the list has the ids",
        )
    })
}

pub(super) fn apply(
    settings: &mut ProactiveBotSettings,
    change: &Change,
    now_ms: i64,
) -> Result<(), Refusal> {
    let sources = &settings.sources;
    let listed = |key: &String| {
        ProactiveSourceKind::CHANNEL_SOURCES.iter().any(|source| {
            (sources.channel_ids(*source).iter())
                .any(|id| source.channel_key(id).as_ref() == Some(key))
        })
    };
    match change {
        Change::Add(rule) => {
            if let Some(missing) = rule.channels.iter().find(|key| !listed(key)) {
                return Err(invalid(format!(
                    "{missing} is not a watched channel; add it with addChannels first"
                )));
            }
            let rules = &mut settings.sources.watches;
            let same = |r: &&ProactiveWatchRule| {
                r.url == rule.url && r.terms == rule.terms && r.channels == rule.channels
            };
            if rules.iter().find(same).is_some() {
                return Err(Refusal::new(
                    "already_watched",
                    "there is already a rule for this; change that one",
                ));
            }
            let web = rules.iter().filter(|r| r.is_web()).count();
            if rules.len() >= MAX_PROACTIVE_WATCHES
                || (rule.is_web() && web >= MAX_PROACTIVE_WEB_WATCHES)
            {
                return Err(Refusal::new(
                    "too_many_watches",
                    format!(
                        "at most {MAX_PROACTIVE_WATCHES} rules, {MAX_PROACTIVE_WEB_WATCHES} of them web addresses; remove one first"
                    ),
                ));
            }
            rules.push(rule.clone());
        }
        Change::Mute { id, muted } => rule_mut(&mut settings.sources.watches, id)?.muted = *muted,
        Change::End { id, at_ms } => {
            if at_ms.is_some_and(|end| end <= now_ms) {
                return Err(invalid("the end of a rule must be in the future"));
            }
            rule_mut(&mut settings.sources.watches, id)?.expires_at_ms = *at_ms;
        }
        Change::Remove { id } => {
            rule_mut(&mut settings.sources.watches, id)?;
            settings.sources.watches.retain(|rule| rule.id != *id);
        }
    }
    Ok(())
}

/// The rule as the person knows it: its address without the query, or its words.
pub(super) fn label(rule: &ProactiveWatchRule) -> String {
    let words = rule.terms.join(", ");
    match rule.url.as_deref().map(web_watch::shown_address) {
        Some(address) if words.is_empty() => address,
        Some(address) => format!("{address} ({words})"),
        None => words,
    }
}

/// Whether `text` names the rule: one of its words, or its site.
pub(super) fn names_rule(text: &str, rule: &ProactiveWatchRule) -> bool {
    let site = rule.url.as_deref().and_then(web_watch::site);
    rule.terms
        .iter()
        .chain(&site)
        .any(|name| names_channel(text, "", name))
}

/// Whether `term` stands in `text`. A term of Latin letters and digits is a whole word there; other scripts
/// write particles on, so for them it may be part of one.
pub(super) fn contains_term(text: &str, term: &str) -> bool {
    let (text, term) = (text.to_lowercase(), term.to_lowercase());
    let word = |c: char| c.is_ascii_alphanumeric();
    text.match_indices(&term).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + term.len()..].chars().next();
        !(term.starts_with(word) && before.is_some_and(word)
            || term.ends_with(word) && after.is_some_and(word))
    })
}

/// What a channel message is worth.
pub(super) struct Signal {
    pub urgency: ProactiveUrgencyTier,
    pub why: String,
    pub needs_draft: bool,
    pub watch: Option<ProactiveItemWatch>,
}

/// The rules that look at one channel now.
pub(super) fn rules_for(
    settings: &ProactiveBotSettings,
    channel_key: &str,
    now_ms: i64,
) -> Vec<ProactiveWatchRule> {
    (settings.sources.watches.iter())
        .filter(|rule| !rule.is_web() && rule.active_at(now_ms))
        .filter(|rule| rule.channels.is_empty() || rule.channels.iter().any(|k| k == channel_key))
        .cloned()
        .collect()
}

/// The person's own rules first, then the general signals. A match alone never asks for a reply draft: what
/// someone writes in a channel must not start an answer because a word is in it.
pub(super) fn signal(text: &str, rules: &[ProactiveWatchRule]) -> Option<Signal> {
    let general = super::harvester::classify_passive_channel_text(text);
    let hit = rules.iter().find_map(|rule| {
        let term = rule.terms.iter().find(|term| contains_term(text, term))?;
        Some((rule, term))
    });
    match (hit, general) {
        (None, None) => None,
        (None, Some((urgency, why, needs_draft))) => Some(Signal {
            urgency,
            why: why.into(),
            needs_draft,
            watch: None,
        }),
        (Some((rule, term)), general) => Some(Signal {
            urgency: ProactiveUrgencyTier::Interrupt,
            why: format!("You asked to watch for \"{term}\""),
            needs_draft: general.is_some_and(|(_, _, needs_draft)| needs_draft),
            // Without the rule a generally important message would still be told.
            watch: general.is_none().then(|| ProactiveItemWatch {
                rule_id: rule.id.clone(),
                kind: ProactiveWatchKind::Keyword,
            }),
        }),
    }
}

/// Whether an item's rule was muted, removed or has ended since it was found.
pub(super) fn is_dropped(
    settings: &ProactiveBotSettings,
    item: &ProactiveBriefingItem,
    now_ms: i64,
) -> bool {
    item.watch.as_ref().is_some_and(|watch| {
        !(settings.sources.watches.iter())
            .any(|rule| rule.id == watch.rule_id && rule.active_at(now_ms))
    })
}

/// A rule action from Settings, checked. A web address is read once first, before any lock or write ticket is
/// taken, so the person learns at once when it cannot be read.
pub(super) async fn prepare(
    host: &Host,
    action: &ProactiveAction,
    now_ms: i64,
) -> Result<Option<(Change, Option<web_watch::Read>)>, Refusal> {
    Ok(Some(match action {
        ProactiveAction::AddWatch {
            terms,
            url,
            channels,
            expires_at_ms,
        } => {
            let draft = Draft {
                terms: terms.clone(),
                url: url.clone(),
                channels: channels.clone(),
                expires_at_ms: *expires_at_ms,
            };
            let guard = host.bot_services().proactive.web_guard();
            let rule = normalized(&guard, draft, now_ms)?;
            let read = web_watch::first_read(host, &rule, now_ms).await?;
            (Change::Add(rule), read)
        }
        ProactiveAction::SetWatchMuted { watch_id, muted } => (
            Change::Mute {
                id: watch_id.clone(),
                muted: *muted,
            },
            None,
        ),
        ProactiveAction::RemoveWatch { watch_id } => (
            Change::Remove {
                id: watch_id.clone(),
            },
            None,
        ),
        // "Mute" on a message about a web address, also from an app that does not know rules.
        ProactiveAction::MuteSource {
            source_id, muted, ..
        } if (host
            .settings_store()
            .get()
            .proactive_bot
            .sources
            .watches
            .iter())
        .any(|rule| rule.id == source_id.trim()) =>
        {
            let id = source_id.trim().to_owned();
            (Change::Mute { id, muted: *muted }, None)
        }
        _ => return Ok(None),
    }))
}

/// Saves a change from Settings. What a removed or muted rule had already found is not sent any more.
pub(super) fn save(
    host: &Host,
    change: &Change,
    read: Option<web_watch::Read>,
    now_ms: i64,
) -> Result<(), Refusal> {
    let mut why_not = None;
    let saved = host.settings_store().update(|s| {
        let mut next = s.proactive_bot.clone();
        match apply(&mut next, change, now_ms) {
            Ok(()) => s.proactive_bot = next,
            Err(why) => why_not = Some(why),
        }
    });
    if let Some(why) = why_not {
        return Err(why);
    }
    let saved = saved.map_err(|why| Refusal::new("not_saved", why))?;
    let reads: Vec<_> = read.into_iter().collect();
    after_save(host, &saved.proactive_bot, &reads, now_ms);
    Ok(())
}

pub(super) fn after_save(
    host: &Host,
    saved: &ProactiveBotSettings,
    reads: &[web_watch::Read],
    now_ms: i64,
) {
    let Ok(store) = host.bot_services().proactive.store(host) else {
        return;
    };
    let kept = (reads.iter()).try_for_each(|read| store.upsert_watermark(&read.mark));
    if let Err(error) = kept.and_then(|()| store.retire_watches(saved, now_ms)) {
        tracing::debug!(%error, "left for the next check");
    }
}

#[cfg(test)]
#[path = "watches_tests.rs"]
mod tests;
