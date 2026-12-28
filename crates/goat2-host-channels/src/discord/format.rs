//! Discord message formatting, CJK-safe Markdown table conversion, mention neutralization,
//! reaction emoji constants, and Unicode code-point (2,000-char) fence-aware chunking.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app_links::app_links_to_titles;

/// Discord's maximum message length in Unicode scalar values (code points).
pub const DISCORD_MAX_MESSAGE_CHARS: usize = 2_000;

/// Reaction emoji added when GOAT acknowledges/starts processing a Discord message.
pub const REACTION_THINKING: &str = "👀";
/// Reaction emoji added when GOAT finishes a turn cleanly.
pub const REACTION_DONE: &str = "✅";
/// Reaction emoji added when a turn fails with an error.
pub const REACTION_ERROR: &str = "❌";
/// Reaction emoji added when a turn is cancelled/stopped.
pub const REACTION_STOPPED: &str = "⏹️";

static FENCE_LINE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^ {0,3}(`{3,}|~{3,})[ \t]*([^\n`]*)$").ok());
static ROLE_MENTION_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"<@&(\d+)>").ok());
static EVERYONE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)@(everyone|here)\b").ok());

/// Typed Discord `allowed_mentions` payload defaulting to zero parsed mentions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordAllowedMentions {
    pub parse: Vec<String>,
}

/// Returns `{ "parse": [] }` so Discord never pings `@everyone`, `@here`, roles, or users unless
/// explicitly opted in.
pub fn allowed_mentions_none() -> Value {
    json!({ "parse": [] })
}

/// Percent-encodes a Unicode emoji (or custom `name:id` emoji) for Discord's reaction endpoint.
pub fn encode_reaction_emoji(emoji: &str) -> String {
    let mut out = String::with_capacity(emoji.len() * 3);
    for byte in emoji.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~' | b':') {
            out.push(*byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

/// Neutralizes `@everyone`, `@here`, and raw `<@&role>` mentions by inserting a zero-width space
/// so Discord never triggers mass/role pings even if a message is copied or re-posted.
pub fn sanitize_discord_mentions(text: &str) -> String {
    let step1 = match EVERYONE_RE.as_ref() {
        Some(re) => re.replace_all(text, "@\u{200B}$1"),
        None => std::borrow::Cow::Borrowed(text),
    };
    match ROLE_MENTION_RE.as_ref() {
        Some(re) => re.replace_all(&step1, "<@\u{200B}&$1>").into_owned(),
        None => step1.into_owned(),
    }
}

/// Converts GitHub-Flavored Markdown tables into CJK-safe bullet lists while preserving fenced
/// code blocks verbatim. Never emits ASCII monospace tables.
///
/// - First cell in each data row is **bolded**.
/// - Tables with 2 columns render as `- **Cell 1**: Cell 2`.
/// - Tables with 3+ columns include column headers: `- **Cell 1** — Col2: Val2, Col3: Val3`.
pub fn convert_markdown_tables_to_bullets(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut open_fence: Option<Fence> = None;
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        if let Some(next) = step_fence(line, open_fence.as_ref()) {
            open_fence = next;
            out.push(line.to_owned());
            i += 1;
            continue;
        }
        if open_fence.is_some() {
            out.push(line.to_owned());
            i += 1;
            continue;
        }

        if i + 1 < lines.len()
            && let Some(headers) = parse_table_row(line)
            && is_table_separator_row(lines[i + 1], headers.len())
        {
            let mut row_idx = i + 2;
            let mut body_rows: Vec<Vec<String>> = Vec::new();
            while row_idx < lines.len() {
                let candidate = lines[row_idx];
                if step_fence(candidate, None).is_some() {
                    break;
                }
                let Some(cells) = parse_table_row(candidate) else {
                    break;
                };
                if is_table_separator_row(candidate, headers.len()) {
                    break;
                }
                body_rows.push(cells);
                row_idx += 1;
            }

            if body_rows.is_empty() {
                // Header + separator with no body rows: render headers as a compact bullet.
                let joined = headers
                    .iter()
                    .filter(|h| !h.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" · ");
                if !joined.is_empty() {
                    out.push(format!("- {joined}"));
                }
            } else {
                for row in body_rows {
                    out.push(format_table_row_as_bullet(&headers, &row));
                }
            }
            i = row_idx;
            continue;
        }

        out.push(line.to_owned());
        i += 1;
    }

    out.join("\n")
}

fn format_table_row_as_bullet(headers: &[String], cells: &[String]) -> String {
    let first_raw = cells.first().map(String::as_str).unwrap_or("").trim();
    let first = if first_raw.is_empty() {
        String::new()
    } else if first_raw.starts_with("**") && first_raw.ends_with("**") && first_raw.len() > 4 {
        first_raw.to_owned()
    } else {
        format!("**{first_raw}**")
    };

    let col_count = headers.len().max(cells.len());
    if col_count <= 1 {
        return format!("- {first}");
    }
    if col_count == 2 {
        let second = cells.get(1).map(String::as_str).unwrap_or("").trim();
        return match (first.is_empty(), second.is_empty()) {
            (false, false) => format!("- {first}: {second}"),
            (false, true) => format!("- {first}"),
            (true, false) => format!("- {second}"),
            (true, true) => "-".to_owned(),
        };
    }

    let mut pairs = Vec::new();
    for idx in 1..col_count {
        let val = cells.get(idx).map(String::as_str).unwrap_or("").trim();
        if val.is_empty() {
            continue;
        }
        let header = headers.get(idx).map(String::as_str).unwrap_or("").trim();
        if header.is_empty() {
            pairs.push(val.to_owned());
        } else {
            pairs.push(format!("{header}: {val}"));
        }
    }

    match (first.is_empty(), pairs.is_empty()) {
        (false, false) => format!("- {first} — {}", pairs.join(", ")),
        (false, true) => format!("- {first}"),
        (true, false) => format!("- {}", pairs.join(", ")),
        (true, true) => "-".to_owned(),
    }
}

fn parse_table_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if trimmed.is_empty() || !trimmed.contains('|') {
        return None;
    }
    let stripped = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let stripped = if stripped.ends_with('|') && !stripped.ends_with(r"\|") {
        &stripped[..stripped.len() - 1]
    } else {
        stripped
    };

    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = stripped.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            current.push('|');
            let _ = chars.next();
        } else if ch == '|' {
            cells.push(current.trim().to_owned());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_owned());

    if cells.len() < 2 {
        return None;
    }
    Some(cells)
}

