//! Local image path scanning and image/SVG byte sniffing for html.render.

use std::collections::HashMap;

use super::{RAW_TEXT, blank, blanked_string, find, find_byte, skip_spaces, space_len, starts_ci};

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
