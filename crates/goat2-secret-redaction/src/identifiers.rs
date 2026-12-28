//! Pseudonyms for identifiers that name a person, a device or a network in text that leaves the machine: problem reports,
//! support bundles and the mobile diagnostics export.
//!
//! These are not credentials, so [crate::redact_text] keeps them: the local log needs them. An export replaces each one by a
//! numbered marker ("[DEVICE_1]", "[IP_2]"). The same value has the same marker within one export, so a reader can still follow
//! one phone or one chat through a report, and the number says nothing about the value.
//!
//! Three things find an identifier: its shape (addresses, UDIDs, Slack and Telegram ids), the name in front of it ("chat_id=",
//! a JSON key), and an earlier find of the same value. The last one also catches the short forms people write of a long id.
//!
//! A commit id has the shape of an old UDID or of a MAC address, and a version can have the shape of an address. What stands in
//! front of them decides ("commit", "version"), and a value that anything names as a device is never a commit.
//!
//! packages/goat2-client/src/shared/identifiers.ts answers the shared cases alike. It does not know the commit and version rules,
//! the ids in links and lists, and the interface names yet.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

/// What an identifier names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IdentifierKind {
    Device,
    Ip,
    Mac,
    Chat,
    Person,
}

impl IdentifierKind {
    const fn marker(self) -> &'static str {
        match self {
            Self::Device => "DEVICE",
            Self::Ip => "IP",
            Self::Mac => "MAC",
            Self::Chat => "CHAT",
            Self::Person => "PERSON",
        }
    }
}

/// Shortest value that is looked for again where nothing announces it. A shorter one could be any word or count.
const MIN_KNOWN: usize = 5;
/// The same for the name of a person or chat, which a field called an id.
const MIN_NAME: usize = 3;
/// Values of such fields that are words of the report itself and name nobody.
const COMMON_NAMES: &[&str] = &[
    "admin", "agent", "app", "bot", "discord", "error", "general", "goat", "group", "guest",
    "host", "imessage", "main", "nightly", "owner", "person", "phone", "root", "self", "signal",
    "slack", "stable", "system", "telegram", "test", "user", "web", "whatsapp",
];
/// Shortest start or end of a device id that counts as its short form, and the same next to an ellipsis.
const MIN_SHORT: usize = 6;
const MIN_ELIDED: usize = 4;
/// Most device ids whose short forms are looked for. A report names a handful.
const MAX_SHORTENED: usize = 64;
/// Most groups looked at in one run of colons, so a hostile run costs no more than its length.
const MAX_GROUPS: usize = 24;

fn regex(pattern: &str) -> Regex {
    match Regex::new(pattern) {
        Ok(regex) => regex,
        Err(err) => panic!("an identifier pattern does not compile: {err}"),
    }
}

macro_rules! pattern {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| regex($pattern));
    };
}

