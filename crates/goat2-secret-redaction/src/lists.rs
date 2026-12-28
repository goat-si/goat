//! Finds the items of a list that stands in a text: "[\"a\", \"b\"]" as logs, Rust's Debug and JSON inside a string write it, and
//! "a,b" without brackets. What an item means is up to the caller.
//!
//! The walk only goes forward and reads each character a fixed number of times, so there is no limit on the length of a list. A
//! limit would leave every item behind it unread. A list that the text cuts off ends where the text ends, and any list ends in
//! front of the next field ("devices=2, deviceIds=[..]"), whose own name says what it holds.

use std::ops::Range;

use crate::names::{is_no_value, joined, named, singular};

/// Longest name of a type in front of its value, as in "Some(".
const MAX_WRAPPER: usize = 48;
/// Longest name of a field, and most blanks around the sign behind it.
const MAX_FIELD: usize = 64;
const MAX_BLANKS: usize = 4;
/// Longest note behind an item, as in "Q01E [offline]".
const MAX_NOTE: usize = 40;

/// Characters that end an item without quotes.
fn ends_word(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '\\' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'
        )
}

fn in_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// The name of a type or macro that can stand in front of a bracket: "Some", "ids::DeviceId", "vec!".
fn is_wrapper(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && !word.ends_with(':')
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'!'))
}

/// The length of a marker of an earlier pass at the start of this text. Its brackets are not those of a list.
fn marker_len(text: &str) -> Option<usize> {
    let inner = text.strip_prefix('[')?;
    let inner = &inner[..inner.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?];
    let numbered = inner.split_once('_').is_some_and(|(kind, number)| {
        matches!(kind, "DEVICE" | "IP" | "MAC" | "CHAT" | "PERSON")
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
    });
    let closed = text[1 + inner.len()..].starts_with(']');
    (closed && (numbered || inner.starts_with("REDACTED"))).then_some(inner.len() + 2)
}

/// A word that can be an id although nothing sets it apart from the words around it.
fn is_id_like(word: &str) -> bool {
    word.len() >= 4 && word.bytes().any(|b| b.is_ascii_digit())
}

/// Without the few blanks at the start.
fn after_blanks(text: &str) -> &str {
    let blanks = text.bytes().take(MAX_BLANKS);
    &text[blanks.take_while(|b| matches!(b, b' ' | b'\t')).count()..]
}

/// Whether a field of this name holds ids: "deviceIds", "hub.userId".
fn speaks_of_ids(name: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or(name);
    named(singular(last)).is_some()
}

/// Whether a name in quotes that ends here is the name of a field.
fn names_field(after: &str) -> bool {
    let after = after_blanks(after);
    after.starts_with([':', '=']) || after.starts_with("->")
}

/// The length of a note on the item in front of this text: " [offline]", " (usb)", " -> online", or the words after "Q01E:".
fn note_len(after: &str, colon: bool) -> Option<usize> {
    let note = after_blanks(after);
    if note.len() == after.len() {
        return None;
    }
    let is_word = |c: char| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-');
    let (words, close) = if let Some(words) = note.strip_prefix('[') {
        (words, Some(']'))
    } else if let Some(words) = note.strip_prefix('(') {
        (words, Some(')'))
    } else if let Some(words) = note.strip_prefix("->").or_else(|| note.strip_prefix("=>")) {
        (words, None)
    } else if colon {
        (note, None)
    } else {
        return None;
    };
    let length = words.chars().take(MAX_NOTE).take_while(|c| is_word(*c));
    let rest = &words[length.count()..];
    let ends = match close {
        Some(close) => rest.starts_with(close),
        // A sign here would make the last word the name of a field.
        None => rest.chars().next().is_none_or(|c| {
            matches!(
                c,
                ',' | '\n' | '"' | '\'' | '\\' | '.' | ';' | ')' | ']' | '}'
            )
        }),
    };
    ends.then(|| after.len() - rest.len() + usize::from(close.is_some()))
}

