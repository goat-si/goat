//! Hand scanners for the v1 regular expressions html.render needs (Rust's regex crate has no
//! backreferences or lookbehind). Each keeps v1's match semantics on byte offsets, which stay in
//! step with v1's UTF-16 offsets because every blanking keeps the length of what it blanks. All
//! scanners are linear in the page: a start either consumes what it scans or stops at the next
//! delimiter a later start begins after, and the end of a quoted tag run is looked up once (memo).
//!
//! v1: packages/shared/src/htmlRender.ts:423-486 (bootstrap placement) and
//! apps/server/src/htmlRender/HtmlRender.ts:51-53, 111-126, 216-316 @916b5ccc1b2.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

/// JavaScript's \s.
pub(crate) fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// Byte length of the JS whitespace character at i, 0 when there is none.
fn space_len(s: &str, i: usize) -> usize {
    s.get(i..)
        .and_then(|t| t.chars().next())
        .filter(|c| js_space(*c))
        .map_or(0, char::len_utf8)
}

/// Skip JS whitespace from i.
fn skip_spaces(s: &str, mut i: usize) -> usize {
    loop {
        let n = space_len(s, i);
        if n == 0 {
            return i;
        }
        i += n;
    }
}

fn starts_ci(b: &[u8], i: usize, pat: &[u8]) -> bool {
    b.get(i..i + pat.len())
        .is_some_and(|t| t.eq_ignore_ascii_case(pat))
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn find(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    b.get(from..)?
        .windows(pat.len())
        .position(|w| w == pat)
        .map(|p| p + from)
}

fn find_byte(b: &[u8], from: usize, x: u8) -> Option<usize> {
    b.get(from..)?
        .iter()
        .position(|&c| c == x)
        .map(|p| p + from)
}

/// Replace bytes in [from, to) with spaces, keeping offsets; with keep_newlines, \r and \n stay.
fn blank(out: &mut [u8], from: usize, to: usize, keep_newlines: bool) {
    for byte in &mut out[from..to] {
        if !(keep_newlines && matches!(*byte, b'\r' | b'\n')) {
            *byte = b' ';
        }
    }
}

/// Build the blanked text from the original characters, preserving byte offsets. Blanking
/// starts and ends at ASCII delimiters (or the end of the input), so each multibyte character
/// is either unchanged or replaced entirely by spaces.
fn blanked_string(original: &str, blanked: &[u8]) -> String {
    let mut text = String::with_capacity(original.len());
    for (i, ch) in original.char_indices() {
        if ch.is_ascii() {
            text.push(char::from(blanked[i]));
        } else if blanked[i] == b' ' {
            for _ in 0..ch.len_utf8() {
                text.push(' ');
            }
        } else {
            text.push(ch);
        }
    }
    text
}

/// After a tag name at p: `(?:\s(?:[^"'<>]|"[^"]*"|'[^']*')*)?` then `/?>` (self_close) or `>`.
fn closed_tag_end(s: &str, p: usize, self_close: bool) -> Option<usize> {
    let b = s.as_bytes();
    if b.get(p) == Some(&b'>') {
        return Some(p + 1);
    }
    if self_close && b.get(p..p + 2) == Some(b"/>") {
        return Some(p + 2);
    }
    let sl = space_len(s, p);
    if sl == 0 {
        return None;
    }
    let mut i = p + sl;
    loop {
        match b.get(i) {
            None | Some(b'<') => return None,
            Some(b'>') => return Some(i + 1),
            Some(&q @ (b'"' | b'\'')) => i = find_byte(b, i + 1, q)? + 1,
            _ => i += 1,
        }
    }
}

const RAW_TEXT: [&[u8]; 9] = [
    b"script",
    b"style",
    b"textarea",
    b"title",
    b"xmp",
    b"iframe",
    b"noembed",
    b"noframes",
    b"noscript",
];

/// The raw-text element name at i (after `<`), with v1's `\b` after it.
fn raw_name_at(b: &[u8], i: usize) -> Option<&'static [u8]> {
    RAW_TEXT
        .into_iter()
        .find(|name| starts_ci(b, i, name) && !b.get(i + name.len()).is_some_and(|c| is_word(*c)))
}

