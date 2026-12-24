//! The text of a mirrored terminal that may leave the host.
//!
//! The rules for secrets are those of `goat2-secret-redaction`. This module adds what a terminal does to text ([plain]: escape
//! sequences and invisible characters inside a secret; [rows]: a secret on more than one row) and looks for the exact
//! values the CLI was started with ([known]). [gutter] knows what programs put around a row, [names] what a credential is
//! called, and [keys] private keys. Where the end of a secret is not certain, more is hidden.
//!
//! What it cannot see: the rest of a secret that is in none of the known values, when the part that gives it its shape
//! has scrolled off the screen.

use goat2_secret_redaction::{find_first_live_secret_offset, replacement};

use super::reducer::PromptKind;
use super::ticket::{OptionRole, PromptContent, PromptSubject};

mod gutter;
mod keys;
mod known;
mod names;
mod plain;
mod rows;

pub const MAX_COMMAND_CHARS: usize = 4_000;
pub const MAX_QUESTION_CHARS: usize = 2_000;
pub const MAX_LABEL_CHARS: usize = 200;
/// Rounds of URL encoding that are looked through.
const MAX_LINK_DECODES: usize = 3;

/// Text that may be shown, and whether something in it was hidden.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Redacted {
    pub text: String,
    pub touched: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Clipped {
    pub text: String,
    pub touched: bool,
    pub clipped: bool,
}

/// Redacts everything one mirrored terminal shows. It holds the values its CLI was started with; one shorter than
/// `MIN_LIVE_SECRET_BYTES` is not kept, and only the shared rules can find it.
#[derive(Default)]
pub struct MirrorRedactor {
    known: known::KnownValues,
}

impl std::fmt::Debug for MirrorRedactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MirrorRedactor").finish_non_exhaustive()
    }
}

