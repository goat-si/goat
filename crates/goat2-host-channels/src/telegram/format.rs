//! Telegram message formatting, fence-aware code-point chunking, CJK-safe table conversion,
//! Markdown → Telegram HTML transpilation, strict MarkdownV2 18-char escaping, forum topic
//! General-topic normalization, and `/start` / `link` command parsing.

use crate::app_links::app_links_to_titles;

/// Soft chunk limit in Unicode scalar values (`str::chars().count()`), leaving headroom below
/// Telegram's hard 4,096-character limit for HTML tags and reopened code fences.
pub const TELEGRAM_CHUNK_CODE_POINTS: usize = 3_900;

/// Telegram Bot API hard message text length limit.
pub const TELEGRAM_HARD_MESSAGE_LIMIT: usize = 4_096;

/// Telegram Bot API maximum length for `/start <payload>` deep-link parameters.
pub const TELEGRAM_START_PAYLOAD_MAX_LEN: usize = 64;

/// Telegram General forum topic ID, which Telegram rejects if passed explicitly as
/// `message_thread_id`.
pub const TELEGRAM_GENERAL_TOPIC_ID: i64 = 1;

/// All 18 special characters that must be escaped in Telegram MarkdownV2 text.
pub const MARKDOWN_V2_SPECIAL_CHARS: [char; 18] = [
    '_', '*', '[', ']', '(', ')', '~', '`', '>', '#', '+', '-', '=', '|', '{', '}', '.', '!',
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TelegramFormatError {
    #[error("invalid reply_to_message_id: {0}")]
    InvalidReplyToMessageId(String),
    #[error("invalid telegram chat_id: {0}")]
    InvalidChatId(String),
}

/// Normalizes a Telegram forum `message_thread_id`: omits General topic (`Some(1)`) and invalid
/// non-positive IDs (`<= 0`) because Telegram rejects `message_thread_id = 1` on General topics.
pub fn normalize_message_thread_id(message_thread_id: Option<i64>) -> Option<i64> {
    message_thread_id.filter(|&id| id > TELEGRAM_GENERAL_TOPIC_ID)
}

/// Builds a canonical conversation key binding `(chat_id, message_thread_id)` for forum topics
/// while normalizing General topic `1` to the root chat key.
pub fn build_conversation_key(chat_id: &str, message_thread_id: Option<i64>) -> String {
    let chat = chat_id.trim();
    match normalize_message_thread_id(message_thread_id) {
        Some(tid) => format!("{chat}:topic:{tid}"),
        None => chat.to_owned(),
    }
}

/// Validates an optional `reply_to_message_id` (must be strictly positive `> 0` when present).
pub fn validate_reply_to_message_id(
    reply_to_message_id: Option<i64>,
) -> Result<Option<i64>, TelegramFormatError> {
    match reply_to_message_id {
        None => Ok(None),
        Some(id) if id > 0 => Ok(Some(id)),
        Some(id) => Err(TelegramFormatError::InvalidReplyToMessageId(id.to_string())),
    }
}

/// Strictly parses a `reply_to_message_id` string as a positive base-10 integer (no leading `+`,
/// whitespace, or trailing characters).
pub fn parse_reply_to_message_id(raw: &str) -> Result<i64, TelegramFormatError> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TelegramFormatError::InvalidReplyToMessageId(raw.to_owned()));
    }
    let parsed = raw
        .parse::<i64>()
        .map_err(|_| TelegramFormatError::InvalidReplyToMessageId(raw.to_owned()))?;
    if parsed <= 0 {
        return Err(TelegramFormatError::InvalidReplyToMessageId(raw.to_owned()));
    }
    Ok(parsed)
}

/// Strictly parses a Telegram `chat_id` (non-zero signed 64-bit integer, negative for groups and
/// supergroups such as `-1001234567890`).
pub fn parse_chat_id(raw: &str) -> Result<i64, TelegramFormatError> {
    let trimmed = raw.trim();
    let digits = trimmed.strip_prefix('-').unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TelegramFormatError::InvalidChatId(raw.to_owned()));
    }
    let parsed = trimmed
        .parse::<i64>()
        .map_err(|_| TelegramFormatError::InvalidChatId(raw.to_owned()))?;
    if parsed == 0 {
        return Err(TelegramFormatError::InvalidChatId(raw.to_owned()));
    }
    Ok(parsed)
}