/// v1 htmlRender.ts:440-464 blankNonMarkup: comments, raw-text elements, plaintext and whole
/// template elements become spaces, so they cannot receive the bootstrap.
pub(crate) fn blank_non_markup(html: &str) -> String {
    let b = html.as_bytes();
    let n = b.len();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < n {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if b[i..].starts_with(b"<!--") {
            let end = find(b, i + 4, b"-->").map_or(n, |p| p + 3);
            blank(&mut out, i, end, false);
            i = end;
            continue;
        }
        if let Some(name) = raw_name_at(b, i + 1) {
            let end = raw_close(html, i + 1 + name.len(), name).unwrap_or(n);
            blank(&mut out, i, end, false);
            i = end;
            continue;
        }
        if starts_ci(b, i + 1, b"plaintext") && !b.get(i + 10).is_some_and(|c| is_word(*c)) {
            blank(&mut out, i, n, false);
            break;
        }
        i += 1;
    }
    // Whole template elements, nested ones included, on the blanked text.
    let scan = blanked_string(html, &out);
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0;
    while i < n {
        if out[i] != b'<' {
            i += 1;
            continue;
        }
        let closing = out.get(i + 1) == Some(&b'/');
        let name_at = i + 1 + usize::from(closing);
        let end = if starts_ci(&out, name_at, b"template") {
            closed_tag_end(&scan, name_at + 8, true)
        } else {
            None
        };
        let Some(end) = end else {
            i += 1;
            continue;
        };
        if !closing {
            if depth == 0 {
                start = i;
            }
            depth += 1;
        } else if depth > 0 {
            depth -= 1;
            if depth == 0 {
                blank(&mut out, start, end, false);
            }
        }
        i = end;
    }
    if depth > 0 {
        blank(&mut out, start, n, false);
    }
    blanked_string(html, &out)
}

/// End of the first `</name\s*>` (case-insensitive) at or after from.
fn raw_close(s: &str, from: usize, name: &[u8]) -> Option<usize> {
    let b = s.as_bytes();
    let mut at = from;
    while let Some(p) = find(b, at, b"</") {
        if starts_ci(b, p + 2, name) {
            let k = skip_spaces(s, p + 2 + name.len());
            if b.get(k) == Some(&b'>') {
                return Some(k + 1);
            }
        }
        at = p + 2;
    }
    None
}

/// Byte offset of the first units UTF-16 code units of s.
fn utf16_prefix(s: &str, units: usize) -> usize {
    let mut count = 0;
    for (i, c) in s.char_indices() {
        if count + c.len_utf16() > units {
            return i;
        }
        count += c.len_utf16();
    }
    s.len()
}

/// The first `<` or `>` at or after from, else the end.
fn find_end_of_run(b: &[u8], from: usize) -> usize {
    b[from..]
        .iter()
        .position(|&c| c == b'<' || c == b'>')
        .map_or(b.len(), |q| q + from)
}

/// v1 htmlRender.ts:429: `/<meta\s[^<>]*charset/i` over the first 4096 units.
fn has_charset(scan: &str) -> bool {
    let region = &scan[..utf16_prefix(scan, 4096)];
    let b = region.as_bytes();
    let mut i = 0;
    while let Some(p) = find(b, i, b"<") {
        i = p + 1;
        if !starts_ci(b, p, b"<meta") {
            continue;
        }
        let sl = space_len(region, p + 5);
        if sl == 0 {
            continue;
        }
        let from = p + 5 + sl;
        let end = find_end_of_run(b, from);
        if b[from..end]
            .windows(7)
            .any(|w| w.eq_ignore_ascii_case(b"charset"))
        {
            return true;
        }
    }
    false
}

/// v1 htmlRender.ts:430: `/<meta\s(?:[^"'<>]|"[^"]*"|'[^']*')*name\s*=\s*["']?viewport/i`.
fn has_viewport(scan: &str) -> bool {
    let b = scan.as_bytes();
    let names_viewport = |p: usize| {
        if !starts_ci(b, p, b"name") {
            return false;
        }
        let k = skip_spaces(scan, p + 4);
        if b.get(k) != Some(&b'=') {
            return false;
        }
        let mut k = skip_spaces(scan, k + 1);
        if matches!(b.get(k), Some(b'"' | b'\'')) {
            k += 1;
        }
        starts_ci(b, k, b"viewport")
    };
    let mut i = 0;
    while let Some(p) = find(b, i, b"<") {
        i = p + 1;
        if !starts_ci(b, p, b"<meta") {
            continue;
        }
        let sl = space_len(scan, p + 5);
        if sl == 0 {
            continue;
        }
        let mut k = p + 5 + sl;
        loop {
            if names_viewport(k) {
                return true;
            }
            match b.get(k) {
                None | Some(b'<' | b'>') => break,
                Some(&q @ (b'"' | b'\'')) => match find_byte(b, k + 1, q) {
                    Some(c) => k = c + 1,
                    None => break,
                },
                _ => k += 1,
            }
        }
    }
    false
}

