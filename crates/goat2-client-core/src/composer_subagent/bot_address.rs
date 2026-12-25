// Parity-Pair: packages/goat2-client/src/shared/botAddress.ts
//! Which bot a typed "@name" means, with the Korean particles that say who a message is for.
//!
//! 에게, 한테 and 께, also with 만, 도 or 는, turn a name into "to name". 에게서 and 한테서 say who something
//! came from, so they never make a bot the recipient.

use serde::{Deserialize, Serialize};

use super::context_serializer::{
    ComposerContextRecordInput, ComposerContextRecordKind, derived_input,
};

const TO_PARTICLES: [&str; 3] = ["에게", "한테", "께"];
const TO_CONTRACTIONS: [&str; 2] = ["에겐", "한텐"];
const FROM_PARTICLES: [&str; 2] = ["에게서", "한테서"];
const FROM_CONTRACTIONS: [&str; 2] = ["에게선", "한테선"];
const TOPIC_PARTICLES: [&str; 3] = ["만", "도", "는"];

/// A name can hold spaces, so an address is searched this far for its longest match.
const MAX_ADDRESS_CHARS: usize = 256;

/// A name with the particle that addresses it, such as "GOAT" and "에게만".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoreanAddress {
    pub name: String,
    pub particle: String,
}

/// A bot a message can be written to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressableBot {
    /// The bot's id, with or without the machine in front (env::id).
    pub bot_id: String,
    pub name: String,
}

/// Who a hand-typed message is written to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TypedBotAddress {
    /// Nobody else: the message stays in its chat.
    StayInChat,
    /// Another bot. text is the message without the address.
    Bot {
        bot_id: String,
        name: String,
        text: String,
    },
    /// A name that no bot has. The app refuses it, because the wrong bot would read the message.
    Unknown { handle: String },
    /// A name that several bots have. The app refuses it too: the person picks one from the menu.
    Ambiguous { handle: String },
}

/// Splits text at one of particles (which can carry a topic particle) or contractions.
fn split_particle<'a>(
    text: &'a str,
    particles: &[&str],
    contractions: &[&str],
) -> Option<(&'a str, &'a str)> {
    let before = |stem: &'a str, endings: &[&str]| {
        endings.iter().find_map(|ending| stem.strip_suffix(ending))
    };
    let name = TOPIC_PARTICLES
        .iter()
        .filter_map(|topic| text.strip_suffix(topic))
        .find_map(|stem| before(stem, particles))
        .or_else(|| before(text, particles))
        .or_else(|| before(text, contractions))?;
    (!name.trim().is_empty()).then(|| (name, &text[name.len()..]))
}

const HANGUL_BASE: u32 = 0xAC00;

/// Composes decomposed Hangul, the part of Unicode NFC that file names from macOS need.
fn compose_hangul(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let code = ch as u32;
        let last = out.chars().next_back().map_or(0, |c| c as u32);
        let composed = match code {
            0x1161..=0x1175 if (0x1100..=0x1112).contains(&last) => {
                Some(HANGUL_BASE + ((last - 0x1100) * 21 + (code - 0x1161)) * 28)
            }
            0x11A8..=0x11C2
                if (HANGUL_BASE..=0xD7A3).contains(&last)
                    && (last - HANGUL_BASE).is_multiple_of(28) =>
            {
                Some(last + (code - 0x11A7))
            }
            _ => None,
        };
        match composed.and_then(char::from_u32) {
            Some(syllable) => {
                out.pop();
                out.push(syllable);
            }
            None => out.push(ch),
        }
    }
    out
}

/// The name in front of a "to" particle at the end of text, or None when there is none.
pub fn korean_address(text: &str) -> Option<KoreanAddress> {
    let composed = compose_hangul(text);
    split_particle(&composed, &TO_PARTICLES, &TO_CONTRACTIONS).map(|(name, particle)| {
        KoreanAddress {
            name: name.to_owned(),
            particle: particle.to_owned(),
        }
    })
}

fn is_handle_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-')
}

fn clean_handle(value: &str) -> String {
    let composed = compose_hangul(value.trim());
    let words: Vec<&str> = composed
        .trim_start_matches('@')
        .split_whitespace()
        .collect();
    words
        .join("-")
        .chars()
        .filter(|c| is_handle_char(*c))
        .collect()
}

