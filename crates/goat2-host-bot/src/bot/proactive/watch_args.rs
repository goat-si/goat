//! The rule part of `bot.proactive_update`: what the person's own message lets the main bot change.
//!
//! [super::chat_tool] has already checked that the run holds only the person's messages. That says who started the
//! run, not what was asked for, and a page the bot reads in the same run can suggest things. So a new address and
//! every new word have to stand in the person's message, and a change has to name its rule.

use goat2_contracts::{ProactiveBotSettings, ProactiveWatchRule};
use serde_json::{Value, json};

use goat2_host_gateway::gateway::outbound_webhooks::NetGuard;

use super::channels::{Refusal, names_channel};
use super::run_words::Words;
use super::watches::{self, Change, Draft};
use super::web_watch;
use crate::api::{BotProactiveUpdateArgs, ProactiveWatchAdd};

const MAX_PER_CALL: usize = 10;
/// File names look like addresses ("README.md"), and these endings are also country codes.
const FILE_ENDINGS: [&str; 14] = [
    "md", "rs", "py", "sh", "js", "ts", "tsx", "json", "txt", "toml", "yml", "yaml", "zip", "mov",
];

/// Host, port, path and query of an address: what has to be equal. Scheme, `www.` and a last slash do not count.
fn address_key(raw: &str) -> Option<String> {
    let has_scheme = raw.contains("://");
    let url = url::Url::parse(&if has_scheme {
        raw.to_owned()
    } else {
        format!("https://{raw}")
    })
    .ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() {
        return None;
    }
    let host = url.host_str()?;
    let (_, ending) = host.rsplit_once('.')?;
    if !has_scheme && url.path() == "/" && FILE_ENDINGS.contains(&ending) {
        return None;
    }
    let host = host.strip_prefix("www.").unwrap_or(host);
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
    Some(format!(
        "{host}{port}{}{query}",
        url.path().trim_end_matches('/')
    ))
}

fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || "<>()[]{}\"'`「」『』“”‘’,|".contains(c))
}

/// A token without its last punctuation, whole and up to its first letter of another script: a Korean particle
/// may follow an address without a space.
fn readings(token: &str) -> impl Iterator<Item = &str> {
    let ascii = token
        .split(|c: char| !c.is_ascii())
        .next()
        .unwrap_or_default();
    [token, ascii]
        .into_iter()
        .map(|token| token.trim_end_matches(['.', ';', ':', '!', '?', '…', '。']))
}

/// The addresses written in a message.
fn addresses(text: &str) -> impl Iterator<Item = String> + '_ {
    tokens(text).flat_map(readings).filter_map(address_key)
}

/// Whether `text` names the rule: its whole address, its site written alone, or one of its words outside of any
/// address. A link to another page of the same site does not, or a request about that page could change the rule.
fn names_rule(text: &str, rule: &ProactiveWatchRule) -> bool {
    let address = rule.url.as_deref().and_then(address_key);
    let site = rule.url.as_deref().and_then(web_watch::site);
    let mut words = String::new();
    for token in tokens(text) {
        let written: Vec<String> = readings(token).filter_map(address_key).collect();
        if written.is_empty() {
            words.push_str(token);
        } else if written.iter().any(|key| Some(key) == address.as_ref())
            || readings(token).any(|alone| {
                (site.iter().chain(&rule.terms)).any(|name| alone.eq_ignore_ascii_case(name))
            })
        {
            return true;
        }
        words.push(' ');
    }
    (rule.terms.iter()).any(|term| names_channel(&words, "", term))
}

fn unnamed(message: String) -> Refusal {
    Refusal::new("needs_the_persons_word", message)
}