/// End offset of the first `<name>` or `<name attrs>` (closed quotes only) in scan.
fn first_open_tag(scan: &str, name: &[u8]) -> Option<usize> {
    let b = scan.as_bytes();
    let mut i = 0;
    while let Some(p) = find(b, i, b"<") {
        i = p + 1;
        if starts_ci(b, p + 1, name)
            && let Some(end) = closed_tag_end(scan, p + 1 + name.len(), false)
        {
            return Some(end);
        }
    }
    None
}

/// Prepends the mandatory zero-exfil runtime egress lockdown script right after any leading
/// `<!doctype ...>` (preserving standards mode) so author scripts appearing before `<head>` or
/// `<html>` in non-canonical documents can never execute before lockdown.
fn prepend_egress_lockdown(html: &str) -> String {
    let lockdown = crate::artifact_render::egress_lockdown_bootstrap();
    let lead = skip_spaces(html, 0);
    let b = html.as_bytes();
    let at = if starts_ci(b, lead, b"<!doctype") {
        find_byte(b, lead + 9, b'>').map_or(0, |close| close + 1)
    } else {
        0
    };
    let mut out = String::with_capacity(html.len() + lockdown.len());
    out.push_str(&html[..at]);
    out.push_str(lockdown);
    out.push_str(&html[at..]);
    out
}