fn is_valid_payload_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= TELEGRAM_START_PAYLOAD_MAX_LEN
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Parses `/start <payload>` or `/start@BotUsername <payload>`, validating that `<payload>` is
/// `1..=64` ASCII characters in `[A-Za-z0-9_-]` with no extra trailing tokens.
pub fn parse_start_payload(text: &str) -> Option<&str> {
    let mut parts = text.split_whitespace();
    let cmd = parts.next()?;
    let cmd_base = match cmd.split_once('@') {
        Some((prefix, bot)) if !bot.is_empty() => prefix,
        Some(_) => return None,
        None => cmd,
    };
    if !cmd_base.eq_ignore_ascii_case("/start") {
        return None;
    }
    let payload = parts.next()?;
    if parts.next().is_some() || !is_valid_payload_token(payload) {
        return None;
    }
    Some(payload)
}

/// Parses `link <CODE>` or `/link <CODE>` (case-insensitive, single `[A-Za-z0-9_-]` token `<= 64`
/// chars).
pub fn parse_link_command(text: &str) -> Option<&str> {
    let mut parts = text.split_whitespace();
    let cmd = parts.next()?;
    let cmd_base = match cmd.split_once('@') {
        Some((prefix, bot)) if !bot.is_empty() && prefix.starts_with('/') => prefix,
        Some(_) => return None,
        None => cmd,
    };
    if !(cmd_base.eq_ignore_ascii_case("link") || cmd_base.eq_ignore_ascii_case("/link")) {
        return None;
    }
    let code = parts.next()?;
    if parts.next().is_some() || !is_valid_payload_token(code) {
        return None;
    }
    Some(code)
}

/// Parses `/new` or `/new@BotUsername` (case-insensitive), returning the optional trailing prompt
/// (`""` when bare `/new`). Rejects other commands like `/newbot` or `/newsletter`, and ignores
/// commands explicitly addressed to a different `@BotUsername` when `bot_username` is known.
pub fn parse_new_command<'a>(text: &'a str, bot_username: Option<&str>) -> Option<&'a str> {
    let trimmed = text.trim();
    let (cmd, rest) = match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim()),
        None => (trimmed, ""),
    };
    let cmd_base = match cmd.split_once('@') {
        Some((prefix, bot)) if !bot.is_empty() => {
            if let Some(expected) = bot_username.map(|u| u.trim().trim_start_matches('@'))
                && !expected.is_empty()
                && !bot.eq_ignore_ascii_case(expected)
            {
                return None;
            }
            prefix
        }
        Some(_) => return None,
        None => cmd,
    };
    if !cmd_base.eq_ignore_ascii_case("/new") {
        return None;
    }
    Some(rest)
}

/// Parses `/createbot` or `/createbot@BotUsername` with optional suggested name and optional
/// trailing suggested username (must start with an ASCII letter, end with `bot`, 5..=32 ASCII
/// `[A-Za-z0-9_]`).
pub fn parse_createbot_command(
    text: &str,
    bot_username: Option<&str>,
) -> Option<(Option<String>, Option<String>)> {
    let trimmed = text.trim();
    let (cmd, rest) = match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim()),
        None => (trimmed, ""),
    };
    let cmd_base = match cmd.split_once('@') {
        Some((prefix, bot)) if !bot.is_empty() => {
            if let Some(expected) = bot_username.map(|u| u.trim().trim_start_matches('@'))
                && !expected.is_empty()
                && !bot.eq_ignore_ascii_case(expected)
            {
                return None;
            }
            prefix
        }
        Some(_) => return None,
        None => cmd,
    };
    if !cmd_base.eq_ignore_ascii_case("/createbot") {
        return None;
    }
    if rest.is_empty() {
        return Some((None, None));
    }
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let last = tokens.last().copied().unwrap_or("");
    let last_clean = last.trim_start_matches('@');
    let is_bot_username = last_clean.len() >= 5
        && last_clean.len() <= 32
        && last_clean
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        && last_clean.to_ascii_lowercase().ends_with("bot")
        && last_clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if is_bot_username {
        let name_part = tokens[..tokens.len() - 1].join(" ");
        let suggested_name = (!name_part.is_empty()).then_some(name_part);
        Some((suggested_name, Some(last_clean.to_owned())))
    } else {
        Some((Some(rest.to_owned()), None))
    }
}