/// Names of fields, in lowercase and without "_" and "-". No id is taken for one of them because of what stands behind it.
const FIELD_NAMES: &[&str] = &[
    "arch",
    "at",
    "attempt",
    "attempts",
    "base64",
    "build",
    "bytes",
    "code",
    "commit",
    "commits",
    "connection",
    "count",
    "counts",
    "createdat",
    "delay",
    "displayname",
    "duration",
    "durationms",
    "elapsed",
    "elapsedms",
    "error",
    "errorcode",
    "errors",
    "event",
    "events",
    "expiresat",
    "host",
    "http2",
    "index",
    "ipv4",
    "ipv6",
    "kind",
    "label",
    "lastseen",
    "latency",
    "level",
    "limit",
    "locale",
    "md5",
    "message",
    "mode",
    "model",
    "ms",
    "name",
    "network",
    "os",
    "path",
    "platform",
    "port",
    "reason",
    "region",
    "result",
    "retries",
    "retry",
    "retrycount",
    "role",
    "sha1",
    "sha256",
    "size",
    "sizes",
    "source",
    "startedat",
    "state",
    "status",
    "statuscode",
    "time",
    "timeout",
    "timestamp",
    "timezone",
    "title",
    "total",
    "totalcount",
    "type",
    "updatedat",
    "url",
    "value",
    "version",
    "zone",
];
/// Those of them that hold a count or a version, which can look like an id.
const NUMBER_FIELDS: &[&str] = &[
    "at",
    "attempt",
    "attempts",
    "build",
    "bytes",
    "code",
    "count",
    "counts",
    "createdat",
    "delay",
    "duration",
    "durationms",
    "elapsed",
    "elapsedms",
    "errorcode",
    "expiresat",
    "index",
    "lastseen",
    "latency",
    "level",
    "limit",
    "ms",
    "os",
    "port",
    "retries",
    "retry",
    "retrycount",
    "size",
    "sizes",
    "startedat",
    "statuscode",
    "time",
    "timeout",
    "timestamp",
    "total",
    "totalcount",
    "updatedat",
    "version",
];
/// Last words of longer names of fields: "queue_size", "elapsedMs".
const FIELD_ENDS: &[&str] = &[
    "at", "bytes", "code", "count", "ms", "name", "size", "state", "status", "time", "total",
    "type", "url", "version",
];
/// What a log says of a phone, a chat or a person. A word with one of these behind it is an id and no field.
const STATES: &[&str] = &[
    "active",
    "away",
    "banned",
    "blocked",
    "busy",
    "connected",
    "disconnected",
    "error",
    "failed",
    "idle",
    "inactive",
    "joined",
    "left",
    "missing",
    "not found",
    "offline",
    "ok",
    "online",
    "paired",
    "pending",
    "ready",
    "sent",
    "skipped",
    "timed out",
    "timeout",
    "unauthorized",
    "unknown",
    "unpaired",
];

fn is_field_name(name: &str) -> bool {
    FIELD_NAMES.contains(&joined(name).as_str())
}

fn holds_number(name: &str) -> bool {
    NUMBER_FIELDS.contains(&joined(name).as_str())
}

/// Whether the last word of this name is one of [FIELD_ENDS]. A "-" is more often part of the name of a chat or phone.
fn ends_like_field(name: &str) -> bool {
    let last = name.rsplit('_').next().unwrap_or(name);
    let hump = last.rfind(|c: char| c.is_ascii_uppercase());
    let word = &last[hump.filter(|at| *at > 0).unwrap_or(0)..];
    word.len() < name.len() && FIELD_ENDS.contains(&word.to_ascii_lowercase().as_str())
}

/// Whether this is such a state, also with more behind it ("error 500"), or the code of an answer ("404").
fn is_state(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let first = text.split(' ').next().unwrap_or("");
    let code = text.len() == 3 && is_number(&text) && matches!(text.as_bytes()[0], b'1'..=b'5');
    code || STATES.contains(&text.as_str()) || STATES.contains(&first)
}

/// A count or version, or nothing. A longer number can be the id of a chat, whatever the field in front of it says.
fn is_count(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit() || b == b'.') && (text.len() < 8 || text.contains('.'))
}

fn is_number(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit())
}

/// The state or note behind an item or a name: its sign, and up to [MAX_NOTE] characters of it.
fn state_behind(after: &str) -> Option<(char, &str)> {
    let text = after_blanks(after);
    let (sign, value) =
        if let Some(value) = text.strip_prefix("->").or_else(|| text.strip_prefix("=>")) {
            ('>', value)
        } else if let Some(value) = text.strip_prefix('=') {
            ('=', value)
        } else if let Some(value) = text.strip_prefix(':') {
            (':', value)
        } else if text.len() < after.len() && text.starts_with(['[', '(']) {
            ('[', &text[1..])
        } else {
            return None;
        };
    let value = after_blanks(value);
    let length = value
        .char_indices()
        .take(MAX_NOTE)
        .take_while(|(_, c)| !matches!(c, ',' | ';' | '\n' | ']' | ')' | '}'))
        .last()
        .map(|(at, c)| at + c.len_utf8());
    // The end of a base64 text has a sign, but no value behind it.
    Some((sign, value[..length?].trim_end()))
}