/// Clean-slate bootstrap injector & fragment wrapper:
/// - Full HTML documents (`<!doctype>`, `<html>`, or `<head>`) receive `<meta charset>`,
///   `<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">`,
///   and `bootstrap` inside `<head>`, plus mandatory egress lockdown strictly before any author
///   markup (immediately after a leading `<!doctype ...>` if present).
/// - Raw HTML fragments are auto-wrapped into a canonical `<!doctype html><html><head>...`
///   document with `<div id="goat-viz-root">{fragment}</div>`.
pub(crate) fn inject_bootstrap(html: &str, bootstrap: &str) -> String {
    let scan = blank_non_markup(html);
    let mut markup = String::new();
    if !has_charset(&scan) {
        markup.push_str(r#"<meta charset="utf-8">"#);
    }
    if !has_viewport(&scan) {
        markup.push_str(
            r#"<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">"#,
        );
    }
    markup.push_str(r#"<meta http-equiv="x-dns-prefetch-control" content="off">"#);
    markup.push_str(bootstrap);
    if let Some(at) = first_open_tag(&scan, b"head") {
        let doc = format!("{}{markup}{}", &html[..at], &html[at..]);
        return prepend_egress_lockdown(&doc);
    }
    if let Some(at) = first_open_tag(&scan, b"html") {
        let doc = format!("{}<head>{markup}</head>{}", &html[..at], &html[at..]);
        return prepend_egress_lockdown(&doc);
    }
    let lead = skip_spaces(html, 0);
    let b = html.as_bytes();
    if starts_ci(b, lead, b"<!doctype")
        && let Some(close) = find_byte(b, lead + 9, b'>')
    {
        let at = close + 1;
        let doc = format!("{}<head>{markup}</head>{}", &html[..at], &html[at..]);
        return prepend_egress_lockdown(&doc);
    }
    let lockdown = crate::artifact_render::egress_lockdown_bootstrap();
    format!(
        "<!doctype html><html><head>{lockdown}{markup}</head><body><div id=\"goat-viz-root\">{html}</div></body></html>"
    )
}

/// True when `text` starts with a full HTML document declaration (`<!doctype html>` or `<html>`).
pub(crate) fn starts_like_html_document(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = skip_spaces(text, 0);
    if b.get(i) != Some(&b'<') {
        return false;
    }
    i += 1;
    if starts_ci(b, i, b"!doctype") {
        let k = skip_spaces(text, i + 8);
        if k == i + 8 {
            return false;
        }
        i = k;
    }
    if !starts_ci(b, i, b"html") {
        return false;
    }
    i += 4;
    b.get(i) == Some(&b'>') || space_len(text, i) > 0
}

/// True when a local `.html` file looks like an HTML document or fragment (starts with a tag or
/// HTML comment after whitespace/BOM, with no NUL bytes), rejecting renamed `.env`/key files.
pub(crate) fn starts_like_html_fragment(text: &str) -> bool {
    let b = text.as_bytes();
    if b.contains(&0) {
        return false;
    }
    if starts_like_html_document(text) {
        return true;
    }
    let i = skip_spaces(text, 0);
    if b.get(i) != Some(&b'<') {
        return false;
    }
    if b[i..].starts_with(b"<!--") {
        return true;
    }
    b.get(i + 1).is_some_and(u8::is_ascii_alphabetic)
}

/// v1 HTML_TAG_END `(?:[^"'<>]|"[^"]*(?:"|$)|'[^']*(?:'|$))*(?:>|$)` from p. Memoized by the quote
/// that ends each unquoted run: the scan from there never depends on where it began.
fn tag_end(b: &[u8], p: usize, memo: &mut HashMap<usize, Option<usize>>) -> Option<usize> {
    let n = b.len();
    let mut i = p;
    let mut pending = Vec::new();
    let result = loop {
        match b.get(i) {
            None => break Some(n),
            Some(b'>') => break Some(i + 1),
            Some(b'<') => break None,
            Some(&q @ (b'"' | b'\'')) => {
                if let Some(known) = memo.get(&i) {
                    break *known;
                }
                pending.push(i);
                match find_byte(b, i + 1, q) {
                    Some(c) => i = c + 1,
                    None => break Some(n),
                }
            }
            _ => i += 1,
        }
    };
    for q in pending {
        memo.insert(q, result);
    }
    result
}

/// v1 HtmlRender.ts:232-238 HTML_COMMENT_CONTEXT: blank comments (all but line breaks) while raw
/// text, plaintext and tags are passed over whole, so a `<!--` inside them stays.
fn blank_comments(html: &str) -> Vec<u8> {
    let b = html.as_bytes();
    let n = b.len();
    let mut out = b.to_vec();
    let mut memo = HashMap::new();
    let boundary = |i: usize| matches!(b.get(i), Some(b'/' | b'>')) || space_len(html, i) > 0;
    let mut i = 0;
    while i < n {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if b[i..].starts_with(b"<!--") {
            let end = if b.get(i + 4) == Some(&b'>') {
                i + 5
            } else if b.get(i + 4..i + 6) == Some(b"->") {
                i + 6
            } else {
                let mut at = i + 4;
                loop {
                    match find(b, at, b"--") {
                        None => break n,
                        Some(p) if b.get(p + 2) == Some(&b'>') => break p + 3,
                        Some(p) if b.get(p + 2..p + 4) == Some(b"!>") => break p + 4,
                        Some(p) => at = p + 1,
                    }
                }
            };
            blank(&mut out, i, end, true);
            i = end;
            continue;
        }
        let raw = RAW_TEXT
            .into_iter()
            .find(|name| starts_ci(b, i + 1, name) && boundary(i + 1 + name.len()));
        if let Some(name) = raw
            && let Some(open_end) = tag_end(b, i + 1 + name.len(), &mut memo)
        {
            let mut end = n;
            let mut at = open_end;
            while let Some(p) = find(b, at, b"</") {
                if starts_ci(b, p + 2, name)
                    && boundary(p + 2 + name.len())
                    && let Some(close_end) = tag_end(b, p + 2 + name.len(), &mut memo)
                {
                    end = close_end;
                    break;
                }
                at = p + 2;
            }
            i = end;
            continue;
        }
        if starts_ci(b, i + 1, b"plaintext") && boundary(i + 10) {
            break;
        }
        if b.get(i + 1)
            .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'!' | b'/'))
            && let Some(end) = tag_end(b, i + 2, &mut memo)
        {
            i = end;
            continue;
        }
        i += 1;
    }
    out
}

