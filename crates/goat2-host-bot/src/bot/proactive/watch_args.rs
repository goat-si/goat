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

/// What a message says, with its links kept apart from its words. Nothing inside a link counts as a word or as a
/// second address: whoever made the link chose it, not the person who pasted it.
#[derive(Default)]
struct Written {
    /// The text outside of anything that looks like an address.
    words: String,
    /// [address_key] of each address.
    addresses: Vec<String>,
    /// Sites and names with a dot that were written without a scheme or anything else around them.
    alone: Vec<String>,
}

/// `piece` without the marks around it, and also up to a Korean particle or the like that ends it.
fn readings(piece: &str) -> impl Iterator<Item = &str> {
    let latin = piece.trim_end_matches(|c: char| !c.is_ascii());
    let end = |c: char| ".;:!?,…。、".contains(c);
    let mark = move |c: char| end(c) || "*`\"'()<>[]{}|「」『』“”‘’".contains(c);
    [piece, latin].into_iter().flat_map(move |text| {
        // An address may end in a bracket of its own.
        [text.trim_end_matches(end), text.trim_matches(mark)]
    })
}

fn written(text: &str) -> Written {
    let mut out = Written::default();
    for piece in text.split_whitespace() {
        let dotted = piece.split('.').collect::<Vec<_>>().windows(2).any(|w| {
            w[0].ends_with(char::is_alphanumeric) && w[1].starts_with(char::is_alphanumeric)
        });
        if let Some(at) = piece.find("://") {
            let scheme = piece[..at].trim_end_matches(|c: char| c.is_ascii_alphanumeric());
            // An address inside a link that was pasted without its scheme is part of that link.
            if !scheme.contains(['.', '/']) {
                (out.addresses).extend(readings(&piece[scheme.len()..]).filter_map(address_key));
            }
        } else if dotted || piece.contains('/') {
            for reading in readings(piece) {
                out.alone.push(reading.to_lowercase());
                if let Some(key) = address_key(reading) {
                    out.alone.push(key.clone());
                    out.addresses.push(key);
                }
            }
        } else {
            out.words.push_str(piece);
        }
        // A link stands for one unknown word, so what is around it is not read as one phrase.
        out.words.push_str(if piece.contains(['/', '.']) {
            " \u{fffc} "
        } else {
            " "
        });
    }
    out
}

impl Written {
    fn has_word(&self, term: &str) -> bool {
        names_channel(&self.words, "", term) || self.alone.contains(&term.to_lowercase())
    }

    /// Whether it names the rule: its whole address, as it is or as it is shown, its site written alone, or one of
    /// its words.
    fn names(&self, rule: &ProactiveWatchRule) -> bool {
        let url = rule.url.as_deref();
        let shown = url.map(web_watch::shown_address);
        let whole = [url, shown.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(address_key);
        let site = url.and_then(web_watch::site);
        whole.into_iter().any(|key| self.addresses.contains(&key))
            || site.is_some_and(|site| self.alone.contains(&site))
            || rule.terms.iter().any(|term| self.has_word(term))
    }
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
    let said: Vec<Written> = words.person().iter().map(|text| written(text)).collect();
    if let Some(url) = &rule.url
        && !address_key(url).is_some_and(|key| said.iter().any(|w| w.addresses.contains(&key)))
    {
        return Err(unnamed(
            "the person has not written this exact address. Ask them to send the address they want watched"
                .into(),
        ));
    }
    if let Some(term) = (rule.terms.iter()).find(|term| !said.iter().any(|w| w.has_word(term))) {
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
        if words.said().any(|text| written(text).names(rule)) {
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