/// Escapes `<`, `>`, `&`, and `"` for Telegram HTML text and attribute values.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Escapes all 18 Telegram MarkdownV2 special characters (`_ * [ ] ( ) ~ \` > # + - = | { } . !`)
/// as well as literal backslashes `\` so arbitrary text renders safely under `parse_mode =
/// "MarkdownV2"`.
pub fn escape_markdown_v2(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if ch == '\\' || MARKDOWN_V2_SPECIAL_CHARS.contains(&ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Strips Telegram HTML tags and decodes standard HTML entities into plain text for HTTP `400
/// can't parse entities` fallback delivery.
pub fn strip_telegram_html_to_plain_text(html: &str) -> String {
    let mut no_tags = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }
    no_tags
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FenceState {
    marker_char: char,
    marker_len: usize,
    lang: String,
}

impl FenceState {
    fn marker(&self) -> String {
        std::iter::repeat_n(self.marker_char, self.marker_len).collect()
    }

    fn opening_line(&self, max_lang_chars: usize) -> String {
        if self.lang.is_empty() || max_lang_chars == 0 {
            self.marker()
        } else {
            let short_lang: String = self.lang.chars().take(max_lang_chars).collect();
            format!("{}{short_lang}", self.marker())
        }
    }
}

fn parse_fence_line(line: &str) -> Option<(char, usize, String)> {
    let trimmed = line.trim_start();
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = trimmed[count..].trim().to_owned();
    // Backtick info strings cannot contain backticks per CommonMark.
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, count, rest))
}

fn update_fence_state(state: &mut Option<FenceState>, line: &str) {
    let Some((ch, len, rest)) = parse_fence_line(line) else {
        return;
    };
    match state {
        None => {
            *state = Some(FenceState {
                marker_char: ch,
                marker_len: len,
                lang: rest,
            });
        }
        Some(open) => {
            if ch == open.marker_char && len >= open.marker_len && rest.is_empty() {
                *state = None;
            }
        }
    }
}

fn scan_fence_state(text: &str, initial: Option<FenceState>) -> Option<FenceState> {
    let mut state = initial;
    for line in text.split('\n') {
        update_fence_state(&mut state, line);
    }
    state
}

/// Splits `text` into chunks of at most [`TELEGRAM_CHUNK_CODE_POINTS`] (`3,900`) Unicode code
/// points (`str::chars().count()`), cleanly closing and reopening fenced code blocks
/// (```` ```lang ```` / `~~~lang`) across chunk boundaries.
pub fn chunk_telegram_text(text: &str) -> Vec<String> {
    chunk_telegram_text_with_limit(text, TELEGRAM_CHUNK_CODE_POINTS)
}

/// Splits Markdown `text` so every chunk's rendered [`markdown_to_telegram_html`] output stays
/// within [`TELEGRAM_HARD_MESSAGE_LIMIT`] (`4,096` Unicode scalar values), re-splitting any
/// entity-heavy chunk (e.g. `<`/`>`/`&` inside code blocks) safely.
pub fn chunk_telegram_html_safe(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut queue: std::collections::VecDeque<(String, usize)> = chunk_telegram_text(text)
        .into_iter()
        .map(|chunk| (chunk, TELEGRAM_CHUNK_CODE_POINTS))
        .collect();
    while let Some((chunk, budget)) = queue.pop_front() {
        let cur_len = chunk.chars().count();
        if markdown_to_telegram_html(&chunk).chars().count() <= TELEGRAM_HARD_MESSAGE_LIMIT
            || cur_len <= 64
        {
            out.push(chunk);
            continue;
        }
        let next_budget = cur_len
            .min(budget)
            .saturating_mul(3)
            .saturating_div(4)
            .min(cur_len.saturating_sub(1))
            .max(64);
        let parts = chunk_telegram_text_with_limit(&chunk, next_budget);
        if parts.len() <= 1 || parts.iter().any(|p| p.chars().count() >= cur_len) {
            out.push(chunk);
            continue;
        }
        for part in parts.into_iter().rev() {
            queue.push_front((part, next_budget));
        }
    }
    out
}