/// v1 HtmlRender.ts:216-226 IMAGE_MIME_TYPES.
pub(crate) const IMAGE_MIME_TYPES: [(&str, &str); 9] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
    ("svg", "image/svg+xml"),
    ("bmp", "image/bmp"),
    ("ico", "image/x-icon"),
];
const MAX_PATH_UNITS: usize = 2048;

/// v1 ABSOLUTE_PATH `(?:/(?!/)|[a-z]:[\\/])` (case-insensitive): its length at i, 0 when none.
fn absolute_at(b: &[u8], i: usize) -> usize {
    match (b.get(i), b.get(i + 1), b.get(i + 2)) {
        (Some(b'/'), next, _) if next != Some(&b'/') => 1,
        (Some(c), Some(b':'), Some(b'\\' | b'/')) if c.is_ascii_alphabetic() => 3,
        _ => 0,
    }
}

/// Whether [start, end) is an absolute start, at most 2048 units, then `.ext` of an image type.
fn image_span(s: &str, start: usize, end: usize, abs: usize) -> bool {
    let content = &s[start..end];
    let Some(dot) = content.rfind('.') else {
        return false;
    };
    let ext = &content[dot + 1..];
    if dot < abs
        || !IMAGE_MIME_TYPES
            .iter()
            .any(|(e, _)| ext.eq_ignore_ascii_case(e))
    {
        return false;
    }
    content[abs..dot].encode_utf16().count() <= MAX_PATH_UNITS
}

/// v1 HtmlRender.ts:227-254 LOCAL_IMAGE_PATTERN and findLocalImages: absolute image paths in quotes (double, single or
/// backtick) or in CSS url(), outside comments, as byte spans of html.
pub(crate) fn find_local_images(html: &str) -> Vec<(usize, usize)> {
    let blanked = blank_comments(html);
    let scan = blanked_string(html, &blanked);
    let scan = scan.as_str();
    let b = blanked.as_slice();
    let n = b.len();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < n {
        let c = b[i];
        if matches!(c, b'"' | b'\'' | b'`') {
            let start = i + 1;
            let abs = absolute_at(b, start);
            if abs > 0 {
                let end = b[start..]
                    .iter()
                    .position(|&x| x == c || x == b'\r' || x == b'\n')
                    .map(|p| p + start);
                if let Some(end) = end
                    && b[end] == c
                    && image_span(scan, start, end, abs)
                {
                    spans.push((start, end));
                    i = end + 1;
                    continue;
                }
            }
        } else if starts_ci(b, i, b"url(") {
            let start = skip_spaces(scan, i + 4);
            let abs = absolute_at(b, start);
            if abs > 0 {
                let mut end = start + abs;
                while end < n
                    && space_len(scan, end) == 0
                    && !matches!(b[end], b'"' | b'\'' | b'`' | b'(' | b')')
                {
                    end += 1;
                }
                let close = skip_spaces(scan, end);
                if b.get(close) == Some(&b')') && image_span(scan, start, end, abs) {
                    spans.push((start, end));
                    i = close + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    spans
}

/// v1 HtmlRender.ts:262-280 isImageBytes: judge the bytes, so a renamed file or a link cannot
/// inline a secret.
pub(crate) fn is_image_bytes(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(12)];
    if head.starts_with(b"\x89PNG")
        || head.starts_with(b"\xff\xd8\xff")
        || head.starts_with(b"GIF8")
        || head.starts_with(b"\0\0\x01\0")
        || (head.starts_with(b"BM") && head.get(6..10) == Some(b"\0\0\0\0"))
        || (head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP"))
        || matches!(
            head.get(4..12),
            Some(b"ftypavif" | b"ftypavis" | b"ftypmif1")
        )
    {
        return true;
    }
    // TextDecoder drops a leading byte order mark.
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    has_svg_root(text.strip_prefix('\u{feff}').unwrap_or(&text))
}

/// v1 HtmlRender.ts:282-285 after.
fn after(text: &str, token: &str, from: usize) -> Option<usize> {
    text.get(from..)?
        .find(token)
        .map(|p| p + from + token.len())
}

/// v1 HtmlRender.ts:287-298 hasSvgRoot.
fn has_svg_root(text: &str) -> bool {
    let b = text.as_bytes();
    let mut at = Some(0usize);
    while let Some(i) = at {
        let i = skip_spaces(text, i);
        let rest = b.get(i..).unwrap_or_default();
        if rest.starts_with(b"<?") {
            at = after(text, "?>", i + 2);
        } else if rest.starts_with(b"<!--") {
            at = after(text, "-->", i + 4);
        } else if starts_ci(b, i, b"<!doctype") {
            at = after_doctype(text, i + 9);
        } else {
            // XML names are case-sensitive, and only these characters can end one here.
            return rest.starts_with(b"<svg")
                && matches!(
                    rest.get(4),
                    Some(b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>')
                );
        }
    }
    false
}

/// v1 HtmlRender.ts:300-316 afterDoctype.
fn after_doctype(text: &str, from: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut in_subset = false;
    let mut at = from;
    while at < b.len() {
        let c = b[at];
        if c == b'"' {
            at = after(text, "\"", at + 1)?;
        } else if c == b'\'' {
            at = after(text, "'", at + 1)?;
        } else if in_subset && b[at..].starts_with(b"<!--") {
            at = after(text, "-->", at + 4)?;
        } else if in_subset && b[at..].starts_with(b"<?") {
            at = after(text, "?>", at + 2)?;
        } else if c == b'>' && !in_subset {
            return Some(at + 1);
        } else {
            if c == b'[' {
                in_subset = true;
            } else if c == b']' {
                in_subset = false;
            }
            at += 1;
        }
    }
    None
}

fn chart_runtime_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:\b(?:new\s+(?:window\.)?Chart\s*\(|Chart\.register\b|Chart\.defaults\b|GoatViz\b)|(?:cdn\.jsdelivr\.net/npm/chart\.js|cdnjs\.cloudflare\.com/ajax/libs/Chart\.js|unpkg\.com/chart\.js|\bchart(?:\.umd)?(?:\.min)?\.js\b))",
        )
        .expect("valid chart runtime regex")
    })
}

fn chart_script_url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:cdn\.jsdelivr\.net/npm/chart\.js|cdnjs\.cloudflare\.com/ajax/libs/Chart\.js|unpkg\.com/chart\.js|\bchart(?:\.umd)?(?:\.min)?\.js\b)",
        )
        .expect("valid chart script url regex")
    })
}