/// The handle a bot is addressed with: its name with hyphens for spaces, else its id, else "bot".
pub fn format_bot_handle(name: &str, bot_id: &str) -> String {
    let cleaned = clean_handle(name);
    let handle = cleaned
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if !handle.is_empty() {
        return handle;
    }
    let fallback = clean_handle(raw_bot_id(bot_id));
    if fallback.is_empty() {
        "bot".to_owned()
    } else {
        fallback
    }
}

fn raw_bot_id(bot_id: &str) -> &str {
    let id = bot_id.trim();
    id.split_once("::").map_or(id, |(_, raw)| raw)
}

fn mention_key(value: &str) -> String {
    compose_hangul(value)
        .trim()
        .trim_start_matches('@')
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

struct BotKeys<'a> {
    bot: &'a AddressableBot,
    /// What the bot is called, the clearest first: its name, its handle, its id and its id without the machine.
    keys: [String; 4],
}

fn keys_of(bots: &[AddressableBot]) -> Vec<BotKeys<'_>> {
    bots.iter()
        .map(|bot| BotKeys {
            bot,
            keys: [
                mention_key(&bot.name),
                mention_key(&format_bot_handle(&bot.name, &bot.bot_id)),
                mention_key(&bot.bot_id),
                mention_key(raw_bot_id(&bot.bot_id)),
            ],
        })
        .collect()
}

enum Named<'a> {
    Nobody,
    One(&'a AddressableBot),
    Several,
}

/// A name goes before a handle and a handle before an id, over all bots: the main bot keeps the id "goat" when it is
/// renamed, and "@GOAT" then means the bot that is called GOAT.
fn bot_with_key<'a>(bots: &[BotKeys<'a>], key: &str) -> Named<'a> {
    let key = key.trim_end();
    if key.is_empty() {
        return Named::Nobody;
    }
    for tier in 0..4 {
        let mut named = bots.iter().filter(|bot| bot.keys[tier] == key);
        if let Some(first) = named.next() {
            return if named.next().is_some() {
                Named::Several
            } else {
                Named::One(first.bot)
            };
        }
    }
    Named::Nobody
}

/// A bot's own name comes first, so a bot whose name ends like a particle stays reachable.
fn bot_addressed<'a>(bots: &[BotKeys<'a>], key: &str) -> Named<'a> {
    match bot_with_key(bots, key) {
        Named::Nobody => split_particle(key, &TO_PARTICLES, &TO_CONTRACTIONS)
            .map_or(Named::Nobody, |(name, _)| bot_with_key(bots, name)),
        named => named,
    }
}

/// Two ids that both name a machine have to agree on it.
fn same_bot(a: &str, b: &str) -> bool {
    if a.contains("::") && b.contains("::") {
        a.trim() == b.trim()
    } else {
        raw_bot_id(a) == raw_bot_id(b)
    }
}

/// The one bot a typed handle names, with or without "@" and a "to" particle. None when several bots have the name.
pub fn find_addressed_bot(handle: &str, bots: &[AddressableBot]) -> Option<AddressableBot> {
    match bot_addressed(&keys_of(bots), &mention_key(handle)) {
        Named::One(bot) => Some(bot.clone()),
        _ => None,
    }
}

fn is_address_punctuation(ch: char) -> bool {
    matches!(
        ch,
        ',' | ':' | ';' | '!' | '?' | '、' | '。' | '，' | '：' | '；' | '！' | '？' | '…'
    )
}

/// Whether a name can end in front of rest. A dot ends one only at the end of a sentence: "@goat.md" is a file.
fn ends_name(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        None => true,
        Some('.') => chars.next().is_none_or(char::is_whitespace),
        Some(ch) => ch.is_whitespace() || is_address_punctuation(ch),
    }
}

fn without_address(rest: &str) -> String {
    rest.strip_prefix('.')
        .unwrap_or(rest)
        .trim_start_matches(is_address_punctuation)
        .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ':'))
        .to_owned()
}