fn is_table_separator_row(line: &str, expected_cols: usize) -> bool {
    let Some(cells) = parse_table_row(line) else {
        return false;
    };
    if cells.len() != expected_cols {
        return false;
    }
    cells.iter().all(|cell| {
        let c = cell.trim();
        let inner = c.trim_start_matches(':').trim_end_matches(':');
        !inner.is_empty() && inner.bytes().all(|b| b == b'-')
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Fence {
    marker: String,
    lang: String,
}

impl Fence {
    fn open_prefix(&self) -> String {
        format!("{}{}\n", self.marker, self.lang)
    }

    fn close_suffix(&self) -> String {
        format!("\n{}", self.marker)
    }

    fn overhead_chars(&self) -> usize {
        self.open_prefix().chars().count() + self.close_suffix().chars().count()
    }
}

fn step_fence(line: &str, current: Option<&Fence>) -> Option<Option<Fence>> {
    let caps = FENCE_LINE_RE.as_ref()?.captures(line)?;
    let marker = caps.get(1)?.as_str();
    let info = caps.get(2).map_or("", |m| m.as_str()).trim();
    match current {
        Some(open) => {
            let same_char = marker.chars().next() == open.marker.chars().next();
            if same_char && marker.len() >= open.marker.len() && info.is_empty() {
                Some(None)
            } else {
                None
            }
        }
        None => {
            let lang: String = info
                .split_whitespace()
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '+' | '#' | '.' | '-'))
                .take(24)
                .collect();
            Some(Some(Fence {
                marker: marker.to_owned(),
                lang,
            }))
        }
    }
}

fn scan_fences(text: &str, initial: Option<Fence>, at_line_start: bool) -> Option<Fence> {
    let mut open = initial;
    for (idx, line) in text.split('\n').enumerate() {
        if idx == 0 && !at_line_start {
            continue;
        }
        if let Some(next) = step_fence(line, open.as_ref()) {
            open = next;
        }
    }
    open
}

fn widest_fence_overhead(text: &str) -> usize {
    let mut open: Option<Fence> = None;
    let mut widest = 0usize;
    for line in text.split('\n') {
        if let Some(next) = step_fence(line, open.as_ref()) {
            if let Some(ref f) = next {
                widest = widest.max(f.overhead_chars());
            }
            open = next;
        }
    }
    widest
}

fn byte_index_for_chars(s: &str, max_chars: usize) -> usize {
    if max_chars == 0 {
        return 0;
    }
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => idx,
        None => s.len(),
    }
}

