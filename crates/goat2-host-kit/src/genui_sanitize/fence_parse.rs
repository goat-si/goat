//! Linear-time CommonMark fenced code block opener, closer, container, info-string, and HTML
//! `<code>` tag parsers.

use super::BLOCKED_GENUI_NOTICE_PREFIX;

pub(super) enum OpenerKind {
    None,
    TopLevelGenUi {
        marker: u8,
        fence_len: usize,
        obfuscated: bool,
    },
    ContainerGenUi {
        prefix: String,
        marker: u8,
        fence_len: usize,
        bq_depth: usize,
        min_indent: usize,
        body_prefix: String,
    },
}

/// O(1)-memory streaming matcher for a CommonMark §4.5 closing fence line
/// (`0..=3` ASCII spaces, `>= min_len` copies of `marker`, optional trailing ASCII spaces/tabs).
#[derive(Debug, Clone, Default)]
pub(super) struct ClosingFenceTracker {
    leading_spaces: u8,
    marker_count: usize,
    in_trailing_ws: bool,
    invalid: bool,
}

impl ClosingFenceTracker {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn feed(&mut self, seg: &str, marker: u8) {
        if self.invalid {
            return;
        }
        for &b in seg.as_bytes() {
            if self.marker_count == 0 {
                if b == b' ' && self.leading_spaces < 3 {
                    self.leading_spaces += 1;
                } else if b == marker {
                    self.marker_count = 1;
                } else {
                    self.invalid = true;
                    return;
                }
            } else if !self.in_trailing_ws {
                if b == marker {
                    self.marker_count = self.marker_count.saturating_add(1);
                } else if b == b' ' || b == b'\t' {
                    self.in_trailing_ws = true;
                } else {
                    self.invalid = true;
                    return;
                }
            } else if b != b' ' && b != b'\t' {
                self.invalid = true;
                return;
            }
        }
    }

    pub(super) fn matches(&self, min_len: usize) -> bool {
        !self.invalid && self.marker_count >= min_len
    }
}

pub(super) fn repeat_fence(marker: u8, fence_len: usize) -> String {
    let ch = if marker == b'~' { '~' } else { '`' };
    std::iter::repeat_n(ch, fence_len.clamp(3, 16)).collect()
}

pub(super) fn blocked_fence_block(
    marker: u8,
    fence_len: usize,
    code: &str,
    trailing_eol: &str,
) -> String {
    let fence = repeat_fence(marker, fence_len);
    format!("{fence}text\n{BLOCKED_GENUI_NOTICE_PREFIX}{code}]\n{fence}{trailing_eol}")
}

pub(super) fn strip_single_trailing_eol(s: &str) -> &str {
    if let Some(stripped) = s.strip_suffix("\r\n") {
        stripped
    } else if let Some(stripped) = s.strip_suffix('\n') {
        stripped
    } else if let Some(stripped) = s.strip_suffix('\r') {
        stripped
    } else {
        s
    }
}

fn is_ascii_punctuation(b: u8) -> bool {
    matches!(b, b'!'..=b'/' | b':'..=b'@' | b'['..=b'`' | b'{'..=b'~')
}

