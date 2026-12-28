//! Finds the items of a list that stands in a text: "[\"a\", \"b\"]" as logs, Rust's Debug and JSON inside a string write it, and
//! "a,b" without brackets. What an item means is up to the caller.
//!
//! The walk only goes forward and reads each character a fixed number of times, so there is no limit on the length of a list. A
//! limit would leave every item behind it unread. A list that the text cuts off ends where the text ends, and any list ends in
//! front of the next field ("devices=2, deviceIds=[..]"), whose own name says what it holds.

use std::ops::Range;

use crate::names::{is_no_value, named, singular};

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

/// Last words of names that fields have and ids do not.
const FIELD_WORDS: &[&str] = &[
    "at", "attempt", "attempts", "base64", "bytes", "code", "commit", "count", "duration",
    "elapsed", "error", "event", "host", "http2", "index", "ipv4", "ipv6", "kind", "label",
    "level", "limit", "md5", "message", "mode", "model", "ms", "name", "path", "platform", "port",
    "reason", "result", "retries", "retry", "role", "sha1", "sha256", "size", "sizes", "source",
    "state", "status", "time", "title", "total", "type", "url", "value", "version",
];

fn is_field_word(name: &str) -> bool {
    let last = name.rsplit(['_', '-', '.']).next().unwrap_or(name);
    FIELD_WORDS.contains(&last.to_ascii_lowercase().as_str())
}

fn is_number(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit())
}

/// How a state or note is written behind an item: its sign, and whether it has a digit in it.
type Style = (char, bool);

/// The style of what stands behind an item or a name.
fn style_of(after: &str) -> Option<Style> {
    let text = after_blanks(after);
    let (sign, value) =
        if let Some(value) = text.strip_prefix("->").or_else(|| text.strip_prefix("=>")) {
            ('>', value)
        } else if let Some(value) = text.strip_prefix(['=', ':']) {
            (if text.starts_with('=') { '=' } else { ':' }, value)
        } else if text.len() < after.len() && text.starts_with(['[', '(']) {
            ('[', &text[1..])
        } else {
            return None;
        };
    let value = after_blanks(value);
    let mut read = value.chars().take(MAX_NOTE);
    let mut read = read
        .by_ref()
        .take_while(|c| !matches!(c, ',' | ';' | '\n' | ']' | ')' | '}'))
        .peekable();
    // The end of a base64 text has a sign, but no value behind it.
    read.peek()?;
    Some((sign, read.any(|c| c.is_ascii_digit())))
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
    /// How the state behind the first item is written ("Q01E=online"). Only a word with the same behind it is an item as well.
    style: Option<Style>,
    /// Whether a sign stands before the next item, so that it says something about the one before.
    value: bool,
    /// Whether the last item can be the index of one in a list ("0 => \"a\"").
    index: bool,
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
        index: false,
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
        if !self.many || speaks_of_ids(name) || is_field_word(name) || !(self.is_id)(name) {
            return false;
        }
        if is_id_like(name) || self.depth > 0 || at == self.start {
            return true;
        }
        match (self.style, style_of(after)) {
            (Some(first), Some(this)) => first == this,
            // "alice,bob => failed": the note can be one on all of them. "sizes => 2" is a field.
            (None, Some(('>' | '[', digit))) => !digit,
            _ => false,
        }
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
            ':' | '=' | '>' | '<' if !bare => {
                self.at += 1;
                self.value = !self.index;
                self.fresh = false;
            }
            '-' if !bare && self.rest().starts_with("->") => {
                self.at += 2;
                self.value = !self.index;
                self.fresh = false;
            }
            '[' | '(' => {
                if let Some(len) = marker_len(self.rest()) {
                    self.at += len;
                    self.fresh = false;
                    self.first = false;
                    self.skip_note();
                } else if bare && !self.first {
                    return false;
                } else {
                    self.at += 1;
                    self.depth += 1;
                    self.fresh = true;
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
            if field && !(self.depth > 0 && self.many && is_field_word(item)) {
                return false;
            }
            if !index && !field && (!self.value || is_id_like(item)) {
                self.push(start..end, named && !is_id_like(item));
            }
            self.index = is_number(item);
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

    fn word(&mut self) -> bool {
        let bare = self.depth == 0;
        if bare && !self.fresh || self.is_field(self.at, false) {
            return false;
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
        // Up to the end of the word, or to a field behind another sign than a comma: "2|deviceIds=", "2&deviceIds=".
        let mut before = 'a';
        let end = self.rest().char_indices().find(|(at, c)| {
            let begins = !in_name(before) && c.is_ascii_alphabetic();
            before = *c;
            ends_word(*c) || begins && self.is_field(from + at, true)
        });
        let whole = &self.rest()[..end.map_or(self.rest().len(), |(at, _)| at)];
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
        // "alice=online" is read as a whole.
        let pair = word.trim_end_matches('=').find('=');
        let style = style_of(&self.text[from + pair.unwrap_or(word.len())..]);
        let index = is_number(word);
        let short = index && word.len() <= 3;
        let signed = !short && (colon || names_field(&self.text[end..]));
        let alone = if bare {
            // "a,b" and the last one of "a, b". Where the first one has a state, all have.
            self.first
                || self.text[..from].ends_with(',')
                || self.style.is_some() && style == self.style
                || self.style.is_none()
                    && matches!(next, None | Some(',' | '"' | '\'' | '\\' | '\n'))
        } else {
            self.many
                && self.fresh
                && !(signed && is_field_word(word))
                && (signed
                    || pair.is_some()
                    || note.is_some()
                    || matches!(
                        self.follows(end),
                        None | Some(',' | ';' | ']' | ')' | '}' | '\\')
                    ))
        };
        if word.contains(char::is_alphanumeric) && (alone || is_id_like(word)) {
            let sure = is_id_like(word) || bare && self.first;
            let guess = !sure && (signed || pair.is_some() || bare && style.is_some());
            self.push(from..from + word.len(), guess);
        } else if bare {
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
        self.index = index;
        self.colons &= !(self.first && word.contains(':'));
        self.fresh = false;
        self.first = false;
        // "missing, 3 retries" goes on as a sentence.
        !(bare && is_no_value(word))
    }
}
