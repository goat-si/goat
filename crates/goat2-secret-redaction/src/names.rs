//! What the name of a field, or a word in front of a value, says about the value: an id of a phone, a chat or a person, a commit,
//! a version, or nothing. [crate::identifiers] looks for the values themselves.

use std::net::Ipv4Addr;

use crate::identifiers::{IdentifierKind, has_identifiers};

/// A name in lowercase and without the "_" and "-" between its words.
pub(crate) fn joined(name: &str) -> String {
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
pub(crate) fn named(name: &str) -> Option<(IdentifierKind, bool)> {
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
pub(crate) fn names_messenger_chat(name: &str) -> bool {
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
pub(crate) fn names_commit(name: &str) -> bool {
    matches!(name, "commits" | "githash" | "rev" | "git" | "head" | "oid")
        || ["commit", "commitid", "commithash", "sha", "revision"]
            .iter()
            .any(|end| name.ends_with(end))
}

pub(crate) fn names_version(name: &str) -> bool {
    matches!(name, "ver" | "versions")
        || name.ends_with("version")
            && !["conversion", "inversion"]
                .iter()
                .any(|word| name.ends_with(word))
}

/// Whether these four numbers can be a version. Most addresses have a number of three digits, and an address of a home or company
/// network stays an address wherever it is written.
pub(crate) fn is_version_number(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.octets().iter().all(|number| *number < 100)
        && !(ip.is_private() || ip.is_link_local() || a == 100 && (64..128).contains(&b))
}

/// Whether all of "text" is a version: two to four numbers and perhaps the name of a build ("1.2.3-nightly.4+a483e7129b0c").
pub(crate) fn is_version(text: &str) -> bool {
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
pub(crate) fn is_build_field(name: &str, text: &str) -> bool {
    let name = joined(name);
    let commit = matches!(text.len(), 7..=12 | 40)
        && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    !crate::is_secret_name(&name)
        && (commit && names_commit(&name) || names_version(&name) && is_version(text))
}

/// What a field of this name holds, when all of its value is one id.
pub(crate) fn judged(name: &str, value: &str) -> Option<IdentifierKind> {
    let (kind, certain) = named(name)?;
    let is_id = if certain {
        !is_no_value(value)
    } else {
        looks_like_id(kind, value)
    };
    // A value with a marker in it, or with spaces, is a text and not one id.
    (is_id && !value.is_empty() && !value.contains(['[', ' '])).then_some(kind)
}

/// Words a field holds when it names nothing.
pub(crate) fn is_no_value(value: &str) -> bool {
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

pub(crate) fn looks_like_id(kind: IdentifierKind, value: &str) -> bool {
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