// A name, a separator and a value: "chat_id: -100123", "udid=\"0000\"", "deviceId\":\"x\"".
#[rustfmt::skip]
pattern!(LABELLED, r#"([A-Za-z][A-Za-z0-9_-]{1,40})(\\?["']?[ \t]{0,4}(?:=|:)[ \t]{0,4}(?:Some\()?\\?["']?)([^\s"'\\,;()\[\]{}<>]+)"#);
// The same without a separator, for a value that is a number: "chat 123456789".
pattern!(
    COUNTED,
    r"(?i)\b(chat|person|user|sender|channel|telegram|discord)( )(-?[0-9]{5,20})"
);
// A chat address of a messenger: a phone number or group id at one of its servers.
pattern!(
    JID,
    r"(?i)[0-9]{5,}(?:[-:.][0-9]+)*@(?:s\.whatsapp\.net|c\.us|g\.us|lid|broadcast|newsletter)"
);
pattern!(
    UDID,
    r"[0-9A-Fa-f]{8}-[0-9A-Fa-f]{16}|[0-9A-Fa-f]{40}|bridge-[0-9A-Fa-f]{16}"
);
// Apple tools write simulator ids in capitals. The ids of this app are lowercase.
pattern!(
    UUID,
    r"[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}"
);
pattern!(
    MAC,
    r"[0-9A-Fa-f]{1,2}(?::[0-9A-Fa-f]{1,2}){5}|[0-9A-Fa-f]{2}(?:-[0-9A-Fa-f]{2}){5}|[0-9A-Fa-f]{4}\.[0-9A-Fa-f]{4}\.[0-9A-Fa-f]{4}|[0-9A-Fa-f]{12}"
);
pattern!(
    IPV6,
    r"([0-9A-Fa-f]*:[0-9A-Fa-f]*:[0-9A-Fa-f:.]*)(%[A-Za-z0-9_.~-]+)?"
);
// A MAC address without separators after the name of an interface. There it can also be all digits.
pattern!(
    INTERFACE,
    r"(?i)\b((?:(?:mac|hardware|ethernet|wi-?fi|bluetooth)[ _-]addr(?:ess)?|mac|bssid|hwaddr|lladdr|ether)[ \t]{1,4})([0-9a-f]{12}|[0-9a-f]{4}\.[0-9a-f]{4}\.[0-9a-f]{4})"
);
// The form of a switch after the name of a network card. Digits without dots are counters there.
pattern!(
    CARD,
    r"(?i)\b((?:eth|en|wlan|wl|bond|br)[0-9][0-9a-z]{0,6}[ \t]{0,2}[:=]?[ \t]{0,4})([0-9a-f]{4}\.[0-9a-f]{4}\.[0-9a-f]{4})"
);
// The ids in a link to a chat or in a route of a messenger. Discord writes the server, the channel and the message in a row.
pattern!(
    LINK,
    r"(?i)(/(?:channels|guilds)/(?:@me/)?|\bt\.me/c/)(-?[0-9]{5,20}(?:/[0-9]{5,20})*)"
);
// The id after the name of a messenger. Shorter numbers are dates and counts in a path.
pattern!(ROUTE, r"(?i)\b((?:discord|telegram)/)(-?[0-9]{9,20})");
// The ids git writes in full, and the length of the short ones that look like a MAC address.
pattern!(COMMIT, r"[0-9A-Fa-f]{40}|[0-9A-Fa-f]{12}");
pattern!(HEX, r"[0-9A-Fa-f]{40,}");
pattern!(STAND_IN, r"zq([0-9]{6})(?:zq){16}");
pattern!(MARKER, r"\[(DEVICE|IP|MAC|CHAT|PERSON)_([0-9]{1,6})\]");
pattern!(IPV4, r"[0-9]{1,3}(?:\.[0-9]{1,3}){3}");
// Slack ids, Telegram supergroups and the 17 to 20 digit ids of Discord.
pattern!(CHAT, r"[CDGTUW][A-Z0-9]{8,11}|-100[0-9]{9,11}|[0-9]{17,20}");
pattern!(PHONE, r"\+[1-9][0-9]{7,14}");
pattern!(
    SHORT,
    r"(…|\.\.\.)?([0-9A-Za-z]+(?:[-_][0-9A-Za-z]+)*)(…|\.\.\.)?"
);

/// A name in lowercase and without the "_" and "-" between its words.
fn joined(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '_' | '-'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The name of one item of a list: "deviceIds" holds a "deviceId" and "macAddresses" a "macAddress".
pub fn singular(name: &str) -> &str {
    name.strip_suffix("sses")
        .map(|start| &name[..start.len() + 2])
        .or_else(|| name.strip_suffix(['s', 'S']))
        .unwrap_or(name)
}

/// The kind of value a field of this name holds. True when the name alone decides; else the value has to look like an id.
fn named(name: &str) -> Option<(IdentifierKind, bool)> {
    let plain = joined(name);
    let certain = |kind| Some((kind, true));
    let maybe = |kind| Some((kind, false));
    match plain.as_str() {
        "deviceid" | "deviceserial" | "serial" | "serialnumber" | "ecid" | "imei"
        | "hardwareuuid" => certain(IdentifierKind::Device),
        "device" | "phone" | "simulator" => maybe(IdentifierKind::Device),
        "mac" | "bssid" | "hwaddr" | "wifimac" | "bluetoothmac" | "btmac" | "ethernetmac"
        | "wifiaddress" | "bluetoothaddress" | "ethernetaddress" | "hardwareaddress" => {
            maybe(IdentifierKind::Mac)
        }
        "chatid" | "channelid" | "conversationid" | "guildid" | "teamid" | "roomid" | "groupid"
        | "topicid" | "jid" => certain(IdentifierKind::Chat),
        "chat" | "channel" | "conversation" | "telegram" | "tg" | "discord" | "slack"
        | "whatsapp" | "signal" => maybe(IdentifierKind::Chat),
        "personid" | "userid" | "senderid" | "memberid" | "authorid" | "contactid"
        | "phonenumber" => certain(IdentifierKind::Person),
        "person" | "user" | "sender" => maybe(IdentifierKind::Person),
        other if other.ends_with("udid") || other.ends_with("deviceid") => {
            certain(IdentifierKind::Device)
        }
        other if other.ends_with("macaddr") || other.ends_with("macaddress") => {
            maybe(IdentifierKind::Mac)
        }
        other if other.ends_with("userid") => certain(IdentifierKind::Person),
        other if other.ends_with("chatid") || other.ends_with("channelid") => {
            certain(IdentifierKind::Chat)
        }
        other if names_messenger_chat(other) => maybe(IdentifierKind::Chat),
        _ => None,
    }
}

/// "telegramchat", "slackchannel": a messenger and what it calls a chat.
fn names_messenger_chat(name: &str) -> bool {
    ["telegram", "slack", "discord", "whatsapp", "signal", "tg"]
        .iter()
        .filter_map(|messenger| name.strip_prefix(messenger))
        .any(|rest| {
            matches!(
                rest,
                "chat" | "channel" | "group" | "guild" | "team" | "room"
            )
        })
}

/// Whether the value of this name is a commit id. "sha1", "hash" and "digest" also name a password hash, so they do not count.
fn names_commit(name: &str) -> bool {
    matches!(name, "commits" | "githash" | "rev" | "git" | "head" | "oid")
        || ["commit", "commitid", "commithash", "sha", "revision"]
            .iter()
            .any(|end| name.ends_with(end))
}

fn names_version(name: &str) -> bool {
    matches!(name, "ver" | "versions")
        || name.ends_with("version")
            && !["conversion", "inversion"]
                .iter()
                .any(|word| name.ends_with(word))
}

/// Whether these four numbers can be a version. Most addresses have a number of three digits, and an address of a home or company
/// network stays an address wherever it is written.
fn is_version_number(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.octets().iter().all(|number| *number < 100)
        && !(ip.is_private() || ip.is_link_local() || a == 100 && (64..128).contains(&b))
}

/// Whether all of "text" is a version: two to four numbers and perhaps the name of a build ("1.2.3-nightly.4+a483e7129b0c").
fn is_version(text: &str) -> bool {
    let text = text.strip_prefix('v').unwrap_or(text);
    let (numbers, build) = text.split_at(text.find(['-', '+']).unwrap_or(text.len()));
    let parts: Vec<&str> = numbers.split('.').collect();
    let counted = (2..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
    // Long parts can be keys or ids. The rest has to be a text that an export would not change.
    let harmless = build.len() <= 48
        && build
            .split(['.', '-', '+'])
            .all(|part| part.len() <= 12 && part.bytes().all(|b| b.is_ascii_alphanumeric()))
        && crate::redact_diagnostic(build) == build
        && !has_identifiers(build);
    counted && harmless && numbers.parse().map_or(true, is_version_number)
}

/// Whether a field of this name holds a commit id or a version, and nothing else. An export keeps such a value.
fn is_build_field(name: &str, text: &str) -> bool {
    let name = joined(name);
    let commit = matches!(text.len(), 7..=12 | 40)
        && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    !crate::is_secret_name(&name)
        && (commit && names_commit(&name) || names_version(&name) && is_version(text))
}

/// Words a field holds when it names nothing.
fn is_no_value(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "null"
            | "none"
            // The name before the brackets in "chat_id: Some(..)".
            | "some"
            | "nil"
            | "unknown"
            | "true"
            | "false"
            | "local"
            | "auto"
            | "default"
            | "missing"
            | "invalid"
            | "is"
            | "was"
            | "not"
            | "and"
            | "or"
            | "must"
            | "required"
            | "empty"
    )
}

fn looks_like_id(kind: IdentifierKind, value: &str) -> bool {
    let digits = value.bytes().filter(u8::is_ascii_digit).count();
    match kind {
        IdentifierKind::Device => {
            value.len() >= 8 && digits >= 3 && !value.starts_with("emulator-")
        }
        IdentifierKind::Mac => {
            let hex = value.bytes().filter(u8::is_ascii_hexdigit).count();
            hex == 12
                && value
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'-' | b'.'))
        }
        _ => digits >= 5,
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether a value may begin here: after no letter or digit, or after an escaped line break of a quoted text.
fn begins(before: &str) -> bool {
    let mut back = before.chars().rev();
    match back.next() {
        Some('n' | 'r' | 't') => back.next() == Some('\\'),
        Some(c) => !is_word(c),
        None => true,
    }
}

fn ends(after: &str) -> bool {
    !after.chars().next().is_some_and(is_word)
}

/// The end of a text after the last character that "splits" takes, which can have several bytes.
fn after_last(text: &str, splits: impl Fn(char) -> bool) -> &str {
    text.rsplit(splits).next().unwrap_or(text)
}

/// The word before a value, without the separator between them.
fn word_before(before: &str) -> String {
    let trimmed = before.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
    after_last(trimmed, |c| !c.is_ascii_alphanumeric()).to_ascii_lowercase()
}

/// The end of a text, as far back as a name in front of a value can begin.
fn tail(text: &str, bytes: usize) -> &str {
    let mut start = text.len().saturating_sub(bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Without what can stand between a name and its value: "commit: **", "(sha=", "\\\"rev\\\":\\\"". A comma, a full stop or a new line
/// ends what the name speaks about.
fn without_separator(before: &str) -> &str {
    before.trim_end_matches([
        ' ', '\t', ':', '=', '/', '"', '\'', '`', '\\', '(', '[', '<', '*', '#',
    ])
}

/// The name before a value like [word_before], with all of its words: "commit_sha=" is "commitsha". Empty when there is none.
fn name_before(before: &str) -> String {
    let near = without_separator(tail(before, 64));
    joined(after_last(near, |c| {
        !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-')
    }))
}

/// Whether a commit id belongs after this text: "commit ", "\"gitSha\": \"", "git show ".
fn announces_commit(before: &str) -> bool {
    let near = without_separator(tail(before, 32)).to_ascii_lowercase();
    names_commit(&name_before(before))
        || ["show", "checkout", "revert", "cherry-pick", "reset --hard"]
            .iter()
            .any(|verb| {
                near.strip_suffix(verb)
                    .is_some_and(|start| start.ends_with("git "))
            })
}

/// Whether the id of a phone belongs after this text: "udid ", "deviceId=", "iPhone ".
fn announces_device(before: &str) -> bool {
    let near = without_separator(tail(before, 64));
    near.ends_with(|c: char| c.is_ascii_alphanumeric())
        && (named(&name_before(near)).is_some_and(|(kind, _)| kind == IdentifierKind::Device)
            || follows_device_word(near))
}

fn follows_device_word(before: &str) -> bool {
    matches!(
        word_before(before).as_str(),
        "device" | "devices" | "simulator" | "sim" | "udid" | "iphone" | "ipad" | "phone"
    )
}

/// The IPv6 address in a run of hex digits and colons, as byte offsets into it. The run can start with the end of a word and
/// end with a port or the colon of a sentence. "expected" says that an address belongs here.
fn ipv6_in(run: &str, expected: bool) -> Option<(usize, usize)> {
    let read = |start: usize, end: usize| {
        let text = run.get(start..end)?;
        // Paths in code ("a::b") are valid addresses too. They have no single colon and seldom a digit.
        let single = text.replace("::", "").contains(':');
        let real = expected || single || text.bytes().any(|b| b.is_ascii_digit());
        (real && text.parse::<Ipv6Addr>().is_ok()).then_some((start, end))
    };
    let colons: Vec<usize> = run
        .bytes()
        .enumerate()
        .filter(|(_, b)| *b == b':')
        .map(|(at, _)| at)
        .take(MAX_GROUPS)
        .collect();
    let trimmed = run.trim_end_matches('.').len();
    let mut finishes = vec![trimmed];
    finishes.extend(colons.iter().rev().copied().filter(|at| *at < trimmed));
    if !run.contains("::") {
        // Eight groups and nothing else, but for a port or a last colon. A longer run is a fingerprint.
        let last = finishes.get(1).copied()?;
        return read(0, trimmed).or_else(|| (colons.len() == 8).then(|| read(0, last)).flatten());
    }
    let starts = std::iter::once(0).chain(colons.iter().map(|at| at + 1));
    for start in starts.chain(colons.iter().copied()) {
        for end in finishes.iter().filter(|end| **end > start) {
            if let Some(found) = read(start, *end) {
                return Some(found);
            }
        }
    }
    None
}

fn names_this_machine(ip: Ipv6Addr) -> bool {
    ip.is_loopback()
        || ip.is_unspecified()
        || ip
            .to_ipv4_mapped()
            .is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
}

/// The markers of one export.
#[derive(Debug, Default)]
pub struct Pseudonyms {
    numbers: BTreeMap<(IdentifierKind, String), usize>,
    /// The last number given out for each kind.
    last: BTreeMap<IdentifierKind, usize>,
    /// Values that are replaced wherever they show up, and what they are.
    known: BTreeMap<String, IdentifierKind>,
    /// Device ids without their dashes, for their short forms.
    devices: Vec<String>,
    /// Values that a name called a commit, and values that a name called a device or a network card. The second one counts more.
    commits: BTreeSet<String>,
    labelled: BTreeSet<String>,
    replaced: usize,
}

impl Pseudonyms {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many values were replaced so far.
    pub fn replaced(&self) -> usize {
        self.replaced
    }

    /// Reads a text that belongs to the export before anything is written, so that a value or its short form is also found
    /// where it comes before the place that explains it.
    pub fn learn(&mut self, text: &str) {
        let replaced = self.replaced;
        self.scrub(text);
        self.replaced = replaced;
    }

    /// [Self::learn] for a JSON value.
    pub fn learn_json(&mut self, value: &Value) {
        match value {
            Value::String(text) => self.learn(text),
            Value::Array(items) => items.iter().for_each(|item| self.learn_json(item)),
            Value::Object(map) => {
                for (key, value) in map {
                    self.learn_named(key, value);
                }
            }
            _ => {}
        }
    }

    fn learn_named(&mut self, name: &str, value: &Value) {
        match value {
            Value::Array(items) => {
                for item in items {
                    self.learn_named(singular(name), item);
                }
            }
            Value::String(text) if self.keeps(name, text) => {}
            _ => {
                let replaced = self.replaced;
                if self.scrub_field(name, value).is_none() {
                    self.learn_json(value);
                }
                self.replaced = replaced;
            }
        }
    }

    /// Leaves out the numbers of the markers in "text", which an earlier export gave to values that nobody knows here.
    pub fn reserve(&mut self, text: &str) {
        for found in MARKER.captures_iter(text) {
            let kind = match &found[1] {
                "DEVICE" => IdentifierKind::Device,
                "IP" => IdentifierKind::Ip,
                "MAC" => IdentifierKind::Mac,
                "CHAT" => IdentifierKind::Chat,
                _ => IdentifierKind::Person,
            };
            let number = found[2].parse().unwrap_or(0);
            let last = self.last.entry(kind).or_default();
            *last = number.max(*last);
        }
    }

    /// Whether the text of a field is a commit id or a version and stays as it is. The caller first removes what it knows to be
    /// secret or private, because this only looks at the shape.
    pub fn keeps(&mut self, name: &str, text: &str) -> bool {
        if !is_build_field(name, text) {
            return false;
        }
        if names_commit(&joined(name)) {
            self.commits.insert(text.to_owned());
            return self.is_commit(text);
        }
        !self.labelled.contains(text)
    }

    /// [crate::redact_diagnostic] for a text that [Self::scrub] gets next. The rule for bare hex keys would also take a commit id
    /// and an old UDID. Those pass here when a name in front of them, or anywhere in the export, says what they are.
    pub fn redact_diagnostic(&mut self, text: &str) -> String {
        // A registered secret is one wherever it stands.
        let text = crate::redact_live_values(text, crate::replacement());
        if text.contains("zqzq") {
            return crate::redact_diagnostic(&text);
        }
        self.note_named(&text);
        let mut held = Vec::new();
        // Not cut out but swapped for a word of the same length, so that every other rule still finds a value here.
        let swapped = self.each(&HEX, &text, |me, c, before, after| {
            let value = &c[0];
            let alone = value.len() == 40
                && !before.ends_with(|c: char| is_word(c) || matches!(c, '*' | '.' | '-'))
                && !after.starts_with(|c: char| is_word(c) || c == '-');
            let explained = me.is_commit(value)
                || me.labelled.contains(&value.to_ascii_lowercase())
                || announces_device(before);
            if !alone || !explained || crate::is_secret_name(tail(before, 24)) {
                return None;
            }
            let at = held.len();
            held.push(value.to_owned());
            (at < 1_000_000).then(|| format!("zq{at:06}{}", "zq".repeat(16)))
        });
        STAND_IN
            .replace_all(&crate::redact_diagnostic(&swapped), |c: &Captures<'_>| {
                let at = c[1].parse::<usize>().ok();
                at.and_then(|at| held.get(at))
                    .map_or_else(|| crate::replacement().to_owned(), Clone::clone)
            })
            .into_owned()
    }

    /// Finds what the words in front of a value call it, before anything in the text is replaced.
    fn note_named(&mut self, text: &str) {
        for found in COMMIT.find_iter(text) {
            let (before, after) = (&text[..found.start()], &text[found.end()..]);
            if !begins(before) || !ends(after) {
                continue;
            }
            let value = found.as_str();
            if announces_device(before) {
                self.labelled.insert(value.to_ascii_lowercase());
            } else if announces_commit(before) && !value.bytes().any(|b| b.is_ascii_uppercase()) {
                self.commits.insert(value.to_owned());
            }
        }
    }

    fn is_commit(&self, value: &str) -> bool {
        self.commits.contains(value)
            && !self.labelled.contains(value)
            && !self.is_part_of_phone(value)
    }

    /// Whether this is the start or the end of a known device id. 40 digits that nothing names can be a commit, so their start
    /// says nothing about a phone.
    fn is_part_of_phone(&self, value: &str) -> bool {
        self.devices
            .iter()
            .filter(|id| id.len() != 40 || self.labelled.contains(*id))
            .any(|id| id.starts_with(value) || id.ends_with(value))
    }

    /// The marker for a value whose name says what it is.
    fn labelled_marker(&mut self, kind: IdentifierKind, value: &str) -> String {
        if matches!(kind, IdentifierKind::Device | IdentifierKind::Mac) {
            self.labelled.insert(value.to_ascii_lowercase());
        }
        self.marker(kind, value)
    }

    fn marker(&mut self, kind: IdentifierKind, value: &str) -> String {
        let plain = value.to_ascii_lowercase();
        let name = matches!(kind, IdentifierKind::Chat | IdentifierKind::Person)
            && value.len() >= MIN_NAME
            && !COMMON_NAMES.contains(&plain.as_str());
        if name || value.len() >= MIN_KNOWN && value.bytes().any(|b| b.is_ascii_digit()) {
            self.known.entry(plain.clone()).or_insert(kind);
            let bare = plain.replace('-', "");
            if kind == IdentifierKind::Device
                && bare.len() >= 2 * MIN_SHORT
                && self.devices.len() < MAX_SHORTENED
                && !self.devices.contains(&bare)
            {
                self.devices.push(bare);
            }
        }
        // One device written with and without dashes, or one MAC address in three styles, is one thing.
        let key = match kind {
            IdentifierKind::Device => plain.replace('-', ""),
            IdentifierKind::Mac => plain.replace([':', '-', '.'], ""),
            _ => plain,
        };
        self.numbered(kind, key)
    }

    fn numbered(&mut self, kind: IdentifierKind, key: String) -> String {
        self.replaced += 1;
        let last = self.last.entry(kind).or_default();
        let number = *self.numbers.entry((kind, key)).or_insert_with(|| {
            *last += 1;
            *last
        });
        format!("[{}_{number}]", kind.marker())
    }

    /// The marker for the value of a JSON field, when the name of the field says that it is an identifier.
    pub fn scrub_field(&mut self, name: &str, value: &Value) -> Option<String> {
        let (kind, certain) = named(name)?;
        let text = match value {
            Value::String(text) => text.trim().to_owned(),
            Value::Number(number) => number.to_string(),
            _ => return None,
        };
        let is_id = if certain {
            !is_no_value(&text)
        } else {
            looks_like_id(kind, &text)
        };
        // A value with a marker in it, or with spaces, is a text and not one id.
        let single = !text.is_empty() && !text.contains(['[', ' ']);
        (is_id && single).then(|| self.labelled_marker(kind, &text))
    }

    /// Replaces every identifier in a JSON value, by the names of its fields and in its texts and keys.
    pub fn scrub_json(&mut self, value: Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.scrub(&text)),
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.scrub_json(item))
                    .collect(),
            ),
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, value)| {
                        let value = self.scrub_named(&key, value);
                        (self.scrub(&key), value)
                    })
                    .collect(),
            ),
            other => other,
        }
    }

    fn scrub_named(&mut self, name: &str, value: Value) -> Value {
        match value {
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.scrub_named(singular(name), item))
                    .collect(),
            ),
            Value::String(text) if self.keeps(name, &text) => Value::String(text),
            value => match self.scrub_field(name, &value) {
                Some(marker) => Value::String(marker),
                None => self.scrub_json(value),
            },
        }
    }

    /// Replaces every identifier in "text". Doing it again changes nothing.
    pub fn scrub(&mut self, text: &str) -> String {
        self.note_named(text);
        let mut out = self.each(&LABELLED, text, |me, c, before, _| {
            let (kind, certain) = named(&c[1])?;
            let whole = &c[3];
            // "device: chat" of a sentence, "user:password@host", and the colon that ends a clause.
            let value = whole.trim_end_matches([':', '.', '!', '?']);
            let is_id = if certain {
                !is_no_value(value)
            } else {
                looks_like_id(kind, value)
            };
            if value.is_empty() || !is_id || !begins(before) || whole.contains("://") {
                return None;
            }
            let marker = me.labelled_marker(kind, value);
            Some(format!(
                "{}{}{marker}{}",
                &c[1],
                &c[2],
                &whole[value.len()..]
            ))
        });
        out = self.each(&COUNTED, &out, |me, c, _, after| {
            let (kind, _) = named(&c[1])?;
            ends(after).then(|| format!("{}{}{}", &c[1], &c[2], me.marker(kind, &c[3])))
        });
        for pattern in [&INTERFACE, &CARD] {
            out = self.each(pattern, &out, |me, c, _, after| {
                let digits = c[2].replace('.', "").to_ascii_lowercase();
                let empty = digits.bytes().all(|b| b == b'0') || digits == "ffffffffffff";
                let longer =
                    after.starts_with('.') && after[1..].starts_with(|c: char| c.is_ascii_digit());
                (ends(after) && !longer && !empty).then(|| {
                    format!(
                        "{}{}",
                        &c[1],
                        me.labelled_marker(IdentifierKind::Mac, &c[2])
                    )
                })
            });
        }
        for pattern in [&LINK, &ROUTE] {
            out = self.each(pattern, &out, |me, c, _, after| {
                if !ends(after) {
                    return None;
                }
                let ids: Vec<String> = c[2]
                    .split('/')
                    .map(|id| me.marker(IdentifierKind::Chat, id))
                    .collect();
                Some(format!("{}{}", &c[1], ids.join("/")))
            });
        }
        out = self.shaped(&JID, IdentifierKind::Chat, &out, |_, _, _| true);
        out = self.shaped(&UDID, IdentifierKind::Device, &out, |_, before, after| {
            !before.ends_with('-') && !after.starts_with('-')
        });
        out = self.shaped(&UUID, IdentifierKind::Device, &out, |value, before, _| {
            let capital = value.bytes().any(|b| b.is_ascii_uppercase())
                && !value.bytes().any(|b| b.is_ascii_lowercase());
            !before.ends_with('-') && (capital || follows_device_word(before))
        });
        out = self.shaped(&MAC, IdentifierKind::Mac, &out, is_mac);
        out = self.each(&IPV6, &out, |me, c, before, after| {
            let run = &c[1];
            let zone = c.get(2).map_or("", |zone| zone.as_str());
            let expected = before.ends_with(['[', '=', '/', '@']) || !zone.is_empty();
            let (start, end) = ipv6_in(run, expected)?;
            let (lead, tail) = (&run[..start], &run[end..]);
            let clean = (if lead.is_empty() {
                begins(before)
            } else {
                true
            }) && (!tail.is_empty() || !zone.is_empty() || ends(after));
            if !clean || run[start..end].parse().is_ok_and(names_this_machine) {
                return None;
            }
            let marker = me.numbered(IdentifierKind::Ip, run[start..end].to_ascii_lowercase());
            // The zone names a network interface of this machine and goes with the address.
            let zone = if tail.is_empty() { "" } else { zone };
            Some(format!("{lead}{marker}{tail}{zone}"))
        });
        // The brackets of an address belong to it, also where an error text cut the closing one off.
        for brackets in ["[[IP_", "[[MAC_"] {
            out = unwrap_brackets(&out, brackets);
        }
        out = self.shaped(&IPV4, IdentifierKind::Ip, &out, |value, before, after| {
            let next = after.as_bytes();
            let longer = next.first() == Some(&b'.') && next.get(1).is_some_and(u8::is_ascii_digit);
            // "v1.2.3.4" names a version.
            !longer
                && !before.ends_with('.')
                && value
                    .split('.')
                    .map(str::parse::<u8>)
                    .collect::<Result<Vec<_>, _>>()
                    .is_ok_and(|p| {
                        let ip = Ipv4Addr::new(p[0], p[1], p[2], p[3]);
                        let port = next.first() == Some(&b':')
                            && next.get(1).is_some_and(u8::is_ascii_digit);
                        let version =
                            !port && is_version_number(ip) && names_version(&name_before(before));
                        !ip.is_loopback() && !ip.is_unspecified() && !version
                    })
        });
        out = self.shaped(&CHAT, IdentifierKind::Chat, &out, |value, before, _| {
            let first = value.as_bytes()[0];
            let digits = value.bytes().filter(u8::is_ascii_digit).count();
            !before.ends_with(['-', '.', '/', '+', '='])
                && (!first.is_ascii_uppercase() || digits >= 2)
                || before.ends_with(['/', '=']) && first.is_ascii_uppercase() && digits >= 2
        });
        out = self.shaped(&PHONE, IdentifierKind::Person, &out, |_, _, _| true);
        self.known_again(&out)
    }

    /// Values that were found before, and the short forms of device ids.
    fn known_again(&mut self, text: &str) -> String {
        if self.known.is_empty() {
            return text.to_owned();
        }
        self.each(&SHORT, text, |me, c, before, after| {
            let value = &c[2];
            let lead = c.get(1).map_or("", |m| m.as_str());
            let tail = c.get(3).map_or("", |m| m.as_str());
            // Not the inside of a marker.
            if before.ends_with('[') && after.starts_with(']') {
                return None;
            }
            if me.is_commit(value) {
                return None;
            }
            let plain = value.to_ascii_lowercase();
            // Read before the phone was known, its short form can look like a MAC address.
            let phone = me.is_part_of_phone(&plain);
            let known = me.known.get(&plain).copied();
            let marker = if let Some(kind) = known.filter(|k| *k != IdentifierKind::Mac || !phone) {
                me.marker(kind, value)
            } else {
                let bare = plain.replace('-', "");
                let elided = !lead.is_empty() || !tail.is_empty();
                let least = if elided { MIN_ELIDED } else { MIN_SHORT };
                if bare.len() < least || !bare.bytes().any(|b| b.is_ascii_digit()) {
                    return None;
                }
                let whole = me
                    .devices
                    .iter()
                    .find(|id| id.starts_with(&bare) || id.ends_with(&bare))?
                    .clone();
                me.numbered(IdentifierKind::Device, whole)
            };
            Some(format!("{lead}{marker}{tail}"))
        })
    }

    fn shaped(
        &mut self,
        regex: &Regex,
        kind: IdentifierKind,
        text: &str,
        holds: impl Fn(&str, &str, &str) -> bool,
    ) -> String {
        self.each(regex, text, |me, c, before, after| {
            let value = &c[0];
            let other = match kind {
                IdentifierKind::Device => me.is_commit(value),
                // The short form of a phone gets the marker of the phone in [Self::known_again].
                IdentifierKind::Mac => {
                    me.is_commit(value) || me.is_part_of_phone(&value.to_ascii_lowercase())
                }
                _ => false,
            };
            (!other && begins(before) && ends(after) && holds(value, before, after))
                .then(|| me.marker(kind, value))
        })
    }

    /// Runs "replace" on each match with the text before and after it. None keeps the match.
    fn each(
        &mut self,
        regex: &Regex,
        text: &str,
        mut replace: impl FnMut(&mut Self, &Captures<'_>, &str, &str) -> Option<String>,
    ) -> String {
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        for found in regex.captures_iter(text) {
            let Some(whole) = found.get(0) else { continue };
            let (before, after) = (&text[..whole.start()], &text[whole.end()..]);
            if let Some(new) = replace(self, &found, before, after) {
                out.push_str(&text[copied..whole.start()]);
                out.push_str(&new);
                copied = whole.end();
            }
        }
        out.push_str(&text[copied..]);
        out
    }
}

