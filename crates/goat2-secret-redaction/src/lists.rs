//! Finds the items of a list that stands in a text: "[\"a\", \"b\"]" as logs, Rust's Debug and JSON inside a string write it, and
//! "a,b" without brackets. What an item means is up to the caller.
//!
//! The walk only goes forward and reads each character a fixed number of times, so there is no limit on the length of a list. A
//! limit would leave every item behind it unread. A list that the text cuts off ends where the text ends, and any list ends in
//! front of the next field ("devices=2, deviceIds=[..]"), whose own name says what it holds.

use std::ops::Range;

use crate::names::{named, singular};

/// Longest name of a type in front of its value, as in "Some(".
const MAX_WRAPPER: usize = 48;
/// Longest name of a field, and most blanks around the sign behind it.
const MAX_FIELD: usize = 64;
const MAX_BLANKS: usize = 4;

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

/// Whether a name in quotes that ends here is the name of a field.
fn names_field(after: &str) -> bool {
    let after = after_blanks(after);
    after.starts_with([':', '=']) || after.starts_with("->")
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
    items: Vec<Range<usize>>,
}

/// The items of the list at "start", and where it ends. For "many" see [Walk::many].
pub(crate) fn items(
    text: &str,
    start: usize,
    many: bool,
    is_no_value: impl Fn(&str) -> bool,
) -> (Vec<Range<usize>>, usize) {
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
        items: Vec::new(),
    };
    while walk.step(&is_no_value) {}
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

    /// Whether a field begins at "at": a name, a sign and the start of a value. Between brackets only a quote or bracket says that
    /// for sure, because "q=1" can be an item there. "within" says that "at" is inside of a word, where "auth0|b:1" is one item unless the name speaks of ids.
    fn is_field(&self, at: usize, within: bool) -> bool {
        let rest = &self.text[at..];
        let length = rest.chars().take(MAX_FIELD + 1).take_while(|c| in_name(*c));
        let length = length.count();
        if length > MAX_FIELD || !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return false;
        }
        let bare = self.depth == 0;
        let loose = bare || self.set;
        let sign = after_blanks(&rest[length..]);
        let apart = sign.len() < rest.len() - length;
        // Whether a value in quotes or brackets begins here.
        let opens = |value: &str| {
            value.starts_with(['[', '{', '('])
                || !(bare && self.inside) && value.trim_start_matches('\\').starts_with(['"', '\''])
        };
        if sign.starts_with("=>") || sign.starts_with("->") {
            return true;
        }
        if let Some(value) = sign.strip_prefix('=') {
            // The end of a base64 text has the sign too, but no value behind it.
            let plain = value.starts_with(|c: char| !ends_word(c) && !matches!(c, '=' | '&'));
            return opens(value) || loose && (plain || apart);
        }
        if let Some(value) = sign.strip_prefix(':') {
            let next = after_blanks(value);
            if next.len() < value.len() {
                // "userIds: alice: timed out" begins with a value.
                return opens(next) || at != self.start || !bare;
            }
            let plain = value.starts_with(|c: char| !ends_word(c) && c != ':');
            let follows = if within {
                let name = rest[..length].rsplit('.').next().unwrap_or("");
                self.text[..at].ends_with('&') || named(singular(name)).is_some()
            } else {
                self.set || bare && at != self.start && self.colons && !self.inside
            };
            return opens(value) || plain && follows;
        }
        loose && apart && sign.starts_with(['[', '{'])
    }

    /// Goes one part further. False at the end of the list, and at what cannot be in one.
    fn step(&mut self, is_no_value: &impl Fn(&str) -> bool) -> bool {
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
            '[' | '(' => {
                if let Some(len) = marker_len(self.rest()) {
                    self.at += len;
                    self.fresh = false;
                    self.first = false;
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
            }
            ';' | '&' if !bare => {
                self.at += 1;
                self.fresh |= c == ';';
            }
            ',' | ';' | '&' | '{' | '<' | '>' => return false,
            _ => return self.word(is_no_value),
        }
        true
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
            if names_field(&tail[1..]) {
                return false;
            }
            self.items.push(start..end);
            self.at = close + 1;
        } else if close > end {
            // An escaped character. No id has one, so go to the quote that ends the item.
            self.at = tail
                .find(quote)
                .map_or(self.text.len(), |more| close + more + 1);
        } else {
            self.items.push(start..end);
            self.at = end;
        }
        self.fresh = false;
        self.first = false;
        true
    }

    fn word(&mut self, is_no_value: &impl Fn(&str) -> bool) -> bool {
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
        let alone = if bare {
            // "a,b" and the last one of "a, b".
            self.first
                || self.text[..from].ends_with(',')
                || matches!(next, None | Some(',' | '"' | '\'' | '\\' | '\n'))
        } else {
            self.many
                && self.fresh
                && matches!(
                    self.follows(end),
                    None | Some(',' | ';' | ']' | ')' | '}' | '\\')
                )
        };
        if word.contains(char::is_alphanumeric) && (alone || is_id_like(word)) {
            self.items.push(from..from + word.len());
        } else if bare {
            return false;
        }
        self.at = end;
        self.colons &= !(self.first && word.contains(':'));
        self.fresh = false;
        self.first = false;
        // "missing, 3 retries" goes on as a sentence.
        !(bare && is_no_value(word))
    }
}