/// Splits `text` into fence-aware chunks each containing at most `max_code_points` Unicode scalar
/// values (`<= 4,096`). Empty text produces an empty `Vec`.
pub fn chunk_telegram_text_with_limit(text: &str, max_code_points: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let limit = max_code_points.clamp(16, TELEGRAM_HARD_MESSAGE_LIMIT);
    let mut chunks = Vec::new();
    let mut current = text.to_owned();

    while !current.is_empty() {
        if current.chars().count() <= limit {
            chunks.push(current);
            break;
        }

        // Reserve up to 8 code points for a closing fence (`\n``` `) in case the split lands inside
        // an open fenced code block.
        let safe_budget = limit.saturating_sub(8).max(8);
        let cut = find_best_cut(&current, safe_budget);
        let (head_raw, tail_raw) = current.split_at(cut);

        let open_after_head = scan_fence_state(head_raw, None);
        if let Some(fence) = open_after_head {
            let mut chunk = head_raw.to_owned();
            if !chunk.ends_with('\n') {
                chunk.push('\n');
            }
            chunk.push_str(&fence.marker());
            // Guarantee hard code-point ceiling even for long fence markers.
            if chunk.chars().count() <= limit {
                chunks.push(chunk);
            } else {
                let closing = format!("\n{}", fence.marker());
                let closing_cp = closing.chars().count();
                if closing_cp >= limit / 2 {
                    // Pathological oversized fence marker: fall back to a plain hard cut so the
                    // loop always makes strict forward progress.
                    let plain_cut = find_best_cut(&current, limit);
                    if plain_cut == 0 {
                        chunks.push(current);
                        break;
                    }
                    let (h2, t2) = current.split_at(plain_cut);
                    chunks.push(h2.to_owned());
                    current = t2.strip_prefix('\n').unwrap_or(t2).to_owned();
                    continue;
                }
                let tighter_budget = limit.saturating_sub(closing_cp).max(1);
                let tighter_cut = find_best_cut(&current, tighter_budget);
                let (h2, t2) = current.split_at(tighter_cut);
                let mut c2 = h2.to_owned();
                if !c2.ends_with('\n') {
                    c2.push('\n');
                }
                c2.push_str(&fence.marker());
                chunks.push(c2);
                let max_lang = (limit / 3).saturating_sub(fence.marker_len + 1);
                let next_prefix = format!("{}\n", fence.opening_line(max_lang));
                let t2_trimmed = t2.strip_prefix('\n').unwrap_or(t2);
                if t2_trimmed.is_empty() || tighter_cut == 0 {
                    break;
                }
                let next_current = format!("{next_prefix}{t2_trimmed}");
                if next_current.chars().count() >= current.chars().count() {
                    current = t2_trimmed.to_owned();
                } else {
                    current = next_current;
                }
                continue;
            }
            let tail_trimmed = tail_raw.strip_prefix('\n').unwrap_or(tail_raw);
            if tail_trimmed.is_empty() {
                break;
            }
            let max_lang = (limit / 3).saturating_sub(fence.marker_len + 1);
            let reopen = fence.opening_line(max_lang);
            // Avoid emitting an empty reopened block when the next line immediately closes it.
            let next_line = tail_trimmed.split('\n').next().unwrap_or("");
            if parse_fence_line(next_line).is_some_and(|(ch, len, rest)| {
                ch == fence.marker_char && len >= fence.marker_len && rest.is_empty()
            }) {
                let after_close = tail_trimmed
                    .split_once('\n')
                    .map(|(_, rest)| rest)
                    .unwrap_or("");
                current = after_close.to_owned();
            } else {
                current = format!("{reopen}\n{tail_trimmed}");
            }
        } else {
            let full_cut = find_best_cut(&current, limit);
            let (head, tail) = current.split_at(full_cut);
            // Re-check that extending from safe_budget to limit didn't open a fence!
            if scan_fence_state(head, None).is_none() {
                chunks.push(head.to_owned());
                current = tail.to_owned();
            } else {
                chunks.push(head_raw.to_owned());
                current = tail_raw.to_owned();
            }
        }
    }

    chunks
}

fn find_best_cut(text: &str, max_code_points: usize) -> usize {
    let mut window_end = 0usize;
    let mut last_newline = None;
    let mut last_space = None;

    for (count, (idx, ch)) in text.char_indices().enumerate() {
        if count >= max_code_points {
            break;
        }
        window_end = idx + ch.len_utf8();
        if ch == '\n' {
            last_newline = Some(window_end);
        } else if ch.is_whitespace() {
            last_space = Some(window_end);
        }
    }

    let half = window_end / 2;
    last_newline
        .filter(|&at| at > half)
        .or_else(|| last_space.filter(|&at| at > half))
        .unwrap_or(window_end)
}

