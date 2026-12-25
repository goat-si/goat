//! Plain text of an artifact for its summary and for content search. Linear in the text, no regex.

use goat2_contracts::{ARTIFACT_PREVIEW_MAX_BYTES, ArtifactKind};
use unicode_normalization::UnicodeNormalization as _;

/// The readable text of `text`, normalized (NFKC, single spaces), at most about `max_bytes` long:
/// the flag says that more text followed.
pub(super) fn plain_text(kind: &ArtifactKind, text: &str, max_bytes: usize) -> (String, bool) {
    let mut out = Collector::new(max_bytes);
    if matches!(kind, ArtifactKind::Html | ArtifactKind::Svg) {
        markup_text(text, &mut out);
    } else {
        out.push(text);
    }
    (out.text, out.cut)
}

/// The summary a list shows, at most [ARTIFACT_PREVIEW_MAX_BYTES] bytes.
pub(super) fn summary(kind: &ArtifactKind, text: &str) -> (String, bool) {
    plain_text(kind, text, ARTIFACT_PREVIEW_MAX_BYTES)
}

/// Collects normalized characters until the next one would pass the limit.
struct Collector {
    text: String,
    max: usize,
    space: bool,
    cut: bool,
}

impl Collector {
    fn new(max: usize) -> Self {
        Self {
            text: String::new(),
            max,
            space: false,
            cut: false,
        }
    }

    fn push(&mut self, part: &str) {
        for ch in part.nfkc() {
            if self.cut {
                return;
            }
            if ch.is_whitespace() || ch.is_control() {
                self.space = true;
                continue;
            }
            let space = self.space && !self.text.is_empty();
            if self.text.len() + usize::from(space) + ch.len_utf8() > self.max {
                self.cut = true;
                return;
            }
            if space {
                self.text.push(' ');
            }
            self.space = false;
            self.text.push(ch);
        }
    }
}

/// Text between tags; `script`, `style` and comments are skipped with their content.
fn markup_text(text: &str, out: &mut Collector) {
    let mut rest = text;
    while !out.cut {
        let Some(open) = rest.find('<') else {
            push_entities(rest, out);
            return;
        };
        push_entities(&rest[..open], out);
        rest = &rest[open..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            let Some(end) = comment.find("-->") else {
                return;
            };
            rest = &comment[end + 3..];
            continue;
        }
        let name: String = rest[1..]
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .take(16)
            .collect::<String>()
            .to_ascii_lowercase();
        let after = &rest[1..];
        if name.is_empty() && !after.starts_with(['/', '!', '?']) {
            // A bare "<" in text.
            out.push("<");
            rest = after;
            continue;
        }
        let Some(end) = tag_end(rest) else { return };
        rest = &rest[end..];
        if name == "script" || name == "style" {
            let Some(close) = find_closing(rest, &name) else {
                return;
            };
            rest = &rest[close..];
        }
        out.space = true;
    }
}

/// The byte after the `>` that ends the tag at the start of `text`, outside quoted values.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (at, b) in text.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(at + 1),
            None => {}
        }
    }
    None
}

/// Where `</name` starts, in any letter case.
fn find_closing(text: &str, name: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    text.match_indices("</").map(|(at, _)| at).find(|at| {
        bytes
            .get(at + 2..at + 2 + name.len())
            .is_some_and(|found| found.eq_ignore_ascii_case(name.as_bytes()))
    })
}

fn push_entities(text: &str, out: &mut Collector) {
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push(&rest[..at]);
        rest = &rest[at..];
        let entity = rest
            .bytes()
            .take(10)
            .position(|b| b == b';')
            .and_then(|end| Some((decode_entity(&rest[1..end])?, end + 1)));
        match entity {
            Some((ch, len)) => {
                out.push(ch.encode_utf8(&mut [0; 4]));
                rest = &rest[len..];
            }
            None => {
                out.push("&");
                rest = &rest[1..];
            }
        }
        if out.cut {
            return;
        }
    }
    out.push(rest);
}

fn decode_entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}
