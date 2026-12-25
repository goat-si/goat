//! Raw leaf directives an agent leaks into its reply: a line that is only `::name{...}`.
//!
//! Codex writes them for its own client (`::browser-complete{title="..."}`). GOAT draws one of them,
//! `::artifact-template{...}`; every other one is noise to a person. The TypeScript twin is
//! `packages/goat2-client/src/leafDirectives.ts`, and `tests/fixtures/leaf-directives.json` holds the cases
//! both have to agree on.

use std::borrow::Cow;

/// The one directive GOAT draws (`goat2-client-markdown` `codex_directives`).
const SUPPORTED: &str = "artifact-template";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Line {
    Text,
    Directive,
    /// Unfinished: it may still become a directive.
    Pending,
}

/// `text` without the lines that are only a leaked leaf directive. Fenced and indented code, prose and
/// `::artifact-template{...}` stay as they are. While `streaming`, a last line that may still become a
/// leaked directive is left out too.
pub fn strip_leaf_directives(text: &str, streaming: bool) -> Cow<'_, str> {
    if !(text.contains("::") || (streaming && text.ends_with(':'))) {
        return Cow::Borrowed(text);
    }
    let mut fence: Option<(u8, usize)> = None;
    let mut kept: Option<String> = None;
    let mut start = 0;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        let mark = fence_mark(line);
        let drop = match (fence, mark) {
            (Some((ch, len)), Some((c, l, rest))) => {
                if c == ch && l >= len && rest.trim().is_empty() {
                    fence = None;
                }
                false
            }
            (Some(_), None) => false,
            (None, Some((c, l, _))) => {
                fence = Some((c, l));
                false
            }
            (None, None) => match classify(line) {
                Line::Text => false,
                Line::Directive => true,
                Line::Pending => streaming && !raw.ends_with('\n'),
            },
        };
        match (&mut kept, drop) {
            (None, true) => kept = Some(text[..start].to_owned()),
            (Some(out), false) => out.push_str(raw),
            _ => {}
        }
        start += raw.len();
    }
    kept.map_or(Cow::Borrowed(text), Cow::Owned)
}

/// A line without up to three leading spaces. None for an indented code line.
fn unindented(line: &str) -> Option<&str> {
    let body = line.trim_start_matches(' ');
    (line.len() - body.len() <= 3).then_some(body)
}

/// The fence character, its run length and what follows it.
fn fence_mark(line: &str) -> Option<(u8, usize, &str)> {
    let body = unindented(line)?;
    let ch = *body
        .as_bytes()
        .first()
        .filter(|c| matches!(c, b'`' | b'~'))?;
    let len = body.bytes().take_while(|c| *c == ch).count();
    let rest = &body[len..];
    (len >= 3 && !(ch == b'`' && rest.contains('`'))).then_some((ch, len, rest))
}

fn classify(line: &str) -> Line {
    let Some(body) = unindented(line) else {
        return Line::Text;
    };
    let Some(rest) = body.strip_prefix("::") else {
        return if body == ":" {
            Line::Pending
        } else {
            Line::Text
        };
    };
    let name_len = rest
        .bytes()
        .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
        .count();
    let (name, after) = rest.split_at(name_len);
    if name.is_empty() {
        return if after.is_empty() {
            Line::Pending
        } else {
            Line::Text
        };
    }
    if !name.as_bytes()[0].is_ascii_lowercase() {
        return Line::Text;
    }
    if after.is_empty() {
        return Line::Pending;
    }
    if name == SUPPORTED || !after.starts_with('{') {
        return Line::Text;
    }
    let after = after.trim_end();
    if after.ends_with('}') {
        Line::Directive
    } else if after.contains('}') {
        Line::Text
    } else {
        Line::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::strip_leaf_directives;

    #[derive(serde::Deserialize)]
    struct Vectors {
        settled: Vec<(String, String)>,
        streaming: Vec<(String, String)>,
    }

    #[test]
    fn matches_the_shared_vectors() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../tests/fixtures/leaf-directives.json")).unwrap();
        assert!(vectors.settled.len() > 20 && vectors.streaming.len() > 10);
        for (text, shown) in &vectors.settled {
            assert_eq!(
                strip_leaf_directives(text, false),
                *shown,
                "settled {text:?}"
            );
        }
        for (text, shown) in &vectors.streaming {
            assert_eq!(
                strip_leaf_directives(text, true),
                *shown,
                "streaming {text:?}"
            );
        }
    }

    #[test]
    fn a_streamed_directive_never_shows_a_part_of_itself() {
        let full = "Done.\n::browser-complete{title=\"Checked browser availability only\"}\nBye.";
        for (end, _) in full.char_indices() {
            let shown = strip_leaf_directives(&full[..end], true);
            assert!(!shown.contains(':'), "{shown:?}");
        }
    }
}
