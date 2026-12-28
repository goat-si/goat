//! Slack formatting and chunking, mirroring `slack/routing.ts`.
use super::validate::{js_trim, utf16_len};
use regex::{Captures, Regex};
use std::sync::LazyLock;

/// Default chunk length from `routing.ts`.
pub const DEFAULT_SLACK_CHUNK_CHARS: usize = 3500;
/// Maximum number of reply chunks from `routing.ts`.
pub const MAX_SLACK_REPLY_CHUNKS: usize = 10;
// A missing regex leaves the corresponding transformation unchanged.
macro_rules! pattern {
    ($name:ident, $p:literal) => {
        static $name: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new($p).ok());
    };
}
pattern!(FENCE, r"^ {0,3}(`{3,}|~{3,})[ \t]*([^\n`]*)$");
pattern!(FENCE_ANY, r"(?m)^ {0,3}(?:`{3,}|~{3,})");
pattern!(
    LINK,
    r"\[((?:[^\]\[\n]|\[[^\]\[\n]*\])+)\]\((https?://[^)\s]+)\)"
);
// What a cut must not go through: a link, or Slack's own `<@U...>` syntax.
pattern!(
    WHOLE,
    r"\[(?:[^\]\[\n]|\[[^\]\[\n]*\])+\]\([a-z][a-z0-9+.\-]*://[^)\s]+\)|<[@#!][^<>\n]+>"
);
// A person or a channel, escaped with the rest of the text. A finished link is passed over.
pattern!(
    MENTION,
    r"<https?://[^>]*>|&lt;((?:@[UW]|#[CG])[A-Z0-9]{1,31}(?:\|[^&<>|\n]*)?)&gt;"
);
pattern!(CODE, r"```[\s\S]*?```|`[^`\n]+`");
pattern!(BOLDITALIC, r"\*\*\*([^*\n]+)\*\*\*");
pattern!(BOLD, r"\*\*([^*\n]+)\*\*");
pattern!(UNDER, r"__([^_\n]+)__");
pattern!(STRIKE, r"~~([^~\n]+)~~");
pattern!(HEADING, r"(?m)^#{1,6}[ \t]+(.+?)[ \t#]*$");
pattern!(MARKER, "\u{e000}([0-9]+)\u{e000}");
pattern!(LANG, r"(?m)^```[A-Za-z0-9_+#.\-]+\n");
fn replace(s: String, re: &Option<Regex>, replacement: &str) -> String {
    re.as_ref().map_or_else(
        || s.clone(),
        |r| r.replace_all(&s, replacement).into_owned(),
    )
}
/// Converts Markdown to Slack markup as `formatSlackMrkdwn` does. Mentions of people and channels outside code stay live.
pub fn format_slack_mrkdwn(text: &str) -> String {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\u{e000}', "");
    let mut stash = Vec::new();
    let hidden = CODE.as_ref().map_or_else(
        || escaped.clone(),
        |r| {
            r.replace_all(&escaped, |c: &Captures<'_>| {
                stash.push(c.get(0).map_or("", |m| m.as_str()).to_owned());
                format!("\u{e000}{}\u{e000}", stash.len() - 1)
            })
            .into_owned()
        },
    );
    let mut s = LINK.as_ref().map_or_else(
        || hidden.clone(),
        |r| {
            r.replace_all(&hidden, |c: &Captures<'_>| {
                format!(
                    "<{}|{}>",
                    c.get(2).map_or("", |m| m.as_str()).replace('|', "%7C"),
                    c.get(1).map_or("", |m| m.as_str())
                )
            })
            .into_owned()
        },
    );
    s = MENTION.as_ref().map_or_else(
        || s.clone(),
        |r| {
            r.replace_all(&s, |c: &Captures<'_>| {
                c.get(1).map_or_else(
                    || c.get(0).map_or("", |m| m.as_str()).to_owned(),
                    |m| format!("<{}>", m.as_str()),
                )
            })
            .into_owned()
        },
    );
    s = replace(s, &BOLDITALIC, "*_$1_*");
    s = replace(s, &BOLD, "*$1*");
    s = replace(s, &UNDER, "*$1*");
    s = replace(s, &STRIKE, "~$1~");
    s = HEADING.as_ref().map_or_else(
        || s.clone(),
        |r| {
            r.replace_all(&s, |c: &Captures<'_>| {
                let t = c.get(1).map_or("", |m| m.as_str());
                if t.starts_with('*') && t.ends_with('*') {
                    t.to_owned()
                } else {
                    format!("*{t}*")
                }
            })
            .into_owned()
        },
    );
    s = MARKER.as_ref().map_or_else(
        || s.clone(),
        |r| {
            r.replace_all(&s, |c: &Captures<'_>| {
                c.get(1)
                    .and_then(|m| m.as_str().parse::<usize>().ok())
                    .and_then(|n| stash.get(n))
                    .cloned()
                    .unwrap_or_default()
            })
            .into_owned()
        },
    );
    replace(s, &LANG, "```\n")
}
#[derive(Clone, Debug)]
struct Fence {
    marker: String,
    lang: String,
}
fn reserve(f: &Fence) -> usize {
    2 * f.marker.len() + f.lang.len() + 2
}
fn default_fence() -> Fence {
    Fence {
        marker: "```".into(),
        lang: String::new(),
    }
}
fn scan(text: &str, initial: Option<Fence>, start: bool) -> Option<Fence> {
    let mut open = initial;
    for (i, line) in text.split('\n').enumerate() {
        if i == 0 && !start {
            continue;
        }
        let Some(c) = FENCE.as_ref().and_then(|r| r.captures(line)) else {
            continue;
        };
        let marker = c.get(1).map_or("", |m| m.as_str());
        let info = js_trim(c.get(2).map_or("", |m| m.as_str()));
        if let Some(f) = &open {
            if marker.starts_with(f.marker.chars().next().unwrap_or('`'))
                && marker.len() >= f.marker.len()
                && info.is_empty()
            {
                open = None;
            }
        } else {
            let lang = if info
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_+#.-".contains(&b))
            {
                info.chars().take(20).collect()
            } else {
                String::new()
            };
            open = Some(Fence {
                marker: marker.into(),
                lang,
            });
        }
    }
    open
}
fn widest(text: &str) -> Fence {
    let mut result = default_fence();
    let mut open = None;
    for line in text.split('\n') {
        let prev = open.is_some();
        open = scan(line, open, true);
        if !prev
            && let Some(f) = &open
            && reserve(f) > reserve(&result)
        {
            result = f.clone();
        }
    }
    result
}
fn byte_cut(s: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        let next = n + c.len_utf16();
        if next > units {
            return if n == 0 { i + c.len_utf8() } else { i };
        }
        n = next;
        if n == units {
            return i + c.len_utf8();
        }
    }
    s.len()
}
// Truncating a Rust string cannot retain half a UTF-16 surrogate pair.
fn floor_cut(s: &str, units: usize) -> usize {
    let mut used = 0;
    for (i, c) in s.char_indices() {
        if used + c.len_utf16() > units {
            return i;
        }
        used += c.len_utf16();
    }
    s.len()
}
fn boundary(s: &str, limit: usize) -> usize {
    let cut = byte_cut(s, limit);
    if cut >= s.len() {
        return s.len();
    }
    let prefix = s.get(..cut).unwrap_or("");
    let preferred = limit * 4 / 10;
    let mut b = prefix
        .rfind("\n\n")
        .filter(|&i| utf16_len(prefix.get(..i).unwrap_or("")) >= preferred)
        .map(|i| i + 2)
        .or_else(|| prefix.rfind('\n').filter(|&i| i > 0).map(|i| i + 1))
        .or_else(|| {
            prefix
                .rfind(' ')
                .filter(|&i| utf16_len(prefix.get(..i).unwrap_or("")) >= preferred)
                .map(|i| i + 1)
        })
        .unwrap_or(cut);
    if let Some(re) = WHOLE.as_ref() {
        let window = s
            .get(..floor_cut(s, limit.saturating_add(512)))
            .unwrap_or(s);
        for m in re.find_iter(window) {
            if m.start() < b && b < m.end() && m.start() > 0 {
                b = m.start();
                break;
            }
            if m.start() >= b {
                break;
            }
        }
    }
    b
}
fn render(
    s: &str,
    inherited: Option<Fence>,
    start: bool,
    aware: bool,
    usable: usize,
    keep: bool,
    format: bool,
) -> (String, Option<Fence>) {
    let after = if aware {
        scan(s, inherited.clone(), inherited.is_some() || start)
    } else {
        None
    };
    let repair = |f: &Fence| aware && reserve(f) <= usable;
    let mut text = s.to_owned();
    if let Some(f) = inherited.filter(&repair) {
        text = format!("{}{}\n{}", f.marker, if keep { &f.lang } else { "" }, text);
    }
    if let Some(f) = after.as_ref().filter(|f| repair(f)) {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&f.marker);
    }
    (
        if format {
            format_slack_mrkdwn(&text)
        } else {
            text
        },
        after.filter(repair),
    )
}
/// Splits text using `chunkSlackMessage`, including fence repair.
pub fn chunk_slack_message(text: &str, max_chars: usize) -> Vec<String> {
    let cap = max_chars.max(1);
    if utf16_len(text) <= cap {
        return vec![text.into()];
    }
    let aware = cap >= 24 && FENCE_ANY.as_ref().is_some_and(|r| r.is_match(text));
    let widest = widest(text);
    let res = reserve(&widest);
    let usable = if aware {
        if res < cap {
            res
        } else {
            reserve(&default_fence())
        }
    } else {
        0
    };
    let budget = cap.saturating_sub(usable).max(1);
    let mut rest = text;
    let mut out = Vec::new();
    let mut open = None;
    let mut start = true;
    while !rest.is_empty() {
        let cut = if utf16_len(rest) > budget {
            boundary(rest, budget)
        } else {
            rest.len()
        };
        let Some(piece) = rest.get(..cut) else {
            break;
        };
        let (chunk, after) = render(piece, open, start, aware, usable, res < cap, false);
        out.push(chunk);
        open = after;
        start = piece.ends_with('\n');
        rest = rest.get(cut..).unwrap_or("");
        // The message just cut closed its fence itself: the text's own closing line would open an empty one.
        if start && let Some(after) = after_closing_line(rest, open.as_ref()) {
            (rest, open) = (after, None);
        }
    }
    out
}
/// The text after its first line, when that line closes `open`.
fn after_closing_line<'a>(text: &'a str, open: Option<&Fence>) -> Option<&'a str> {
    let (line, after) = text.split_once('\n').unwrap_or((text, ""));
    scan(line, Some(open?.clone()), true)
        .is_none()
        .then_some(after)
}
/// `text` from byte `at` on as a message of its own: a code block open there is opened again.
pub(crate) fn continued(text: &str, at: usize) -> String {
    let (shown, rest) = text.split_at(at);
    let line_start = shown.rfind('\n').map_or(0, |i| i + 1);
    let line_end = rest.find('\n').map_or(text.len(), |i| at + i);
    let before = scan(&text[..line_start], None, true);
    let open = scan(&text[..line_end], None, true);
    // A line that opens or closes a block counts as shown, however little of it was.
    let (rest, line_starts) = if before.is_some() == open.is_some() {
        (rest, at == line_start || at == line_end)
    } else {
        (&text[line_end..], true)
    };
    let Some(fence) = open else {
        return rest.to_owned();
    };
    let code = rest.strip_prefix('\n').unwrap_or(rest);
    let after = after_closing_line(code, Some(&fence));
    if let Some(after) = after.filter(|_| line_starts) {
        return after.to_owned();
    }
    if code.trim().is_empty() {
        return String::new();
    }
    // Marks from the middle of a line now open one, where they would close the block.
    let mark = if after.is_some() { "\u{200b}" } else { "" };
    format!("{}{}\n{mark}{code}", fence.marker, fence.lang)
}
/// Options for `chunkAndFormatSlackMessage`.
#[derive(Debug, Clone)]
pub struct ChunkOptions {
    pub max_chars: usize,
    pub format_mrkdwn: bool,
    pub max_chunks: usize,
    pub first_chunk_prefix: String,
}
impl Default for ChunkOptions {
    fn default() -> Self {
        Self {
            max_chars: 3500,
            format_mrkdwn: true,
            max_chunks: 10,
            first_chunk_prefix: String::new(),
        }
    }
}
/// Formats and splits text as `chunkAndFormatSlackMessage` does.
pub fn chunk_and_format_slack_message(raw: &str, options: &ChunkOptions) -> Vec<String> {
    let cap = options.max_chars.max(1);
    let max = options.max_chunks.max(1);
    let whole = if options.format_mrkdwn {
        format_slack_mrkdwn(raw)
    } else {
        raw.to_owned()
    };
    if utf16_len(&options.first_chunk_prefix) + utf16_len(&whole) <= cap {
        return vec![format!("{}{whole}", options.first_chunk_prefix)];
    }
    let aware = cap >= 24 && FENCE_ANY.as_ref().is_some_and(|r| r.is_match(raw));
    let wide = widest(raw);
    let res = reserve(&wide);
    let usable = if aware {
        if res < cap {
            res
        } else {
            reserve(&default_fence())
        }
    } else {
        0
    };
    let mut rest = raw;
    let mut open = None;
    let mut start = true;
    let mut out = Vec::new();
    while !rest.is_empty() && out.len() < max {
        let prefix = if out.is_empty() {
            options.first_chunk_prefix.as_str()
        } else {
            ""
        };
        let target = cap.saturating_sub(utf16_len(prefix));
        if target == 0 {
            out.push(prefix.get(..floor_cut(prefix, cap)).unwrap_or("").into());
            break;
        }
        let render_piece = |s: &str| {
            render(
                s,
                open.clone(),
                start,
                aware,
                usable,
                res < cap,
                options.format_mrkdwn,
            )
        };
        let (all, _) = render_piece(rest);
        if utf16_len(&all) <= target {
            out.push(format!("{prefix}{all}"));
            break;
        }
        let final_chunk = out.len() == max - 1;
        let suffix = if final_chunk {
            if target >= utf16_len("\n\n… (truncated)") + 4 {
                "\n\n… (truncated)"
            } else {
                "…"
            }
        } else {
            ""
        };
        let budget = target.saturating_sub(utf16_len(suffix));
        let mut lo = 0;
        let mut hi = utf16_len(rest).min(budget);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let cut = byte_cut(rest, mid);
            let part = rest.get(..cut).unwrap_or("");
            if utf16_len(&render_piece(part).0) <= budget {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let max_cut = if lo == 0 { 0 } else { byte_cut(rest, lo) };
        if max_cut == 0 {
            if final_chunk {
                out.push(format!("{prefix}{suffix}"));
                break;
            }
            let cut = byte_cut(rest, 1);
            let piece = rest.get(..cut).unwrap_or("");
            let (formatted, after) = render_piece(piece);
            let clipped = formatted.get(..floor_cut(&formatted, target)).unwrap_or("");
            out.push(format!("{prefix}{clipped}"));
            open = after;
            start = piece.ends_with('\n');
            rest = rest.get(cut..).unwrap_or("");
            continue;
        }
        let mut cut = boundary(rest, lo).min(max_cut);
        let mut piece = rest.get(..cut).unwrap_or("");
        let (mut formatted, mut after) = render_piece(piece);
        if utf16_len(&formatted) > budget {
            cut = max_cut;
            piece = rest.get(..cut).unwrap_or("");
            (formatted, after) = render_piece(piece);
        }
        if final_chunk {
            out.push(format!(
                "{prefix}{}{suffix}",
                formatted.trim_end_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            ));
            break;
        }
        out.push(format!("{prefix}{formatted}"));
        open = after;
        start = piece.ends_with('\n');
        rest = rest.get(cut..).unwrap_or("");
    }
    if out.is_empty() {
        vec![String::new()]
    } else {
        out
    }
}
#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