fn sign_behind(after: &str) -> Option<char> {
    state_behind(after).map(|(sign, _)| sign)
}

/// One item of a list.
pub(crate) struct Item {
    pub(crate) range: Range<usize>,
    /// Whether only the place says that it is an id. It could be the name of a field, so nothing else in an export goes by it.
    pub(crate) guess: bool,
}

struct Walk<'a> {
    text: &'a str,
    start: usize,
    /// Whether the name in front of the list speaks of several values. Only then a list can do without brackets, and an item can
    /// be a plain word.
    many: bool,
    at: usize,
    /// Open brackets. Zero is a list without any.
    depth: usize,
    /// Whether the outer brackets are those of a set ("{\"a\", \"b\"}"), which can also be those of an object.
    set: bool,
    /// Whether nothing was read yet, so that brackets can still open the list.
    first: bool,
    /// Whether nothing but a comma or a bracket stands before the next item.
    fresh: bool,
    /// Whether the list without brackets is all in quotes ("\"a, b\"").
    inside: bool,
    /// Whether a field without a blank ("model:x") can follow. Only where the list has this form too, and no item begins like
    /// that: "a4:83" and "slack:general" can be ids.
    colons: bool,
    /// The sign of the state behind the first item ("Q01E=online"). Only a word with the same behind it is an item as well.
    style: Option<char>,
    /// Whether a sign stands before the next item, so that it says something about the one before.
    value: bool,
    /// The length of the last item, if it is a number and can be the index of one in a list ("0 => \"a\""). Zero if not.
    index: usize,
    /// The same, when its sign was read as well.
    behind: usize,
    /// Whether the name of a field of numbers stands before the next value, so that a number there is no id.
    field: bool,
    /// Whether the name of the list makes an id of this text.
    is_id: &'a dyn Fn(&str) -> bool,
    items: Vec<Item>,
}

/// The items of the list at "start", and where it ends. For "many" see [Walk::many].
pub(crate) fn items(
    text: &str,
    start: usize,
    many: bool,
    is_id: &dyn Fn(&str) -> bool,
) -> (Vec<Item>, usize) {
    let mut walk = Walk {
        text,
        start,
        many,
        at: start,
        depth: 0,
        set: false,
        first: true,
        fresh: true,
        inside: text[..start].ends_with(['"', '\'']),
        colons: text[..start]
            .trim_end_matches(['"', '\'', '\\'])
            .ends_with(':'),
        style: None,
        value: false,
        index: 0,
        behind: 0,
        field: false,
        is_id,
        items: Vec::new(),
    };
    while walk.step() {}
    (walk.items, walk.at)
}