/// True when `html` references `new Chart(`, `Chart.register`, `Chart.defaults`, `GoatViz`, or
/// an external Chart.js script URL (case-insensitive). Non-chart pages return `false` so zero
/// bytes of chart runtime are injected.
pub fn needs_chart_runtime(html: &str) -> bool {
    chart_runtime_re().is_match(html)
}

/// Extract the `src` attribute value from the inner attribute text of an opening `<script ...>` tag.
fn extract_script_src(attrs: &str) -> Option<&str> {
    let b = attrs.as_bytes();
    let n = b.len();
    let mut i = 0usize;
    while i < n {
        i = skip_spaces(attrs, i);
        if i >= n {
            break;
        }
        if b[i] == b'/' {
            i += 1;
            continue;
        }
        let name_start = i;
        while i < n
            && space_len(attrs, i) == 0
            && !matches!(b[i], b'=' | b'/' | b'>' | b'<' | b'"' | b'\'')
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = &attrs[name_start..i];
        let mut j = skip_spaces(attrs, i);
        if b.get(j) != Some(&b'=') {
            i = j;
            continue;
        }
        j = skip_spaces(attrs, j + 1);
        let value = match b.get(j) {
            Some(&q @ (b'"' | b'\'')) => {
                let val_start = j + 1;
                let val_end = find_byte(b, val_start, q).unwrap_or(n);
                i = (val_end + 1).min(n);
                &attrs[val_start..val_end]
            }
            Some(_) => {
                let val_start = j;
                while j < n && space_len(attrs, j) == 0 && b[j] != b'>' {
                    j += 1;
                }
                i = j;
                let raw = &attrs[val_start..j];
                if j == n {
                    raw.strip_suffix('/').unwrap_or(raw)
                } else {
                    raw
                }
            }
            None => {
                i = n;
                ""
            }
        };
        if name.eq_ignore_ascii_case("src") {
            return Some(value);
        }
    }
    None
}

fn muted_text_color_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(^|[\{;\s"'])color\s*:\s*var\(\s*--muted\s*(?:,[^()]*(?:\([^()]*\)[^()]*)*)?\)"#,
        )
        .expect("valid muted text color regex")
    })
}