/// Converts Markdown pipe tables outside fenced code blocks into CJK-safe bullet lists so wide
/// Korean/Japanese/Chinese characters never misalign in mobile proportional fonts.
pub fn convert_markdown_tables_to_bullets(input: &str) -> String {
    let lines: Vec<&str> = input.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fence: Option<FenceState> = None;
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        if fence.is_some() || parse_fence_line(line).is_some() {
            update_fence_state(&mut fence, line);
            out.push(line.to_owned());
            i += 1;
            continue;
        }

        if i + 1 < lines.len() && is_table_separator_line(lines[i + 1]) {
            let headers = split_table_cells(line);
            if !headers.is_empty() {
                i += 2;
                let mut had_rows = false;
                while i < lines.len() && is_table_row_line(lines[i]) {
                    let cells = split_table_cells(lines[i]);
                    if !cells.is_empty() {
                        had_rows = true;
                        out.push(format_table_row_as_bullet(&headers, &cells));
                    }
                    i += 1;
                }
                if !had_rows {
                    out.push(format!("- {}", headers.join(" · ")));
                }
                continue;
            }
        }

        out.push(line.to_owned());
        i += 1;
    }

    out.join("\n")
}

fn split_table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return Vec::new();
    }
    let stripped = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let stripped = stripped.strip_suffix('|').unwrap_or(stripped);
    stripped
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect()
}

fn is_table_separator_line(line: &str) -> bool {
    let cells = split_table_cells(line);
    if cells.is_empty() {
        return false;
    }
    cells.iter().all(|cell| {
        let core = cell
            .strip_prefix(':')
            .unwrap_or(cell)
            .strip_suffix(':')
            .unwrap_or(cell.strip_prefix(':').unwrap_or(cell));
        !core.is_empty() && core.chars().all(|c| c == '-')
    })
}

fn is_table_row_line(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && trimmed.contains('|') && parse_fence_line(trimmed).is_none()
}

fn format_table_row_as_bullet(headers: &[String], cells: &[String]) -> String {
    if headers.len() == 1 {
        return format!("- {}", cells.first().map(String::as_str).unwrap_or(""));
    }
    let mut parts = Vec::new();
    for (idx, cell) in cells.iter().enumerate() {
        if cell.is_empty() {
            continue;
        }
        if let Some(header) = headers.get(idx).filter(|h| !h.is_empty()) {
            parts.push(format!("**{header}:** {cell}"));
        } else {
            parts.push(cell.clone());
        }
    }
    format!("- {}", parts.join(" · "))
}

/// Transpiles Markdown into Telegram HTML (`<b>`, `<i>`, `<s>`, `<code>`,
/// `<pre><code class="language-...">`, `<a href="...">`, `<blockquote>`), converting tables into
/// CJK-safe bullets first and escaping `<`, `>`, `&`, `"` everywhere.
pub fn markdown_to_telegram_html(md: &str) -> String {
    let preprocessed = convert_markdown_tables_to_bullets(&app_links_to_titles(md));
    let lines: Vec<&str> = preprocessed.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        if let Some((ch, len, lang)) = parse_fence_line(lines[i]) {
            let mut code_lines = Vec::new();
            i += 1;
            while i < lines.len() {
                if parse_fence_line(lines[i])
                    .is_some_and(|(c2, l2, r2)| c2 == ch && l2 >= len && r2.is_empty())
                {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            let escaped_code = escape_html(&code_lines.join("\n"));
            let clean_lang: String = lang
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '-' | '+' | '.'))
                .collect();
            if clean_lang.is_empty() {
                out.push(format!("<pre><code>{escaped_code}</code></pre>"));
            } else {
                out.push(format!(
                    "<pre><code class=\"language-{clean_lang}\">{escaped_code}</code></pre>"
                ));
            }
            continue;
        }

        if lines[i].trim_start().starts_with('>') {
            let mut quote_lines = Vec::new();
            while i < lines.len() {
                let trimmed = lines[i].trim_start();
                if let Some(rest) = trimmed.strip_prefix('>') {
                    let body = rest.strip_prefix(' ').unwrap_or(rest);
                    quote_lines.push(inline_markdown_to_html(body));
                    i += 1;
                } else {
                    break;
                }
            }
            out.push(format!(
                "<blockquote>{}</blockquote>",
                quote_lines.join("\n")
            ));
            continue;
        }

        if let Some(heading) = strip_heading_prefix(lines[i]) {
            out.push(format!("<b>{}</b>", inline_markdown_to_html(heading)));
            i += 1;
            continue;
        }

        out.push(inline_markdown_to_html(lines[i]));
        i += 1;
    }

    out.join("\n")
}