fn new_rule(
    guard: &NetGuard,
    ask: &ProactiveWatchAdd,
    words: &Words,
    expires_at_ms: Option<i64>,
    now_ms: i64,
) -> Result<ProactiveWatchRule, Refusal> {
    let rule = watches::normalized(
        guard,
        Draft {
            terms: ask.words.clone().unwrap_or_default(),
            url: ask.url.clone(),
            channels: ask.channels.clone().unwrap_or_default(),
            expires_at_ms,
        },
        now_ms,
    )?;
    let said = words.person();
    if let Some(url) = &rule.url {
        let wanted = address_key(url);
        if wanted.is_none()
            || !said
                .iter()
                .any(|text| addresses(text).any(|a| Some(a) == wanted))
        {
            return Err(unnamed(
                "the person has not written this exact address. Ask them to send the address they want watched"
                    .into(),
            ));
        }
    }
    if let Some(term) =
        (rule.terms.iter()).find(|term| !said.iter().any(|text| names_channel(text, "", term)))
    {
        return Err(unnamed(format!(
            "the person has not written \"{term}\". Use their own words; propose other spellings and let them write the ones they want"
        )));
    }
    Ok(rule)
}

/// The rule changes a call asks for. `end_of` reads a time as the other times of the tool are read.
pub(super) fn changes(
    guard: &NetGuard,
    settings: &ProactiveBotSettings,
    args: &BotProactiveUpdateArgs,
    words: &Words,
    end_of: impl Fn(&str) -> Option<i64>,
    now_ms: i64,
) -> Result<Vec<Change>, Refusal> {
    let (add, update, remove) = (
        args.add_watches.as_deref().unwrap_or_default(),
        args.update_watches.as_deref().unwrap_or_default(),
        args.remove_watches.as_deref().unwrap_or_default(),
    );
    let count = add.len() + update.len() + remove.len();
    if count == 0 {
        return Ok(Vec::new());
    }
    if count > MAX_PER_CALL {
        return Err(Refusal::new(
            "invalid_request",
            format!("at most {MAX_PER_CALL} rule changes in one call"),
        ));
    }
    if args.own_choice == Some(true) {
        return Err(unnamed(
            "only the person decides what to look out for; never set ownChoice for a rule".into(),
        ));
    }
    let end = |raw: &str| {
        end_of(raw).ok_or_else(|| {
            Refusal::new(
                "invalid_request",
                "expiresAt must be a time such as 2026-12-31T18:00",
            )
        })
    };
    let named = |id: &str| -> Result<(), Refusal> {
        let rule = (settings.sources.watches.iter())
            .find(|rule| rule.id == id)
            .ok_or_else(|| {
                Refusal::new(
                    "watch_not_found",
                    "no rule has that id; call without fields for the list",
                )
            })?;
        if words.said().any(|text| names_rule(text, rule)) {
            return Ok(());
        }
        Err(unnamed(format!(
            "the person has not named the rule \"{}\". Say which one you mean and change it after they answer",
            watches::label(rule)
        )))
    };
    let mut changes = Vec::new();
    for ask in add {
        let ends = ask.expires_at.as_deref().map(end).transpose()?;
        changes.push(Change::Add(new_rule(guard, ask, words, ends, now_ms)?));
    }
    for ask in update {
        named(&ask.id)?;
        if let Some(muted) = ask.muted {
            changes.push(Change::Mute {
                id: ask.id.clone(),
                muted,
            });
        }
        if let Some(ends) = &ask.expires_at {
            let at_ms = ends.as_deref().map(end).transpose()?;
            changes.push(Change::End {
                id: ask.id.clone(),
                at_ms,
            });
        }
    }
    for id in remove {
        named(id)?;
        changes.push(Change::Remove { id: id.clone() });
    }
    Ok(changes)
}

/// The rules as the bot reads them. The words are the person's own.
pub(super) fn shown(
    settings: &ProactiveBotSettings,
    local_time: impl Fn(i64) -> Option<String>,
    now_ms: i64,
) -> Vec<Value> {
    (settings.sources.watches.iter())
        .map(|rule| {
            json!({
                "id": rule.id,
                "watches": watches::label(rule),
                "kind": if rule.is_web() { "web" } else { "words" },
                "channels": rule.channels,
                "muted": rule.muted,
                "expiresAt": rule.expires_at_ms.and_then(&local_time),
                "expired": rule.expired_at(now_ms),
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "watch_args_tests.rs"]
mod tests;