/// Rewrite mistaken foreground `color: var(--muted)` declarations (surface background token used as
/// text color, producing invisible secondary text in both light and dark themes) to
/// `color:var(--muted-foreground)` while leaving `background`/`background-color`/`border-color`
/// untouched.
pub fn rewrite_muted_text_color(html: &str) -> String {
    if !html.contains("--muted") {
        return html.to_owned();
    }
    muted_text_color_re()
        .replace_all(html, "${1}color:var(--muted-foreground)")
        .into_owned()
}

/// Strip external Chart.js `<script src="...chart(.umd)?(.min)?.js..."></script>` tags offline
/// so strict `default-src 'none'` CSP emits zero blocked-network console errors while keeping
/// surrounding HTML and inline `<script>` bodies intact.
pub fn strip_external_chart_scripts(html: &str) -> String {
    let b = html.as_bytes();
    let n = b.len();
    let mut out = String::with_capacity(n);
    let mut cursor = 0usize;
    let mut i = 0usize;
    while i < n {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if b[i..].starts_with(b"<!--") {
            let end = find(b, i + 4, b"-->").map_or(n, |p| p + 3);
            i = end;
            continue;
        }
        if starts_ci(b, i + 1, b"script")
            && !b.get(i + 7).is_some_and(|c| is_word(*c))
            && let Some(open_end) = closed_tag_end(html, i + 7, false)
        {
            let attrs = &html[i + 7..open_end - 1];
            let self_closing = attrs.trim_end().ends_with('/');
            let close_end = if self_closing {
                Some(open_end)
            } else {
                raw_close(html, open_end, b"script")
            };
            let is_chart_cdn =
                extract_script_src(attrs).is_some_and(|src| chart_script_url_re().is_match(src));
            if is_chart_cdn {
                out.push_str(&html[cursor..i]);
                let next = close_end.unwrap_or(open_end);
                cursor = next;
                i = next;
                continue;
            }
            i = close_end.unwrap_or(n);
            continue;
        }
        i += 1;
    }
    out.push_str(&html[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blanking_preserves_multibyte_offsets_and_image_spans() {
        let html = "앞<!-- 가🌱\n -->뒤<img src=\"/한.png\">";
        let blanked = blank_non_markup(html);
        assert_eq!(blanked.len(), html.len());
        assert!(blanked.starts_with("앞"));
        assert!(blanked.ends_with("뒤<img src=\"/한.png\">"));
        let spans = find_local_images(html);
        assert_eq!(spans.len(), 1);
        assert_eq!(&html[spans[0].0..spans[0].1], "/한.png");
    }

    #[test]
    fn local_images_skip_comments_but_not_scripts() {
        let html = r#"<!-- <img src="/a.png"> --><img src="/b.PNG"><script>x='<!--';y="/c.svg"</script><div style="background:url( /d.webp )">"#;
        let found: Vec<_> = find_local_images(html)
            .into_iter()
            .map(|(s, e)| &html[s..e])
            .collect();
        assert_eq!(found, ["/b.PNG", "/c.svg", "/d.webp"]);
        assert!(
            find_local_images(r#"<img src="//cdn/x.png"><img src="https://x/y.png">"#).is_empty()
        );
        assert_eq!(find_local_images(r#"<img src="C:\\pics\\a.jpg">"#).len(), 1);
    }

    #[test]
    fn image_bytes_are_sniffed() {
        assert!(is_image_bytes(b"\x89PNG\r\n\x1a\n...."));
        assert!(is_image_bytes(
            b"\xef\xbb\xbf<?xml version=\"1.0\"?><!-- c --><svg xmlns='x'/>"
        ));
        assert!(!is_image_bytes(b"<SVG>"));
        assert!(!is_image_bytes(b"SECRET=1"));
        assert!(is_image_bytes(b"\0\0\0\x1cftypavif"));
    }

    #[test]
    fn bootstrap_goes_after_head_or_wraps_raw_fragment() {
        let b = "<B>";
        let lock = crate::artifact_render::egress_lockdown_bootstrap();
        assert_eq!(
            inject_bootstrap(
                r#"<!doctype html><html><!-- <head> --><head lang="en"><meta charset=utf-8><meta name="viewport" content="x"></head>"#,
                b
            ),
            format!(
                r#"<!doctype html>{lock}<html><!-- <head> --><head lang="en"><meta http-equiv="x-dns-prefetch-control" content="off"><B><meta charset=utf-8><meta name="viewport" content="x"></head>"#
            )
        );
        assert_eq!(
            inject_bootstrap("<html><body>x</body></html>", b),
            format!(
                r#"{lock}<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta http-equiv="x-dns-prefetch-control" content="off"><B></head><body>x</body></html>"#
            )
        );
        assert!(
            inject_bootstrap("<!DOCTYPE html><p>x", b)
                .starts_with(&format!("<!DOCTYPE html>{lock}<head><meta"))
        );
        assert_eq!(
            inject_bootstrap("<p>x</p>", b),
            format!(
                r#"<!doctype html><html><head>{lock}<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta http-equiv="x-dns-prefetch-control" content="off"><B></head><body><div id="goat-viz-root"><p>x</p></div></body></html>"#
            )
        );
        assert!(
            inject_bootstrap("<template><head></template><header>", b)
                .starts_with("<!doctype html><html><head>")
        );
    }

    #[test]
    fn html_document_and_fragment_starts() {
        assert!(starts_like_html_document("\u{feff}  <!DOCTYPE  html>"));
        assert!(starts_like_html_document("<html lang=en>"));
        assert!(!starts_like_html_document("<!doctypehtml>"));
        assert!(!starts_like_html_document("SECRET=<html>"));
        assert!(starts_like_html_fragment("<div class=\"card\">hi</div>"));
        assert!(starts_like_html_fragment("\u{feff}  <!-- c --><svg></svg>"));
        assert!(!starts_like_html_fragment("SECRET=<html>"));
        assert!(!starts_like_html_fragment("<div>\0</div>"));
    }

    #[test]
    fn chart_runtime_detection_and_cdn_stripping() {
        assert!(!needs_chart_runtime(r#"<div class="card">Chart</div>"#));
        assert!(!needs_chart_runtime(
            r#"<canvas id="myChart"></canvas><p>See chart.json and flowchart.js</p>"#
        ));
        assert!(needs_chart_runtime(
            r#"<script>new Chart(ctx, {type:'bar'})</script>"#
        ));
        assert!(needs_chart_runtime(
            r#"<script>new window.Chart(el, cfg)</script>"#
        ));
        assert!(needs_chart_runtime(
            r#"<script>Chart.register(myPlugin)</script>"#
        ));
        assert!(needs_chart_runtime(
            r#"<script>Chart.defaults.color = '#fff'</script>"#
        ));
        assert!(needs_chart_runtime(
            r#"<script>window.GoatViz.sparkline(el, [1,2,3])</script>"#
        ));
        assert!(needs_chart_runtime(
            r#"<script src="https://cdn.jsdelivr.net/npm/chart.js"></script>"#
        ));
        assert!(needs_chart_runtime(
            r#"<script src="https://cdnjs.cloudflare.com/ajax/libs/Chart.js/4.4.1/chart.umd.min.js"></script>"#
        ));
        assert!(needs_chart_runtime(
            r#"<script src="https://unpkg.com/chart.js@4.4.1/dist/chart.umd.js"></script>"#
        ));

        let html = concat!(
            r#"<div class="card">"#,
            r#"<script src="https://cdn.jsdelivr.net/npm/chart.js"></script>"#,
            r#"<script defer src='https://cdnjs.cloudflare.com/ajax/libs/Chart.js/4.4.1/chart.umd.min.js'></script>"#,
            r#"<script src=https://unpkg.com/chart.js@4></script>"#,
            r#"<canvas id="c"></canvas>"#,
            r#"<script>const ex = '<script src="https://cdn.jsdelivr.net/npm/chart.js"></script>'; new Chart(c, {});</script>"#,
            r#"</div>"#
        );
        let stripped = strip_external_chart_scripts(html);
        assert!(stripped.contains(r#"<canvas id="c"></canvas>"#));
        assert!(stripped.contains(r#"new Chart(c, {});"#));
        assert!(stripped.contains(
            r#"const ex = '<script src="https://cdn.jsdelivr.net/npm/chart.js"></script>';"#
        ));
        assert!(!stripped.contains(r#"<div class="card"><script src="#));
        assert!(!stripped.contains("cdnjs.cloudflare.com"));
        assert!(!stripped.contains("unpkg.com"));
    }
}