fn choose_split_boundary(s: &str, max_chars: usize) -> usize {
    let cut = byte_index_for_chars(s, max_chars);
    if cut >= s.len() {
        return s.len();
    }
    let prefix = &s[..cut];
    let min_preferred = max_chars * 4 / 10;

    if let Some(idx) = prefix.rfind("\n\n")
        && prefix[..idx].chars().count() >= min_preferred
    {
        return idx + 2;
    }
    if let Some(idx) = prefix.rfind('\n')
        && idx > 0
    {
        return idx + 1;
    }
    if let Some(idx) = prefix.rfind(' ')
        && prefix[..idx].chars().count() >= min_preferred
    {
        return idx + 1;
    }
    cut
}

/// Splits `text` into Discord-safe chunks of at most `max_chars` Unicode code points
/// (`str::chars().count()`), closing open code fences at the end of chunk `N` and reopening
/// them with their original language tag at the start of chunk `N + 1`.
pub fn chunk_discord_message(text: &str, max_chars: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let cap = max_chars.max(1);
    if text.chars().count() <= cap {
        return vec![text.to_owned()];
    }

    let widest_overhead = widest_fence_overhead(text);
    let fence_aware = widest_overhead > 0 && cap > widest_overhead + 4;

    let mut chunks = Vec::new();
    let mut rest = text;
    let mut open_fence: Option<Fence> = None;
    let mut at_line_start = true;

    while !rest.is_empty() {
        let reopen_prefix = if fence_aware {
            open_fence
                .as_ref()
                .map(Fence::open_prefix)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let reopen_chars = reopen_prefix.chars().count();

        // Check whether the remainder fits directly without closing/reopening further.
        let rest_chars = rest.chars().count();
        if reopen_chars + rest_chars <= cap {
            let after = if fence_aware {
                scan_fences(
                    rest,
                    open_fence.clone(),
                    at_line_start || open_fence.is_some(),
                )
            } else {
                None
            };
            let mut final_chunk = format!("{reopen_prefix}{rest}");
            if let Some(ref f) = after
                && fence_aware
            {
                let suffix = if final_chunk.ends_with('\n') {
                    f.marker.clone()
                } else {
                    f.close_suffix()
                };
                if final_chunk.chars().count() + suffix.chars().count() <= cap {
                    final_chunk.push_str(&suffix);
                    chunks.push(final_chunk);
                    break;
                }
            } else {
                chunks.push(final_chunk);
                break;
            }
        }

        // Reserve worst-case closing fence chars so adding `\n``` ` never pushes past `cap`.
        let reserve_close = if fence_aware {
            open_fence
                .as_ref()
                .map_or(widest_overhead, |f| f.close_suffix().chars().count().max(4))
        } else {
            0
        };
        let content_budget = cap
            .saturating_sub(reopen_chars)
            .saturating_sub(reserve_close)
            .max(1);

        let mut cut = choose_split_boundary(rest, content_budget);
        if cut == 0 {
            cut = byte_index_for_chars(rest, 1);
        }
        let piece = &rest[..cut];
        let after = if fence_aware {
            scan_fences(
                piece,
                open_fence.clone(),
                at_line_start || open_fence.is_some(),
            )
        } else {
            None
        };

        let mut chunk = format!("{reopen_prefix}{piece}");
        let mut next_open = None;
        if let Some(ref f) = after
            && fence_aware
        {
            let suffix = if chunk.ends_with('\n') {
                f.marker.clone()
            } else {
                f.close_suffix()
            };
            if chunk.chars().count() + suffix.chars().count() <= cap {
                chunk.push_str(&suffix);
                next_open = Some(f.clone());
            }
        }

        // Hard safety invariant: never exceed `cap` code points.
        if chunk.chars().count() > cap {
            let trim_idx = byte_index_for_chars(&chunk, cap);
            chunk.truncate(trim_idx);
        }

        chunks.push(chunk);
        open_fence = next_open;
        at_line_start = piece.ends_with('\n');
        rest = &rest[cut..];
    }

    chunks
}

/// Full Discord outbound formatting pipeline: GOAT links to titles -> CJK-safe table-to-bullets -> mention neutralization
/// -> 2,000-codepoint fence-aware chunking.
pub fn format_and_chunk_discord_message(raw: &str, max_chars: usize) -> Vec<String> {
    let bullets = convert_markdown_tables_to_bullets(&app_links_to_titles(raw));
    let safe = sanitize_discord_mentions(&bullets);
    chunk_discord_message(&safe, max_chars)
}
