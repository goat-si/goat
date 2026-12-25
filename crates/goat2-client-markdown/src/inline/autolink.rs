//! Autolinks: `<scheme:...>`, `<user@host>`, GFM extended autolinks (`http(s)://`, `www.`) and bare
//! `goat-thread://v1/<id>` and `codex://threads/<uuid>`. Every scan stops at whitespace or `<`, so a run of candidates stays linear.

use super::{BACKTICK, LinkDraft, Nk, Parser};
use crate::links::{LinkTarget, classify_link};
use crate::model::LinkKind;

const CODEX_THREADS: &str = "codex://threads/";

impl Parser<'_> {
    pub(super) fn push_autolink(
        &mut self,
        display: String,
        href: String,
        start: usize,
        end: usize,
    ) {
        let link = self.links.len();
        self.links.push(LinkDraft {
            kind: LinkKind::Autolink,
            href,
            title: None,
            c_start: start,
            c_end: end,
        });
        let node = self.push_node(Nk::Text, display, start, end, true);
        self.nodes[node].link = Some(link);
        self.pos = end;
    }

    /// `<scheme:...>` or `<user@host>`.
    pub(super) fn angle_autolink(&mut self) -> bool {
        let b = self.b;
        let at = self.pos;
        let mut i = at + 1;
        while i < b.len() && !matches!(b[i], b'<' | b'>') && b[i] > b' ' && b[i] != 0x7f {
            i += 1;
        }
        if b.get(i) != Some(&b'>') {
            return false;
        }
        let inner = &self.t[at + 1..i];
        let href = if is_uri_autolink(inner) {
            inner.to_string()
        } else if is_email(inner) {
            format!("mailto:{inner}")
        } else {
            return false;
        };
        self.push_autolink(inner.to_string(), href, at, i + 1);
        true
    }

    /// GFM extended autolinks, bare `goat-thread://v1/<id>` and bare `codex://threads/<uuid>`.
    pub(super) fn extended_autolink(&mut self) -> bool {
        let at = self.pos;
        let rest = &self.b[at..];
        let starts =
            |p: &str| rest.len() >= p.len() && rest[..p.len()].eq_ignore_ascii_case(p.as_bytes());
        if starts(CODEX_THREADS) {
            // Only a whole session id is a link, so `codex://threads/new` stays text.
            let end = at + CODEX_THREADS.len() + 36;
            let Some(text) = self.t.get(at..end).map(str::to_string) else {
                return false;
            };
            let goes_on = self.b.get(end).is_some_and(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'?' | b'#')
            });
            if goes_on || !matches!(classify_link(&text), LinkTarget::Thread { .. }) {
                return false;
            }
            self.push_autolink(text.clone(), text, at, end);
            return true;
        }
        if starts("goat-thread://v1/") {
            let id_start = at + "goat-thread://v1/".len();
            let mut end = id_start;
            for (off, ch) in self.t[id_start..].char_indices() {
                if ch.is_whitespace()
                    || matches!(ch, '(' | ')' | '<' | '>' | '[' | ']')
                    || is_bare_url_cjk_stop(ch)
                {
                    break;
                }
                end = id_start + off + ch.len_utf8();
            }
            while end > id_start
                && matches!(
                    self.b[end - 1],
                    b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'' | b'"'
                )
            {
                end -= 1;
            }
            if end == id_start {
                return false;
            }
            let text = self.t[at..end].to_string();
            self.push_autolink(text.clone(), text, at, end);
            return true;
        }
        let (www, domain_start) = if starts("https://") {
            (false, at + 8)
        } else if starts("http://") {
            (false, at + 7)
        } else if starts("www.") {
            (true, at)
        } else {
            return false;
        };
        // Valid domain: segments of [A-Za-z0-9_-] separated by "."; no "_" in the last two segments.
        let b = self.b;
        let mut d = domain_start;
        while d < b.len() && (b[d].is_ascii_alphanumeric() || matches!(b[d], b'-' | b'_' | b'.')) {
            d += 1;
        }
        let domain = &self.t[domain_start..d];
        let segments: Vec<&str> = domain.trim_end_matches('.').split('.').collect();
        if domain.is_empty()
            || segments.iter().any(|s| s.is_empty())
            || segments.iter().rev().take(2).any(|s| s.contains('_'))
        {
            return false;
        }
        if www && segments.len() < 2 {
            return false;
        }
        let mut end = d;
        for (off, ch) in self.t[d..].char_indices() {
            if ch.is_whitespace() || ch == '<' || is_bare_url_cjk_stop(ch) {
                break;
            }
            end = d + off + ch.len_utf8();
        }
        let mut opens = self.t[at..end].bytes().filter(|&c| c == b'(').count();
        let mut closes = self.t[at..end].bytes().filter(|&c| c == b')').count();
        while let Some(last) = self.t[..end].chars().next_back() {
            if end <= domain_start {
                break;
            }
            if matches!(
                last,
                '?' | '!' | '.' | ',' | ':' | '*' | '_' | '~' | '\'' | '"'
            ) {
                end -= 1;
            } else if last == ')' && closes > opens {
                end -= 1;
                closes -= 1;
            } else if last == ';' {
                let before = &self.t[at..end - 1];
                let amp = before.rfind('&');
                match amp {
                    Some(a)
                        if a + 1 < before.len()
                            && before[a + 1..].bytes().all(|c| c.is_ascii_alphanumeric()) =>
                    {
                        let cut = &self.t[at + a..end];
                        opens -= cut.bytes().filter(|&c| c == b'(').count();
                        closes -= cut.bytes().filter(|&c| c == b')').count();
                        end = at + a;
                    }
                    _ => break,
                }
            } else {
                break;
            }
        }
        if end <= domain_start {
            return false;
        }
        let text = self.t[at..end].to_string();
        let href = if www {
            format!("http://{text}")
        } else {
            text.clone()
        };
        self.push_autolink(text, href, at, end);
        true
    }
}

/// Hangul/CJK Unicode blocks where bare URL autolinking terminates (e.g.
/// `https://goat.si/docs에서` links only `https://goat.si/docs`). Explicit `<...>` and
/// `[...](...)` links are unaffected.
fn is_bare_url_cjk_stop(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x11FF // Hangul Jamo
            | 0x3000..=0x30FF // CJK Symbols/Punctuation, Hiragana, Katakana
            | 0x3130..=0x318F // Hangul Compatibility Jamo
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xA960..=0xA97F // Hangul Jamo Extended-A
            | 0xAC00..=0xD7AF // Hangul Syllables
            | 0xD7B0..=0xD7FF // Hangul Jamo Extended-B
            | 0xFF00..=0xFFEF // Halfwidth and Fullwidth Forms
    )
}

pub(super) fn is_uri_autolink(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    let scheme = &s[..colon];
    (2..=32).contains(&scheme.len())
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
}

pub(super) fn is_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.bytes().all(|c| {
            c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_{|}~-".contains(&c) || c == BACKTICK
        })
        && !domain.is_empty()
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}