/// Reads a message that starts with "@name". The longest name a bot has wins, then the particle comes off.
/// other_names are what else an "@" can stand for in this chat, such as machines: they are left alone.
pub fn read_typed_bot_address(
    text: &str,
    bots: &[AddressableBot],
    current_bot_id: Option<&str>,
    other_names: &[String],
) -> TypedBotAddress {
    let Some(rest) = text.trim_start().strip_prefix('@') else {
        return TypedBotAddress::StayInChat;
    };
    if !rest.starts_with(is_handle_char) {
        return TypedBotAddress::StayInChat;
    }
    let keys = keys_of(bots);
    let mut ends: Vec<usize> = rest
        .char_indices()
        .take(MAX_ADDRESS_CHARS)
        .take_while(|(_, ch)| !matches!(ch, '\n' | '\r'))
        .filter(|(at, _)| ends_name(&rest[*at..]))
        .map(|(at, _)| at)
        .collect();
    let line_end = rest.find(['\n', '\r']).unwrap_or(rest.len());
    if rest[..line_end].chars().count() <= MAX_ADDRESS_CHARS {
        ends.push(line_end);
    }
    for end in ends.into_iter().rev() {
        let key = mention_key(&rest[..end]);
        match bot_addressed(&keys, &key) {
            Named::One(bot) if current_bot_id.is_some_and(|id| same_bot(id, &bot.bot_id)) => {
                return TypedBotAddress::StayInChat;
            }
            Named::One(bot) => {
                let name = bot.name.trim();
                return TypedBotAddress::Bot {
                    bot_id: bot.bot_id.clone(),
                    name: if name.is_empty() { &bot.bot_id } else { name }.to_owned(),
                    text: without_address(&rest[end..]),
                };
            }
            Named::Several => {
                return TypedBotAddress::Ambiguous {
                    handle: format!("@{}", rest[..end].trim_end()),
                };
            }
            Named::Nobody => {}
        }
        // "@GOAT에게서 받은 파일" talks about the bot.
        if split_particle(&key, &FROM_PARTICLES, &FROM_CONTRACTIONS)
            .is_some_and(|(name, _)| !matches!(bot_with_key(&keys, name), Named::Nobody))
        {
            return TypedBotAddress::StayInChat;
        }
    }

    let handle_end = rest.find(|c| !is_handle_char(c)).unwrap_or(rest.len());
    let followed = rest[handle_end..].chars().next();
    if followed.is_some_and(|c| !c.is_whitespace() && !matches!(c, ',' | ':')) {
        return TypedBotAddress::StayInChat;
    }
    let handle = &rest[..handle_end];
    let key = mention_key(handle);
    let is_other = |name: &String| mention_key(name).replace(' ', "-") == key;
    if other_names.iter().any(is_other) {
        return TypedBotAddress::StayInChat;
    }
    TypedBotAddress::Unknown {
        handle: format!("@{handle}"),
    }
}

/// The spellings besides its name that find a bot in an "@" menu: its handle, and both with the particle the query
/// ends with. A query without a particle adds none, so typing a particle alone lists nobody.
pub fn bot_mention_aliases(query: &str, name: &str, bot_id: &str) -> Vec<String> {
    let name = name.trim();
    let handle = format_bot_handle(name, bot_id);
    let mut out: Vec<String> = Vec::new();
    let mut add = |alias: String| {
        if alias != name && !out.contains(&alias) {
            out.push(alias);
        }
    };
    add(handle.clone());
    if let Some(address) = korean_address(query.trim()) {
        if !name.is_empty() {
            add(format!("{name}{}", address.particle));
        }
        add(format!("{handle}{}", address.particle));
    }
    out
}

/// The record of a bot named inside a message: a link to its own chat. A record whose link is not in the text is
/// left out on send, so an app can pass one for every bot it offers.
pub fn bot_chat_context_record(
    bot_id: &str,
    name: &str,
    chat_thread_id: &str,
) -> ComposerContextRecordInput {
    let (bot_id, name) = (raw_bot_id(bot_id), name.trim());
    let label = if name.is_empty() { bot_id } else { name };
    ComposerContextRecordInput {
        label: Some(label.to_owned()),
        bot_id: Some(bot_id.to_owned()),
        bot_name: Some(label.to_owned()),
        ..derived_input(
            ComposerContextRecordKind::Thread,
            chat_thread_id.to_owned(),
            format!("thr_{chat_thread_id}"),
        )
    }
}

/// The record that sends a message to another bot than its chat's own. The host takes one per message.
pub fn bot_recipient_context_record(bot_id: &str, name: &str) -> ComposerContextRecordInput {
    let (bot_id, name) = (raw_bot_id(bot_id), name.trim());
    let label = if name.is_empty() { bot_id } else { name };
    ComposerContextRecordInput {
        label: Some(label.to_owned()),
        always_attach: true,
        ..derived_input(
            ComposerContextRecordKind::Bot,
            bot_id.to_owned(),
            "bot-target".to_owned(),
        )
    }
}