/// "[[IP_1]]:443" and "[[IP_1]: refused" as "[IP_1]:443" and "[IP_1]: refused".
fn unwrap_brackets(text: &str, opening: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(opening) {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let end = rest.find(']').map_or(rest.len(), |end| end + 1);
        out.push_str(&rest[..end]);
        rest = &rest[end..];
        rest = rest.strip_prefix(']').unwrap_or(rest);
    }
    out.push_str(rest);
    out
}

fn is_mac(value: &str, before: &str, after: &str) -> bool {
    // Part of a longer run: a fingerprint, an address or a time.
    if before.ends_with([':', '-'])
        || after.starts_with([':', '-']) && after[1..].starts_with(|c: char| c.is_ascii_hexdigit())
    {
        return false;
    }
    let hex: Vec<u8> = value.bytes().filter(u8::is_ascii_hexdigit).collect();
    if hex.iter().all(|b| *b == b'0') || hex.iter().all(|b| b.eq_ignore_ascii_case(&b'f')) {
        return false;
    }
    let mixed = hex.iter().any(u8::is_ascii_digit) && hex.iter().any(u8::is_ascii_alphabetic);
    if value.contains('.') {
        // Only letters is a MAC address too. Only digits is a number.
        return hex.iter().any(u8::is_ascii_alphabetic)
            && !before.ends_with('.')
            && !after.starts_with('.');
    }
    if value.contains([':', '-']) {
        return true;
    }
    // Twelve hex digits are also how commits and builds are written.
    let apart =
        |c: Option<char>| c.is_none_or(|c| !matches!(c, '-' | '.' | '/' | '+' | '=' | ':' | '@'));
    let revision = matches!(
        word_before(before).as_str(),
        "commit"
            | "sha"
            | "rev"
            | "revision"
            | "build"
            | "version"
            | "digest"
            | "hash"
            | "head"
            | "base"
            | "tree"
            | "blob"
    );
    mixed && !revision && apart(before.chars().next_back()) && ends(after)
}

/// Whether "text" still holds an identifier that an export has to replace.
pub fn has_identifiers(text: &str) -> bool {
    Pseudonyms::new().scrub(text) != text
}

#[cfg(test)]
#[path = "identifiers_tests.rs"]
mod tests;