impl MirrorRedactor {
    pub fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            known: known::KnownValues::new(values),
        }
    }

    /// Redacts a screen or a complete block of rows, as they are drawn. Output that still moves the cursor between its
    /// characters is hidden whole: without the screen, nobody can tell which of them stand side by side.
    pub fn screen(&self, raw: &str) -> Redacted {
        self.rows(raw, |_| None)
    }

    /// Redacts a block that still grows, from all of its text so far: the end is held back while it may be part of a
    /// secret that is not printed in full. Call it again with the longer text, and [Self::screen] once it is complete.
    pub fn growing(&self, raw_so_far: &str) -> Redacted {
        self.rows(raw_so_far, |plain| Some(self.settled_len(plain)))
    }

    /// A window title, a program's own status message, a notification or a summary: one short text, redacted first and
    /// cut after, so a cut never leaves half a secret that no rule knows.
    pub fn label(&self, raw: &str, max_chars: usize) -> Clipped {
        let Redacted { mut text, touched } = self.screen(raw);
        let cut = text.char_indices().nth(max_chars).map(|(at, _)| at);
        if let Some(at) = cut {
            text.truncate(at);
            text.push('…');
        }
        Clipped {
            text,
            touched,
            clipped: cut.is_some(),
        }
    }

    /// The addresses of the OSC 8 links in terminal output, redacted.
    pub fn links(&self, raw: &str) -> Vec<Redacted> {
        let links = plain::parse(raw).links;
        links.iter().map(|link| self.link(link)).collect()
    }

    /// Redacts the address of a link. A secret that shows only once the address is decoded takes the query and the
    /// fragment with it, or the whole address when it is in the rest.
    pub fn link(&self, raw: &str) -> Redacted {
        let plain = plain::parse(raw);
        if plain.moved {
            return self.screen(raw);
        }
        let address: String = plain.text.split_whitespace().collect();
        let shown = self.rows(&address, |_| None);
        // What hides a part of the address can take away the name or the scheme that something encoded in it needs.
        let is_changed = find_first_live_secret_offset(address.as_bytes()).is_some()
            || !self.known.find(&address).is_empty();
        let hides_more = |shown: &str, address: &str| {
            self.hides_more_decoded(shown) || (is_changed && self.hides_more_decoded(address))
        };
        if !hides_more(&shown.text, &address) {
            return shown;
        }
        let front = shown.text.split(['?', '#']).next().unwrap_or_default();
        let address_front = address.split(['?', '#']).next().unwrap_or_default();
        let text = if front.len() == shown.text.len() || hides_more(front, address_front) {
            replacement().to_owned()
        } else {
            format!("{front}?{}", replacement())
        };
        Redacted {
            text,
            touched: true,
        }
    }

    fn hides_more_decoded(&self, text: &str) -> bool {
        let mut encoded = text.to_owned();
        for _ in 0..MAX_LINK_DECODES {
            let decoded = percent_decoded(&encoded);
            if decoded == encoded {
                return false;
            }
            if rows::visible(&self.rows(&decoded, |_| None).text) < rows::visible(&decoded) {
                return true;
            }
            encoded = decoded;
        }
        // Encoded again and again: nobody needs to read that.
        percent_decoded(&encoded) != encoded
    }

    fn rows(&self, raw: &str, settled: impl Fn(&str) -> Option<usize>) -> Redacted {
        let plain = plain::parse(raw);
        if plain.moved {
            return Redacted {
                text: replacement().to_owned(),
                touched: true,
            };
        }
        let text = plain.text.as_str();
        let joined = keys::Joined::of(text);
        // All of the text tells what is hidden, also when only a part of it is shown: what tells it can be held back.
        let mut hidden = self.hidden(text, &joined, joined.text.len());
        let mut len = text.len();
        if let Some(end) = settled(&joined.text) {
            len = joined.original_end(end);
            hidden.truncate(len);
            let alone = self.hidden(&text[..len], &joined, end);
            for (hidden, alone) in hidden.iter_mut().zip(alone) {
                *hidden |= alone;
            }
        }
        rows::shown(&text[..len], &hidden)
    }

    /// Which bytes of `text` are hidden, which is `joined` up to `end`.
    fn hidden(&self, text: &str, joined: &keys::Joined, end: usize) -> Vec<bool> {
        let keys = joined.key_bytes(end, text.len());
        rows::hidden(text, &self.known.find(text), &keys)
    }

    /// How much of a growing text can be shown: complete rows, without a last word that may be the start of a secret or
    /// the name before one, without an open private key block or quoted credential, and without the start of a known value.
    fn settled_len(&self, plain: &str) -> usize {
        let mut end = self.settled_words(plain);
        if let Some((address, rest)) = last_address(&plain[..end])
            && is_open_address(&plain[rest..end])
        {
            // The break can be before the slashes.
            let row_start = |at: usize| plain[..at].rfind('\n').map_or(0, |newline| newline + 1);
            end = row_start(row_start(address).saturating_sub(1));
        }
        // The end marker of a private key hides the rows above it, so they wait until all of it is there.
        match plain[..end].rfind(keys::END) {
            Some(at) if keys::key_marker(&plain[at..end], keys::END).0.is_none() => {
                keys::block_start(&plain[..at])
            }
            _ => end,
        }
    }

    fn settled_words(&self, plain: &str) -> usize {
        let row_start = |at: usize| plain[..at].rfind('\n').map_or(0, |newline| newline + 1);
        let mut end = row_start(plain.len());
        if let Some(start) = self.known.open_start(plain) {
            end = end.min(start);
        }
        if let Some(begin) = plain.rfind(keys::BEGIN)
            && !plain[begin..].contains(keys::END)
        {
            end = end.min(begin);
        }
        // The value of a quoted credential may have started any number of rows above.
        let mut quoted: Option<(usize, char)> = None;
        let mut at = 0;
        for row in plain[..end].split_inclusive('\n') {
            quoted = match quoted {
                Some((_, quote)) if row.contains(quote) => None,
                Some(open) if !row.trim_matches(gutter::is_frame).is_empty() => Some(open),
                _ => names::open_secret_quote(row.trim_end_matches(gutter::is_frame))
                    .map(|(_, quote)| (at, quote)),
            };
            at += row.len();
        }
        if let Some((start, _)) = quoted {
            end = end.min(start);
        }
        let mut above = end;
        let mut skipped_plain_word = false;
        while above > 0 {
            // It is after a line break, or inside a row where something before it was held back.
            let row_end = plain[..above].strip_suffix('\n').map_or(above, str::len);
            let start = row_start(row_end);
            let row = &plain[start..row_end];
            let core = row.trim_matches(gutter::is_frame);
            let Some(word) = core.split_whitespace().next_back() else {
                break;
            };
            above = start;
            // A number before it belongs to the file view, and the word can go on from the row above.
            let is_one_word = !gutter::numbered_text(row).contains(char::is_whitespace);
            if may_be_secret(word) {
                end = start;
                if !is_one_word {
                    return start + row.rfind(word).unwrap_or(0);
                }
                skipped_plain_word = false;
            } else if is_one_word && !skipped_plain_word {
                // One row of a secret can look like a word. What is above it decides.
                skipped_plain_word = true;
            } else {
                break;
            }
        }
        end
    }
}