/// Decodes CommonMark §2.5 named HTML5 entities relevant to whitespace/ASCII splitting;
/// unrecognized `&Name;` entities return `None` (handled fail-closed by callers).
fn decode_named_entity(name: &str) -> Option<char> {
    match name {
        "Tab" => Some('\t'),
        "NewLine" => Some('\n'),
        "nbsp" | "NonBreakingSpace" | "ensp" | "emsp" | "thinsp" | "ThinSpace" | "MediumSpace"
        | "ThickSpace" | "VeryThinSpace" => Some(' '),
        "hyphen" | "dash" => Some('-'),
        "sol" => Some('/'),
        "colon" => Some(':'),
        "period" => Some('.'),
        "lowbar" | "UnderBar" => Some('_'),
        "amp" | "AMP" => Some('&'),
        "lt" | "LT" => Some('<'),
        "gt" | "GT" => Some('>'),
        "quot" | "QUOT" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

fn parse_numeric_entity(bytes: &[u8], start: usize) -> Option<(char, usize)> {
    let mut i = start + 2;
    if i >= bytes.len() {
        return None;
    }
    let (radix, max_digits) = if matches!(bytes[i], b'x' | b'X') {
        i += 1;
        (16u32, 6usize)
    } else {
        (10u32, 7usize)
    };
    let digit_start = i;
    while i < bytes.len() && (i - digit_start) < max_digits {
        let valid = if radix == 16 {
            bytes[i].is_ascii_hexdigit()
        } else {
            bytes[i].is_ascii_digit()
        };
        if !valid {
            break;
        }
        i += 1;
    }
    if i == digit_start || i >= bytes.len() || bytes[i] != b';' {
        return None;
    }
    let digits = std::str::from_utf8(&bytes[digit_start..i]).ok()?;
    let cp = u32::from_str_radix(digits, radix).ok()?;
    let ch = if cp == 0 {
        '\u{FFFD}'
    } else {
        char::from_u32(cp).unwrap_or('\u{FFFD}')
    };
    Some((ch, i + 1))
}

fn parse_named_entity(bytes: &[u8], start: usize) -> Option<(Option<char>, usize)> {
    let mut i = start + 1;
    if i >= bytes.len() || !bytes[i].is_ascii_alphabetic() {
        return None;
    }
    let name_start = i;
    while i < bytes.len() && (i - name_start) < 32 && bytes[i].is_ascii_alphanumeric() {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b';' {
        return None;
    }
    let name = std::str::from_utf8(&bytes[name_start..i]).ok()?;
    Some((decode_named_entity(name), i + 1))
}

/// Decodes CommonMark §2.4 backslash escapes and §2.5 numeric & named HTML character references
/// in a fence info string, then extracts the first whitespace-delimited language token.
///
/// Returns `Some(obfuscated)` if the fence targets `genui` or `interactive-card` (either before or
/// after decoding); `obfuscated` is `true` if any escape or entity occurred before the end of the
/// language token (so obfuscated fences like ```` ```genui&#32;x ````, ```` ```genui&Tab;x ````,
/// ```` ```&#103;enui ````, or ```` ```interactive\-card ```` always fail closed).
fn check_genui_info_string(raw_info: &str) -> Option<bool> {
    let raw_trimmed = raw_info.trim_start_matches([' ', '\t']);
    let raw_tok_end = raw_trimmed
        .find(char::is_whitespace)
        .unwrap_or(raw_trimmed.len());
    let raw_tok = &raw_trimmed[..raw_tok_end];
    if is_genui_lang(&raw_tok.to_ascii_lowercase()) {
        return Some(false);
    }

    let bytes = raw_info.as_bytes();
    let mut i = 0usize;
    let mut token = String::new();
    let mut obfuscated = false;

    while i < bytes.len() {
        let (decoded_char, next_i, was_escaped) =
            if bytes[i] == b'\\' && i + 1 < bytes.len() && is_ascii_punctuation(bytes[i + 1]) {
                (bytes[i + 1] as char, i + 2, true)
            } else if bytes[i] == b'&' && i + 2 < bytes.len() && bytes[i + 1] == b'#' {
                if let Some((ch, next)) = parse_numeric_entity(bytes, i) {
                    (ch, next, true)
                } else {
                    ('&', i + 1, false)
                }
            } else if bytes[i] == b'&' {
                if let Some((opt_ch, next)) = parse_named_entity(bytes, i) {
                    // Fail-closed: unknown named entity acts as a conservative token boundary.
                    (opt_ch.unwrap_or(' '), next, true)
                } else {
                    ('&', i + 1, false)
                }
            } else if let Some(ch) = raw_info[i..].chars().next() {
                (ch, i + ch.len_utf8(), false)
            } else {
                break;
            };
        i = next_i;
        if decoded_char.is_whitespace() {
            if !token.is_empty() {
                obfuscated |= was_escaped;
                break;
            }
            obfuscated |= was_escaped;
            continue;
        }
        obfuscated |= was_escaped;
        token.push(decoded_char.to_ascii_lowercase());
    }

    if is_genui_lang(&token) {
        Some(obfuscated)
    } else {
        None
    }
}

fn is_genui_lang(decoded_lower: &str) -> bool {
    matches!(decoded_lower, "genui" | "interactive-card")
}

/// Decodes HTML5 numeric character references inside raw HTML attributes (unlimited leading zeros
/// and optional trailing `;`, matching HTML5 / `parse5` behavior).
fn parse_html5_numeric_entity(bytes: &[u8], start: usize) -> Option<(char, usize)> {
    let mut i = start + 2;
    if i >= bytes.len() {
        return None;
    }
    let radix = if matches!(bytes[i], b'x' | b'X') {
        i += 1;
        16u32
    } else {
        10u32
    };
    let digit_start = i;
    let mut val: u32 = 0;
    let mut overflow = false;
    while i < bytes.len() {
        let d = match (radix, bytes[i]) {
            (10, b'0'..=b'9') => u32::from(bytes[i] - b'0'),
            (16, b'0'..=b'9') => u32::from(bytes[i] - b'0'),
            (16, b'a'..=b'f') => u32::from(bytes[i] - b'a') + 10,
            (16, b'A'..=b'F') => u32::from(bytes[i] - b'A') + 10,
            _ => break,
        };
        if let Some(next) = val.checked_mul(radix).and_then(|v| v.checked_add(d)) {
            val = next;
        } else {
            overflow = true;
        }
        i += 1;
    }
    if i == digit_start {
        return None;
    }
    if i < bytes.len() && bytes[i] == b';' {
        i += 1;
    }
    let ch = if overflow || val == 0 {
        '\u{FFFD}'
    } else {
        char::from_u32(val).unwrap_or('\u{FFFD}')
    };
    Some((ch, i))
}

/// Returns `true` if `tag` (an HTML `<code ...>` opening tag) carries a `language-genui`,
/// `language-interactive-card`, or entity-obfuscated `class`/`language-*` attribute that could
/// reach `ChatMarkdown`'s GenUI renderer.
pub(super) fn html_code_tag_targets_genui(tag: &str) -> bool {
    let mut decoded = String::with_capacity(tag.len());
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    let mut had_entity = false;
    while i < bytes.len() {
        if bytes[i] == b'&' && i + 2 < bytes.len() && bytes[i + 1] == b'#' {
            if let Some((ch, next)) = parse_html5_numeric_entity(bytes, i) {
                decoded.push(ch.to_ascii_lowercase());
                had_entity = true;
                i = next;
                continue;
            }
        } else if bytes[i] == b'&'
            && let Some((opt_ch, next)) = parse_named_entity(bytes, i)
        {
            decoded.push(opt_ch.unwrap_or(' ').to_ascii_lowercase());
            had_entity = true;
            i = next;
            continue;
        }
        if let Some(ch) = tag[i..].chars().next() {
            decoded.push(ch.to_ascii_lowercase());
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    if decoded.contains("language-genui") || decoded.contains("language-interactive-card") {
        return true;
    }
    had_entity && (decoded.contains("language-") || decoded.contains("class"))
}

/// ASCII case-insensitive substring check without allocating.
pub(super) fn contains_ascii_ci(haystack: &str, needle_lower: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() {
        return true;
    }
    if h.len() < n.len() {
        return false;
    }
    h.windows(n.len())
        .any(|w| w.iter().zip(n).all(|(&a, &b)| a.to_ascii_lowercase() == b))
}

fn parse_fence_run(bytes: &[u8], pos: usize) -> Option<(u8, usize)> {
    let marker = *bytes.get(pos)?;
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let mut end = pos;
    while end < bytes.len() && bytes[end] == marker {
        end += 1;
    }
    let len = end - pos;
    (len >= 3).then_some((marker, len))
}

pub(super) fn classify_opener_line(
    line: &str,
    oversized_container_seen: bool,
    oversized_bq_depth: usize,
    oversized_min_indent: usize,
) -> OpenerKind {
    let bytes = line.as_bytes();
    if !oversized_container_seen {
        let mut spaces = 0usize;
        while spaces < bytes.len() && spaces < 4 && bytes[spaces] == b' ' {
            spaces += 1;
        }
        if spaces <= 3
            && let Some((marker, fence_len)) = parse_fence_run(bytes, spaces)
        {
            let raw_info = &line[spaces + fence_len..];
            if marker == b'`' && raw_info.contains('`') {
                return OpenerKind::None;
            }
            if let Some(obfuscated) = check_genui_info_string(raw_info) {
                return OpenerKind::TopLevelGenUi {
                    marker,
                    fence_len,
                    obfuscated,
                };
            }
            return OpenerKind::None;
        }
    }

    let Some(parsed) = strip_container_prefix_for_opener(line, oversized_container_seen) else {
        return OpenerKind::None;
    };
    let Some((marker, fence_len)) = parse_fence_run(bytes, parsed.fence_pos) else {
        return OpenerKind::None;
    };
    let raw_info = &line[parsed.fence_pos + fence_len..];
    if marker == b'`' && raw_info.contains('`') {
        return OpenerKind::None;
    }
    if check_genui_info_string(raw_info).is_some() {
        let total_bq = oversized_bq_depth.saturating_add(parsed.bq_depth);
        let total_indent = if total_bq == 0 {
            oversized_min_indent.saturating_add(parsed.min_indent)
        } else {
            0
        };
        return OpenerKind::ContainerGenUi {
            prefix: line[..parsed.fence_pos].to_owned(),
            marker,
            fence_len,
            bq_depth: total_bq,
            min_indent: total_indent,
            body_prefix: parsed.body_prefix,
        };
    }
    OpenerKind::None
}

/// Classifies an oversized opener line (`> MAX_LINE_BUFFER_BYTES` without EOL) fail-closed.
/// Returns `Some((OpenerKind, still_in_marker_run))` if the line has a fence run (`>= 3`
/// backticks/tildes) whose info string either targets GenUI OR has not yet ruled out GenUI.
pub(super) fn classify_oversized_opener_prefix(
    line: &str,
    oversized_container_seen: bool,
    oversized_bq_depth: usize,
    oversized_min_indent: usize,
) -> Option<(OpenerKind, bool)> {
    let bytes = line.as_bytes();
    let (prefix_end, is_container, bq_depth, min_indent, body_prefix) = if !oversized_container_seen
    {
        let mut spaces = 0usize;
        while spaces < bytes.len() && spaces < 4 && bytes[spaces] == b' ' {
            spaces += 1;
        }
        if spaces <= 3 && parse_fence_run(bytes, spaces).is_some() {
            (spaces, false, 0, 0, String::new())
        } else if let Some(p) = strip_container_prefix_for_opener(line, false) {
            if parse_fence_run(bytes, p.fence_pos).is_some() {
                (p.fence_pos, true, p.bq_depth, p.min_indent, p.body_prefix)
            } else {
                return None;
            }
        } else {
            return None;
        }
    } else if let Some(p) = strip_container_prefix_for_opener(line, true) {
        if parse_fence_run(bytes, p.fence_pos).is_some() {
            let total_bq = oversized_bq_depth.saturating_add(p.bq_depth);
            let total_indent = if total_bq == 0 {
                oversized_min_indent.saturating_add(p.min_indent)
            } else {
                0
            };
            (p.fence_pos, true, total_bq, total_indent, p.body_prefix)
        } else {
            return None;
        }
    } else {
        return None;
    };

    let (marker, fence_len) = parse_fence_run(bytes, prefix_end)?;
    let raw_info = &line[prefix_end + fence_len..];
    if marker == b'`' && raw_info.contains('`') {
        return None;
    }
    let still_in_marker_run = raw_info.is_empty();
    let trimmed = raw_info.trim_start_matches([' ', '\t']);
    let has_complete_first_token = !trimmed.is_empty() && trimmed.contains(char::is_whitespace);
    if has_complete_first_token && check_genui_info_string(raw_info).is_none() {
        return None;
    }
    let kind = if is_container {
        OpenerKind::ContainerGenUi {
            prefix: line[..prefix_end].to_owned(),
            marker,
            fence_len,
            bq_depth,
            min_indent,
            body_prefix,
        }
    } else {
        OpenerKind::TopLevelGenUi {
            marker,
            fence_len,
            obfuscated: true,
        }
    };
    Some((kind, still_in_marker_run))
}

/// Counts container metadata on a pure prefix chunk flushed before any fence marker arrives.
pub(super) fn count_prefix_container_meta(prefix: &str) -> (usize, usize) {
    let mut bq_depth = 0usize;
    let mut indent = 0usize;
    for &b in prefix.as_bytes() {
        match b {
            b'>' => {
                bq_depth = bq_depth.saturating_add(1);
                indent = 0;
            }
            b'\t' => indent = indent.saturating_add(4),
            _ => indent = indent.saturating_add(1),
        }
    }
    (bq_depth, indent)
}

struct ContainerPrefix {
    fence_pos: usize,
    bq_depth: usize,
    min_indent: usize,
    body_prefix: String,
}

fn strip_container_prefix_for_opener(
    line: &str,
    already_container: bool,
) -> Option<ContainerPrefix> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut bq_depth = 0usize;
    let mut saw_container = already_container;
    let mut body_prefix = String::new();
    let mut indent_since_last_bq = 0usize;

    loop {
        let start = i;
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            let width = if bytes[i] == b'\t' { 4 } else { 1 };
            indent_since_last_bq += width;
            body_prefix.push(bytes[i] as char);
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'>' {
            saw_container = true;
            bq_depth += 1;
            body_prefix.push('>');
            i += 1;
            indent_since_last_bq = 0;
            if i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                body_prefix.push(bytes[i] as char);
                i += 1;
            }
            continue;
        }
        if matches!(bytes[i], b'-' | b'*' | b'+')
            && i + 1 < bytes.len()
            && (bytes[i + 1] == b' ' || bytes[i + 1] == b'\t')
        {
            saw_container = true;
            let width = if bytes[i + 1] == b'\t' { 5 } else { 2 };
            indent_since_last_bq += width;
            body_prefix.push_str("  ");
            i += 2;
            continue;
        }
        if bytes[i].is_ascii_digit() {
            let mut d = i;
            while d < bytes.len() && (d - i) < 9 && bytes[d].is_ascii_digit() {
                d += 1;
            }
            if d > i
                && d + 1 < bytes.len()
                && matches!(bytes[d], b'.' | b')')
                && (bytes[d + 1] == b' ' || bytes[d + 1] == b'\t')
            {
                saw_container = true;
                let marker_len = (d + 2) - i;
                indent_since_last_bq += marker_len;
                for _ in 0..marker_len {
                    body_prefix.push(' ');
                }
                i = d + 2;
                continue;
            }
        }
        if i == start {
            break;
        }
    }

    if !saw_container && indent_since_last_bq < 4 && !line[..i].contains('\t') {
        return None;
    }
    Some(ContainerPrefix {
        fence_pos: i,
        bq_depth,
        min_indent: if bq_depth == 0 {
            indent_since_last_bq
        } else {
            0
        },
        body_prefix,
    })
}

pub(super) fn strip_container_continuation(
    line: &str,
    bq_depth: usize,
    min_indent: usize,
) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut matched_bq = 0usize;
    while matched_bq < bq_depth {
        let mut sp = 0usize;
        while i < bytes.len() && sp < 3 && bytes[i] == b' ' {
            i += 1;
            sp += 1;
        }
        if i >= bytes.len() || bytes[i] != b'>' {
            return None;
        }
        i += 1;
        matched_bq += 1;
        if i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
    }
    if min_indent > 0 {
        if bytes[i..].iter().all(|&b| b == b' ' || b == b'\t') {
            return Some(&line[i..]);
        }
        let mut cols = 0usize;
        while i < bytes.len() && cols < min_indent {
            match bytes[i] {
                b' ' => {
                    cols += 1;
                    i += 1;
                }
                b'\t' => {
                    cols += 4;
                    i += 1;
                }
                _ => return None,
            }
        }
    }
    Some(&line[i..])
}

/// CommonMark §4.5 closing fence: 0..=3 ASCII spaces, `>= min_len` of `marker`, optional spaces/tabs.
pub(super) fn is_top_level_closing_fence(line: &str, marker: u8, min_len: usize) -> bool {
    let mut tracker = ClosingFenceTracker::new();
    tracker.feed(line, marker);
    tracker.matches(min_len)
}

/// True while `buf` (without line endings) could still grow into any top-level or container fence opener.
pub(super) fn could_be_fence_opener_prefix(buf: &str) -> bool {
    let bytes = buf.as_bytes();
    let mut i = 0usize;
    loop {
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i >= bytes.len() {
            return true;
        }
        if bytes[i] == b'>' {
            i += 1;
            continue;
        }
        if matches!(bytes[i], b'-' | b'*' | b'+') {
            if i + 1 == bytes.len() {
                return true;
            }
            if bytes[i + 1] == b' ' || bytes[i + 1] == b'\t' {
                i += 2;
                continue;
            }
            return false;
        }
        if bytes[i].is_ascii_digit() {
            let mut d = i;
            while d < bytes.len() && (d - i) < 9 && bytes[d].is_ascii_digit() {
                d += 1;
            }
            if d == bytes.len() {
                return true;
            }
            if matches!(bytes[d], b'.' | b')') {
                if d + 1 == bytes.len() {
                    return true;
                }
                if bytes[d + 1] == b' ' || bytes[d + 1] == b'\t' {
                    i = d + 2;
                    continue;
                }
            }
            return false;
        }
        break;
    }
    if i >= bytes.len() {
        return true;
    }
    let marker = bytes[i];
    if marker != b'`' && marker != b'~' {
        return false;
    }
    let start = i;
    while i < bytes.len() && bytes[i] == marker {
        i += 1;
    }
    if i == bytes.len() {
        return true;
    }
    if i - start < 3 {
        return false;
    }
    if marker == b'`' && bytes[i..].contains(&b'`') {
        return false;
    }
    true
}