fn strip_heading_prefix(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        trimmed[hashes..].strip_prefix(' ').map(str::trim)
    } else {
        None
    }
}

fn is_safe_telegram_href(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("tg://")
        || lower.starts_with("mailto:")
}

fn inline_markdown_to_html(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len() + 16);
    let mut i = 0;

    while i < bytes.len() {
        let rest = &line[i..];

        // Inline code: `...`
        if bytes[i] == b'`'
            && let Some(end_rel) = rest[1..].find('`')
            && end_rel > 0
        {
            let inner = &rest[1..1 + end_rel];
            out.push_str("<code>");
            out.push_str(&escape_html(inner));
            out.push_str("</code>");
            i += 2 + end_rel;
            continue;
        }

        // Link: [label](url)
        if bytes[i] == b'['
            && let Some(close_bracket) = rest[1..].find("](")
        {
            let after_open_paren = 1 + close_bracket + 2;
            if let Some(close_paren) = rest[after_open_paren..].find(')') {
                let label = &rest[1..1 + close_bracket];
                let url = &rest[after_open_paren..after_open_paren + close_paren];
                if !label.is_empty() && is_safe_telegram_href(url) {
                    out.push_str("<a href=\"");
                    out.push_str(&escape_html(url.trim()));
                    out.push_str("\">");
                    out.push_str(&inline_markdown_to_html(label));
                    out.push_str("</a>");
                    i += after_open_paren + close_paren + 1;
                    continue;
                }
            }
        }

        // Bold: **...** or __...__
        if (rest.starts_with("**") || rest.starts_with("__"))
            && let Some((inner, consumed)) = match_delimited(rest, &rest[..2])
        {
            out.push_str("<b>");
            out.push_str(&inline_markdown_to_html(inner));
            out.push_str("</b>");
            i += consumed;
            continue;
        }

        // Strikethrough: ~~...~~
        if rest.starts_with("~~")
            && let Some((inner, consumed)) = match_delimited(rest, "~~")
        {
            out.push_str("<s>");
            out.push_str(&inline_markdown_to_html(inner));
            out.push_str("</s>");
            i += consumed;
            continue;
        }

        // Italic: *...*
        if bytes[i] == b'*'
            && !rest.starts_with("**")
            && let Some((inner, consumed)) = match_single_delimited(rest, '*')
        {
            out.push_str("<i>");
            out.push_str(&inline_markdown_to_html(inner));
            out.push_str("</i>");
            i += consumed;
            continue;
        }

        // Italic: _..._ (avoid breaking snake_case identifiers)
        if bytes[i] == b'_'
            && !rest.starts_with("__")
            && !prev_is_word_char(line, i)
            && let Some((inner, consumed)) = match_single_delimited(rest, '_')
            && !next_is_word_char(line, i + consumed)
        {
            out.push_str("<i>");
            out.push_str(&inline_markdown_to_html(inner));
            out.push_str("</i>");
            i += consumed;
            continue;
        }

        let Some(ch) = rest.chars().next() else {
            break;
        };
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
        i += ch.len_utf8();
    }

    out
}

fn match_delimited<'a>(rest: &'a str, delim: &str) -> Option<(&'a str, usize)> {
    let body = rest.strip_prefix(delim)?;
    let end = body.find(delim)?;
    if end == 0 {
        return None;
    }
    let inner = &body[..end];
    if inner.starts_with(char::is_whitespace) || inner.ends_with(char::is_whitespace) {
        return None;
    }
    Some((inner, delim.len() * 2 + end))
}

fn match_single_delimited(rest: &str, delim: char) -> Option<(&str, usize)> {
    let body = rest.strip_prefix(delim)?;
    let mut idx = 0;
    for ch in body.chars() {
        if ch == delim {
            if idx == 0 {
                return None;
            }
            let inner = &body[..idx];
            if inner.starts_with(char::is_whitespace) || inner.ends_with(char::is_whitespace) {
                return None;
            }
            return Some((inner, delim.len_utf8() * 2 + idx));
        }
        idx += ch.len_utf8();
    }
    None
}

fn prev_is_word_char(s: &str, byte_idx: usize) -> bool {
    s[..byte_idx]
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric)
}

fn next_is_word_char(s: &str, byte_idx: usize) -> bool {
    s.get(byte_idx..)
        .and_then(|tail| tail.chars().next())
        .is_some_and(char::is_alphanumeric)
}