/// Where the last two slashes of an address are, and what comes after them. The terminal can break the row between them.
fn last_address(text: &str) -> Option<(usize, usize)> {
    let together = text.rfind("//").map(|at| (at, at + 2));
    let apart = text.rmatch_indices('\n').find_map(|(at, _)| {
        let above = &text[..at];
        let row = above.rfind('\n').map_or(0, |newline| newline + 1);
        let slash = above[row..row + gutter::text_end(&above[row..])].strip_suffix('/')?;
        let below = &text[at + 1..];
        let below = below.split('\n').next().unwrap_or_default();
        let start = gutter::READINGS
            .iter()
            .map(|start_of| start_of(below))
            .find(|start| below[*start..].starts_with('/'))?;
        let place = (row + slash.len(), at + 1 + start + 1);
        slash.ends_with(':').then_some(place)
    });
    together.max(apart)
}

/// Whether an address may go on with a password, from the text after its slashes: only its `@` tells that there is one.
fn is_open_address(text: &str) -> bool {
    let (first, below) = text.split_once('\n').unwrap_or((text, ""));
    let first = &first[..gutter::text_end(first)];
    // The digits after a colon can be a port or the start of a password. An empty row ends both.
    let is_over = below
        .split_inclusive('\n')
        .any(|row| row.ends_with('\n') && gutter::numbered_text(row).is_empty());
    if is_over {
        return false;
    }
    let below: String = below.split('\n').map(gutter::numbered_text).collect();
    let word = [first, &below].concat();
    word.contains(':')
        && !word.contains(|c: char| c.is_whitespace() || matches!(c, '@' | '/' | '?' | '#'))
}

/// Whether a word looks like more than prose: a key, a part of one, or a name that a value follows.
fn may_be_secret(word: &str) -> bool {
    let word = word.trim_end_matches(['.', ',', ';', '!', '?', ')']);
    word.chars().count() >= 20
        || ["bearer", "basic"]
            .iter()
            .any(|scheme| word.eq_ignore_ascii_case(scheme))
        || word
            .chars()
            .any(|c| c.is_ascii_digit() || (c.is_ascii_punctuation() && c != '\''))
        || word.chars().skip(1).any(|c| c.is_ascii_uppercase())
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |at: usize| {
        bytes
            .get(at)
            .and_then(|b| char::from(*b).to_digit(16))
            .and_then(|digit| u8::try_from(digit).ok())
    };
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (hex(at + 1), hex(at + 2))
        {
            out.push(high * 16 + low);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Why the options that let the program go on are not offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApproveHidden {
    /// Something in the command or the question was redacted.
    Redacted,
    /// Not all of it is shown.
    Clipped,
    /// It holds characters that make it look like something else.
    Disguised,
    /// What the answer decides about could not be read.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionView {
    pub label: String,
    pub role: OptionRole,
    pub offered: bool,
}

/// A prompt in the form that may be shown, its options in the order of the content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptView {
    pub kind: PromptKind,
    pub question: String,
    pub command: Option<String>,
    pub options: Vec<OptionView>,
    pub redaction_touched_command: bool,
    /// A person must not agree to what they were not shown: set, only declining is offered, for a question too.
    pub approve_hidden: Option<ApproveHidden>,
}

impl PromptView {
    pub fn of(content: &PromptContent, redactor: &MirrorRedactor) -> Self {
        let question = redactor.label(&content.question, MAX_QUESTION_CHARS);
        let (raw_command, complete) = match &content.subject {
            PromptSubject::Command { text, complete } => (Some(text.as_str()), *complete),
            PromptSubject::Question | PromptSubject::Unknown => (None, true),
        };
        let command = raw_command.map(|command| redactor.label(command, MAX_COMMAND_CHARS));
        let redaction_touched_command = command.as_ref().is_some_and(|c| c.touched);

        let disguised =
            plain::is_disguised(&content.question) || raw_command.is_some_and(plain::is_disguised);
        let any =
            |test: fn(&Clipped) -> bool| test(&question) || command.as_ref().is_some_and(test);
        let nothing_to_read = content.subject == PromptSubject::Unknown
            || command.as_ref().unwrap_or(&question).text.trim().is_empty();
        let approve_hidden = if disguised {
            Some(ApproveHidden::Disguised)
        } else if any(|text| text.touched) {
            Some(ApproveHidden::Redacted)
        } else if !complete || any(|text| text.clipped) {
            Some(ApproveHidden::Clipped)
        } else if nothing_to_read {
            Some(ApproveHidden::Missing)
        } else {
            None
        };

        let options = content
            .options
            .iter()
            .map(|option| {
                let label = redactor.label(&option.label, MAX_LABEL_CHARS);
                let whole = !label.touched && !label.clipped && !plain::is_disguised(&option.label);
                OptionView {
                    label: label.text,
                    role: option.role,
                    offered: option.role == OptionRole::Deny || (whole && approve_hidden.is_none()),
                }
            })
            .collect();
        Self {
            kind: content.kind,
            question: question.text,
            command: command.map(|command| command.text),
            options,
            redaction_touched_command,
            approve_hidden,
        }
    }
}
