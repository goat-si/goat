//! Finds the items of a list that stands in a text: "[\"a\", \"b\"]" as logs, Rust's Debug and JSON inside a string write it, and
//! "a,b" without brackets. What an item means is up to the caller.
//!
//! The walk only goes forward and reads each character a fixed number of times, so there is no limit on the length of a list. A
//! limit would leave every item behind it unread. A list that the text cuts off ends where the text ends.

use std::ops::Range;

/// Longest name of a type in front of its value, as in "Some(".
const MAX_WRAPPER: usize = 48;

/// Characters that end an item without quotes.
fn ends_word(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '\\' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'
        )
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

struct Walk<'a> {
    text: &'a str,
    at: usize,
    /// Open brackets. Zero is a list without any.
    depth: usize,
    /// Whether the outer brackets are those of a set ("{\"a\", \"b\"}").
    set: bool,
    /// Whether nothing but a comma or a bracket stands before the next item.
    fresh: bool,
    items: Vec<Range<usize>>,
}

/// The items of the list at "start", and where it ends. "many" says that the name in front of it speaks of several values: only
/// then a list can do without brackets, and an item can be a plain word.
pub(crate) fn items(
    text: &str,
    start: usize,
    many: bool,
    is_no_value: impl Fn(&str) -> bool,
) -> (Vec<Range<usize>>, usize) {
    let mut walk = Walk {
        text,
        at: start,
        depth: 0,
        set: false,
        fresh: true,
        items: Vec::new(),
    };
    while walk.step(start, many, &is_no_value) {}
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

    /// Goes one part further. False at the end of the list, and at what cannot be in one.
    fn step(&mut self, start: usize, many: bool, is_no_value: &impl Fn(&str) -> bool) -> bool {
        let Some(c) = self.rest().chars().next() else {
            return false;
        };
        let slashes = self.rest().len() - self.rest().trim_start_matches('\\').len();
        let after_slashes = self.text[self.at + slashes..].chars().next();
        match c {
            _ if c.is_whitespace() => {
                // Without brackets a blank can only stand after a comma.
                if self.depth == 0 && !(self.fresh && matches!(c, ' ' | '\t')) {
                    return false;
                }
                self.at += c.len_utf8();
            }
            '\\' if self.depth > 0 && matches!(after_slashes, Some('n' | 'r' | 't')) => {
                self.at += slashes + 1;
            }
            '"' | '\'' | '\\' => return self.quoted(slashes, after_slashes, many),
            '[' | '(' => {
                if let Some(len) = marker_len(self.rest()) {
                    self.at += len;
                    self.fresh = false;
                } else if self.depth == 0 && !self.fresh {
                    return false;
                } else {
                    self.at += 1;
                    self.depth += 1;
                    self.fresh = true;
                }
            }
            '{' if self.at == start => {
                self.at += 1;
                self.depth = 1;
                self.set = true;
            }
            ']' | ')' | '}' => {
                let closes = if c == '}' {
                    self.set && self.depth == 1
                } else {
                    self.depth > 0
                };
                if !closes {
                    return false;
                }
                self.at += 1;
                self.depth -= 1;
                self.fresh = false;
                return self.depth > 0;
            }
            ',' if !(self.depth == 0 && self.fresh) => {
                self.at += 1;
                self.fresh = true;
            }
            ',' | ';' | '&' if self.depth > 0 => {
                self.at += 1;
                self.fresh |= c != '&';
            }
            ',' | ';' | '{' | '<' | '>' => return false,
            _ => return self.word(start, many, is_no_value),
        }
        true
    }

    fn quoted(&mut self, slashes: usize, quote: Option<char>, many: bool) -> bool {
        let Some(quote @ ('"' | '\'')) = quote else {
            return false;
        };
        let start = self.at + slashes + 1;
        if self.depth == 0 && (!self.fresh || !many) {
            // The quote that closes a text with a list in it, or an item before a comma.
            let goes_on = !self.fresh && self.text[start..].starts_with(',');
            self.at = if goes_on { start } else { self.at };
            return goes_on;
        }
        let inside = &self.text[start..];
        let end = start + inside.find([quote, '\\', '\n']).unwrap_or(inside.len());
        let tail = self.text[end..].trim_start_matches('\\');
        let close = self.text.len() - tail.len();
        self.fresh = false;
        if tail.starts_with(quote) {
            // The name of a field, so this is no list.
            if self.follows(close + 1) == Some(':') {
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
        true
    }

    fn word(&mut self, start: usize, many: bool, is_no_value: &impl Fn(&str) -> bool) -> bool {
        let bare = self.depth == 0;
        if bare && !many {
            // One value without brackets is no list. Only what can stand around one is looked for, and not in all of a long word.
            let around = self.rest().char_indices().take(MAX_WRAPPER);
            let mut around = around.skip_while(|(_, c)| !ends_word(*c));
            let Some((at, '(' | '[')) = around.next() else {
                return false;
            };
            self.at += at;
            return at > 0;
        }
        let whole = &self.rest()[..self.rest().find(ends_word).unwrap_or(self.rest().len())];
        let (from, end) = (self.at, self.at + whole.len());
        let next = self.text[end..].chars().next();
        // "Some(", "DeviceId(" and "vec![" stand around a list or an item.
        if matches!(next, Some('(' | '[')) && self.fresh {
            self.at = end;
            return true;
        }
        // The name of a field ("id: 1"). A word with more in it is read as a value, so that nobody reads all of it again.
        let field = whole
            .strip_suffix(':')
            .is_some_and(|name| !name.contains([':', '=']));
        if bare && !self.fresh || field && next != Some(',') {
            return false;
        }
        let word = whole.trim_end_matches([':', '.', '!', '?', '…']);
        let alone = if bare {
            // "a,b" and the last one of "a, b".
            from == start
                || self.text[..from].ends_with(',')
                || matches!(next, None | Some(',' | '"' | '\'' | '\\' | '\n'))
        } else {
            many && self.fresh
                && matches!(
                    self.follows(end),
                    None | Some(',' | ';' | ']' | ')' | '}' | '\\')
                )
        };
        self.at = end;
        self.fresh = false;
        if word.contains(char::is_alphanumeric) && (alone || is_id_like(word)) {
            self.items.push(from..from + word.len());
        } else if bare {
            self.at = from;
            return false;
        }
        // "missing, 3 retries" goes on as a sentence.
        !(bare && is_no_value(word))
    }
}