impl<'a> Walk<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    /// The first character after "at" that is no blank.
    fn follows(&self, at: usize) -> Option<char> {
        self.text[at..].trim_start().chars().next()
    }

    /// Whether this text in front of a sign, with "after" behind it, is an item and no name of a field.
    fn is_item(&self, name: &str, at: usize, after: &str) -> bool {
        if speaks_of_ids(name) || is_field_name(name) || !(self.is_id)(name) {
            return false;
        }
        if !self.many {
            return self.depth > 0 && is_id_like(name);
        }
        if is_id_like(name) || self.depth > 0 || at == self.start {
            return true;
        }
        let sign = sign_behind(after);
        // "alice,bob => failed": the note can be one on all of them.
        let same = sign == self.style
            || matches!(self.style, None | Some('=')) && matches!(sign, Some('>' | '['));
        sign.is_some() && same && !ends_like_field(name)
    }

    /// Reads a sign between brackets. What follows says something about the item before, or is the item behind its index.
    fn sign(&mut self, length: usize) {
        self.at += length;
        self.value = self.index == 0;
        self.behind = self.index;
        self.fresh = false;
    }

    /// Whether this is the number or version that a field between brackets holds.
    fn is_field_value(&self, text: &str) -> bool {
        self.field && is_count(text)
    }

    fn push(&mut self, range: Range<usize>, guess: bool) {
        self.items.push(Item { range, guess });
    }

    /// Whether a field begins at "at": a name, a sign and the start of a value. "within" says that "at" is inside of a word, where
    /// "auth0|b=1" is one item unless the name speaks of ids.
    fn is_field(&self, at: usize, within: bool) -> bool {
        let rest = &self.text[at..];
        let length = rest.chars().take(MAX_FIELD + 1).take_while(|c| in_name(*c));
        let length = length.count();
        if length > MAX_FIELD || !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return false;
        }
        let name = &rest[..length];
        let known = speaks_of_ids(name);
        if within && !known && !self.text[..at].ends_with('&') {
            return false;
        }
        let bare = self.depth == 0;
        let sign = after_blanks(&rest[length..]);
        let apart = sign.len() < rest.len() - length;
        if sign.starts_with("=>")
            || sign.starts_with("->")
            || apart && (bare || self.set) && sign.starts_with(['[', '{'])
        {
            // Also how a state is written behind an id: "Q01E -> offline", "Q01E [usb]".
            let bare_after = bare && !within && at != self.start;
            return known || bare_after && !self.is_item(name, at, &rest[length..]);
        }
        if !within && self.is_item(name, at, &rest[length..]) {
            return false;
        }
        // Whether a value in quotes or brackets begins here.
        let opens = |value: &str| {
            value.starts_with(['[', '{', '('])
                || !(bare && self.inside) && value.trim_start_matches('\\').starts_with(['"', '\''])
        };
        if let Some(value) = sign.strip_prefix('=') {
            // The end of a base64 text has the sign too, but no value behind it.
            let plain = value.starts_with(|c: char| !ends_word(c) && !matches!(c, '=' | '&'));
            return opens(value) || (bare || self.set) && (plain || apart);
        }
        if let Some(value) = sign.strip_prefix(':') {
            let next = after_blanks(value);
            if next.len() < value.len() {
                // "userIds: alice: timed out" begins with a value.
                return opens(next) || at != self.start || !bare;
            }
            let plain = value.starts_with(|c: char| !ends_word(c) && c != ':');
            let follows =
                within || self.set || bare && at != self.start && self.colons && !self.inside;
            return opens(value) || plain && follows;
        }
        false
    }

    /// Goes one part further. False at the end of the list, and at what cannot be in one.
    fn step(&mut self) -> bool {
        let bare = self.depth == 0;
        let Some(c) = self.rest().chars().next() else {
            return false;
        };
        if bare && !self.first && !self.many {
            return false;
        }
        let slashes = self.rest().len() - self.rest().trim_start_matches('\\').len();
        let after_slashes = self.text[self.at + slashes..].chars().next();
        match c {
            _ if c.is_whitespace() => {
                // Without brackets a blank can only stand after a comma.
                if bare && !(self.fresh && matches!(c, ' ' | '\t')) {
                    return false;
                }
                self.at += c.len_utf8();
            }
            '\\' if !bare && matches!(after_slashes, Some('n' | 'r' | 't')) => {
                self.at += slashes + 1;
            }
            '"' | '\'' | '\\' => return self.quoted(slashes, after_slashes),
            // Between brackets a sign says that the item before has a value: a map, or a state.
            ':' | '=' | '>' | '<' if !bare => self.sign(1),
            '-' if !bare && self.rest().starts_with("->") => self.sign(2),
            '[' | '(' => {
                if let Some(len) = marker_len(self.rest()) {
                    self.at += len;
                    if self.first {
                        self.style = sign_behind(self.rest());
                    }
                    self.fresh = false;
                    self.first = false;
                    self.index = 0;
                    self.skip_state();
                    self.skip_note();
                } else if bare && !self.first {
                    return false;
                } else {
                    self.at += 1;
                    self.depth += 1;
                    self.fresh = true;
                    // The values of an array: "\"error\": [987654321]".
                    self.field = false;
                }
            }
            '{' if self.at == self.start => {
                self.at += 1;
                self.depth = 1;
                self.set = true;
            }
            ']' | ')' | '}' => {
                let closes = if c == '}' {
                    self.set && self.depth == 1
                } else {
                    !bare
                };
                if !closes {
                    return false;
                }
                self.at += 1;
                self.depth -= 1;
                self.fresh = false;
                return self.depth > 0;
            }
            ',' if !bare || !self.fresh => {
                self.at += 1;
                self.fresh = true;
                self.value = false;
                self.behind = 0;
                self.field = false;
            }
            ';' | '&' if !bare => {
                self.at += 1;
                self.fresh |= c == ';';
            }
            ',' | ';' | '&' | '{' | '<' | '>' => return false,
            _ => return self.word(),
        }
        true
    }

    /// The length of a note in brackets of its own at "at". Between brackets the signs of the other notes are read one by one.
    fn bracket_note(&self, at: usize) -> Option<usize> {
        let after = &self.text[at..];
        let own = after_blanks(after).starts_with(['[', '(']);
        note_len(after, false).filter(|_| own && marker_len(after_blanks(after)).is_none())
    }

    /// Between brackets, goes behind the note of the item that ends here. Something with a digit in it can be an id too, so the
    /// walk reads that.
    fn skip_note(&mut self) {
        if self.depth > 0
            && let Some(length) = self.bracket_note(self.at)
            && !self.rest()[..length].bytes().any(|b| b.is_ascii_digit())
        {
            self.at += length;
        }
    }

    fn quoted(&mut self, slashes: usize, quote: Option<char>) -> bool {
        let Some(quote @ ('"' | '\'')) = quote else {
            return false;
        };
        let start = self.at + slashes + 1;
        if self.depth == 0 && (!self.fresh || !self.many || self.inside) {
            // The quote that closes a text with a list in it, or an item before a comma.
            let goes_on = !self.fresh && self.text[start..].starts_with(',');
            if goes_on {
                self.at = start;
                self.inside = false;
            }
            return goes_on;
        }
        let inside = &self.text[start..];
        let end = start + inside.find([quote, '\\', '\n']).unwrap_or(inside.len());
        let tail = self.text[end..].trim_start_matches('\\');
        let close = self.text.len() - tail.len();
        if tail.starts_with(quote) {
            let item = &self.text[start..end];
            let named = names_field(&tail[1..]);
            let index = named && item.len() <= 3 && is_number(item);
            let field = named && !index && !self.is_item(item, self.at, &tail[1..]);
            if field && !(self.depth > 0 && self.many && is_field_name(item)) {
                return false;
            }
            let value = self.value && !is_id_like(item) || self.is_field_value(item);
            let state = self.behind > 0 && is_state(item);
            if !index && !field && !value && !state {
                self.push(start..end, false);
            }
            self.field = field && holds_number(item);
            self.index = if is_number(item) { item.len() } else { 0 };
            self.behind = 0;
            self.at = close + 1;
            self.skip_note();
        } else if close > end {
            // An escaped character. No id has one, so go to the quote that ends the item.
            self.at = tail
                .find(quote)
                .map_or(self.text.len(), |more| close + more + 1);
        } else {
            self.push(start..end, false);
            self.at = end;
        }
        self.fresh = false;
        self.first = false;
        true
    }

    /// Up to the end of the word, or to a field behind another sign than a comma: "2|deviceIds=", "2&deviceIds=".
    fn whole_word(&self) -> &'a str {
        let mut before = 'a';
        let end = self.rest().char_indices().find(|(at, c)| {
            let begins = !in_name(before) && c.is_ascii_alphabetic();
            before = *c;
            ends_word(*c) || begins && self.is_field(self.at + at, true)
        });
        &self.rest()[..end.map_or(self.rest().len(), |(at, _)| at)]
    }

    /// In a list without brackets, goes behind the state of a marker ("[PERSON_1]=online"), as [Self::word] did with the id.
    fn skip_state(&mut self) {
        if self.depth > 0 || !self.rest().starts_with('=') {
            return;
        }
        self.at += 1;
        let length = marker_len(self.rest()).unwrap_or_else(|| self.whole_word().len());
        self.at += length;
        self.at += note_len(self.rest(), false).unwrap_or(0);
    }

    fn word(&mut self) -> bool {
        let bare = self.depth == 0;
        if bare && !self.fresh {
            return false;
        }
        if self.is_field(self.at, false) {
            // Between brackets more items can follow a field: "{total: 2, alice: online}".
            let name = self.rest().split(|c| !in_name(c)).next().unwrap_or("");
            let passes = !bare && self.many && is_field_name(name) && !speaks_of_ids(name);
            if passes {
                self.at += name.len();
                self.field = holds_number(name);
                self.index = 0;
                self.fresh = false;
                self.first = false;
            }
            return passes;
        }
        if bare && !self.many {
            // One value without brackets is no list. Only what can stand around one is looked for, and not in all of a long word.
            let around = self.rest().char_indices().take(MAX_WRAPPER);
            let mut around = around.skip_while(|(_, c)| !ends_word(*c));
            let Some((length, '(' | '[')) = around.next() else {
                return false;
            };
            let wraps = is_wrapper(&self.rest()[..length]);
            self.at += if wraps { length } else { 0 };
            return wraps;
        }
        let from = self.at;
        let whole = self.whole_word();
        let end = from + whole.len();
        let next = self.text[end..].chars().next();
        if matches!(next, Some('(' | '['))
            && self.fresh
            && (!bare || self.first)
            && is_wrapper(whole)
        {
            self.at = end;
            return true;
        }
        let word = whole.trim_end_matches([':', '.', '!', '?', '…', '|', '&']);
        let colon = whole.ends_with(':');
        let note = if bare {
            note_len(&self.text[end..], colon)
        } else {
            self.bracket_note(end).filter(|_| self.fresh)
        };
        // "alice=online" is an item and its state. An id with a line in it can have the sign too: "auth0|a=b".
        // Under the name of one id all of it is the id, unless a part of it looks like one.
        let pair = word.trim_end_matches('=').find('=').filter(|at| {
            let state = &word[at + 1..];
            let parts = self.many || is_id_like(&word[..*at]) || is_id_like(state);
            parts && (!word.contains('|') || is_state(state) || is_number(state))
        });
        let (item, state) = word.split_at(pair.unwrap_or(word.len()));
        let behind = &self.text[from + item.len()..];
        let style = sign_behind(behind);
        let index = is_number(word);
        let short = index && word.len() <= 3;
        let signed = !short && (colon || names_field(&self.text[end..]));
        let field = !bare && (signed || pair.is_some()) && is_field_name(item);
        let last = matches!(
            self.follows(end),
            None | Some(',' | ';' | ']' | ')' | '}' | '\\')
        );
        let alone = if bare {
            // "a,b" and the last one of "a, b". Where the first one has a state, all have, but "0=a, b" is not that clear.
            self.first
                || self.text[..from].ends_with(',')
                || self.style.is_some() && style == self.style
                || self.style == Some('=') && style == Some('[')
                || matches!(self.style, None | Some('='))
                    && matches!(next, None | Some(',' | '"' | '\'' | '\\' | '\n'))
        } else if self.fresh {
            self.many && (signed || pair.is_some() || note.is_some() || last)
        } else {
            // "{0: alice}". Behind a longer number it could be a state too.
            let named = item.contains(char::is_alphabetic) && !is_state(item);
            self.many && matches!(self.behind, 1..=3) && named && last
        };
        let taken = item.contains(char::is_alphanumeric) && (alone || is_id_like(word));
        let whole = self.many || pair.is_none();
        if taken && !field && !self.is_field_value(item) && (whole || is_id_like(item)) {
            // Behind a comma "bob: here" could be a field as well, unless a state or a note in brackets follows.
            let sure = is_id_like(item) || !bare || self.first;
            let sure = sure
                || state_behind(behind).is_none_or(|(sign, text)| sign == '[' || is_state(text));
            self.push(from..from + item.len(), !sure);
        }
        // Behind "=" can also be the id: "0=alice", "name=alice". Only a state or a count is none.
        let state = state.trim_start_matches('=');
        let count = is_count(state) && (!is_id_like(state) || whole && holds_number(item));
        let known = state_behind(behind).is_some_and(|(_, text)| is_state(text));
        if taken && !count && !known && (whole || is_id_like(item) || is_id_like(state)) {
            let sure = is_id_like(state) || is_number(item) && item.len() <= 3;
            let end = from + word.len();
            self.push(end - state.len()..end, !sure);
        }
        if !taken && bare {
            return false;
        }
        self.at = end;
        if bare {
            self.at += note.unwrap_or(0);
        } else {
            self.skip_note();
        }
        if self.first {
            self.style = style;
        }
        self.value = colon && !index;
        self.index = if index { word.len() } else { 0 };
        self.behind = if colon { self.index } else { 0 };
        self.colons &= !(self.first && word.contains(':'));
        self.fresh = false;
        self.first = false;
        // "missing, 3 retries" goes on as a sentence.
        !(bare && is_no_value(word))
    }
}
