//! Strictly linear-time (`O(n)`) HTML5/SVG fragment sanitizer.
//!
//! Uses a quote-aware HTML5 tag & attribute tokenizer with fail-closed unclosed-element stripping,
//! HTML character-reference decoding for SVG link schemes, and bounded fixed-point convergence
//! to defeat nested tag/attribute splice payloads.

use super::LiveHtmlRenderMode;
use super::scripts::is_chart_library_url;

const MAX_SANITIZE_PASSES: usize = 4;

/// Strips dangerous tags, scripts (when static/streaming), inline event handler attributes,
/// and dangerous SVG links from untrusted HTML/SVG fragments in strict linear time.
///
/// When scripts are stripped, every `<` followed by a letter in the output starts a tag written by
/// [`write_reconstructed_tag`]: quoted values, stylesheets, and malformed markup cannot carry one through,
/// whatever element the browser believes it is in.
/// The caller checks the size first ([`super::LiveHtmlSurface::check_size`]); nothing is cut here.
pub(super) fn sanitize_fragment(
    raw_fragment: &str,
    mode: LiveHtmlRenderMode,
    strip_scripts: bool,
) -> String {
    let mut current = raw_fragment.to_owned();
    let strip_script_surface = mode == LiveHtmlRenderMode::Svg || strip_scripts;
    let is_svg = mode == LiveHtmlRenderMode::Svg;

    for _ in 0..MAX_SANITIZE_PASSES {
        let next = sanitize_once(&current, strip_script_surface, is_svg);
        if next == current {
            return next;
        }
        current = next;
    }
    current
}

fn fold_char(ch: char) -> char {
    match ch {
        '\u{017F}' => 's',
        '\u{212A}' => 'k',
        c if c.is_ascii_uppercase() => c.to_ascii_lowercase(),
        c => c,
    }
}

fn fold_string(chars: &[char]) -> String {
    chars.iter().copied().map(fold_char).collect()
}

fn is_tag_name_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || matches!(ch, '\u{017F}' | '\u{212A}')
}

fn is_tag_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | ':' | '_' | '\u{017F}' | '\u{212A}')
}

fn is_attr_name_char(ch: char) -> bool {
    !ch.is_whitespace() && !matches!(ch, '/' | '>' | '=' | '"' | '\'' | '<')
}

fn is_forbidden_element(name: &str, strip_script_surface: bool, is_svg: bool) -> bool {
    // A browser that runs scripts never shows the last three, but it reads them as raw text, so markup could hide in them.
    matches!(
        name,
        "iframe" | "object" | "noscript" | "noembed" | "noframes"
    ) || (strip_script_surface && name == "script")
        || (is_svg && name == "foreignobject")
}

fn is_forbidden_void_tag(name: &str) -> bool {
    // A frame, like an iframe, is a fresh window without the egress lockdown.
    matches!(name, "base" | "embed" | "link" | "frame" | "frameset")
}

#[derive(Debug)]
struct ParsedAttr {
    raw_name: String,
    folded_name: String,
    raw_value: Option<String>,
    quote: Option<char>,
}

fn sanitize_once(input: &str, strip_script_surface: bool, is_svg: bool) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut skip_until: Option<String> = None;
    let mut raw_text_until: Option<&'static str> = None;
    let mut foreign_depth: usize = 0;

    while i < len {
        if let Some(target) = raw_text_until {
            // Inside an allowed raw-text element (`<style>`, or `<script>` when scripts are allowed):
            // preserve JS/CSS operators like `<` and `<<` verbatim until matching `</target ...>`.
            if chars[i] == '<' && i + 1 < len && chars[i + 1] == '/' {
                let name_start = i + 2;
                let mut name_end = name_start;
                while name_end < len && is_tag_name_char(chars[name_end]) {
                    name_end += 1;
                }
                let end_name = fold_string(&chars[name_start..name_end]);
                if end_name == target
                    && (name_end == len
                        || chars[name_end].is_whitespace()
                        || matches!(chars[name_end], '>' | '/'))
                {
                    i = write_end_tag(&mut out, &chars, name_start, name_end);
                    raw_text_until = None;
                    continue;
                }
            }
            if chars[i] == '<' && matches!(target, "textarea" | "title") {
                // Text to a browser, so it is written as text.
                out.push_str("&lt;");
                i += 1;
                continue;
            }
            if strip_script_surface && chars[i] == '<' && starts_tag(&chars, i) {
                // Only a stylesheet or an `<xmp>` reaches here. The CSS escape means the same in a string or URL.
                out.push_str("\\3C ");
                i += 1;
                continue;
            }
            out.push(chars[i]);
            i += 1;
            continue;
        }

        if let Some(ref target) = skip_until {
            // Inside a forbidden element: discard everything until matching `</target ...>` or EOF.
            if chars[i] == '<' && i + 1 < len && chars[i + 1] == '/' {
                let name_start = i + 2;
                let mut name_end = name_start;
                while name_end < len && is_tag_name_char(chars[name_end]) {
                    name_end += 1;
                }
                let end_name = fold_string(&chars[name_start..name_end]);
                if end_name == *target
                    && (name_end == len
                        || chars[name_end].is_whitespace()
                        || matches!(chars[name_end], '>' | '/'))
                {
                    skip_until = None;
                    i = parse_tag_attributes(&chars, name_end).3;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        if chars[i] != '<' {
            out.push(chars[i]);
            i += 1;
            continue;
        }

        // Strip HTML comments entirely (closing on abrupt `<!-->` / `<!--->` as well as `-->` / `--!>`),
        // failing closed to EOF when unclosed so comment parser differentials cannot smuggle tags.
        if i + 3 < len && chars[i + 1] == '!' && chars[i + 2] == '-' && chars[i + 3] == '-' {
            if let Some(end_idx) = find_comment_end(&chars, i + 4) {
                i = end_idx;
            } else {
                break;
            }
            continue;
        }

        // Closing tag `</name ...>`
        if i + 1 < len && chars[i + 1] == '/' {
            let name_start = i + 2;
            if name_start < len && is_tag_name_start(chars[name_start]) {
                let mut name_end = name_start;
                while name_end < len && is_tag_name_char(chars[name_end]) {
                    name_end += 1;
                }
                let folded = fold_string(&chars[name_start..name_end]);
                if matches!(folded.as_str(), "svg" | "math") {
                    foreign_depth = foreign_depth.saturating_sub(1);
                }
                if is_forbidden_element(&folded, strip_script_surface, is_svg)
                    || is_forbidden_void_tag(&folded)
                {
                    i = parse_tag_attributes(&chars, name_end).3;
                    continue;
                }
                i = write_end_tag(&mut out, &chars, name_start, name_end);
                continue;
            }
        }

        // `<!doctype>`, `<?xml?>` and `</3>`: a doctype or bogus comment, which ends at the first `>` even
        // inside quotes. The host writes the doctype, so all of them are dropped.
        if matches!(chars.get(i + 1), Some('!' | '?'))
            || (chars.get(i + 1) == Some(&'/') && i + 2 < len)
        {
            if foreign_depth > 0 && chars[i..].starts_with(CDATA_OPEN) {
                i = write_cdata_as_text(&mut out, &chars, i + CDATA_OPEN.len());
                continue;
            }
            match chars[i..].iter().position(|&c| c == '>') {
                Some(end) => i += end + 1,
                None => break,
            }
            continue;
        }

        // Start tag `<name ...>`
        if i + 1 < len && is_tag_name_start(chars[i + 1]) {
            let name_start = i + 1;
            let mut name_end = name_start;
            while name_end < len && is_tag_name_char(chars[name_end]) {
                name_end += 1;
            }

            // Defeat splice attacks like `<scr<script></script>ipt>`: if `<` immediately follows
            // a partial tag name without closing, escape the outer `<` and re-parse from inner `<`.
            if name_end < len && chars[name_end] == '<' {
                out.push_str("&lt;");
                for &c in &chars[name_start..name_end] {
                    out.push(c);
                }
                i = name_end;
                continue;
            }

            let raw_name: String = chars[name_start..name_end].iter().collect();
            let folded_name = fold_string(&chars[name_start..name_end]);

            let (attrs, self_closing, closed, next_idx, hit_nested_lt) =
                parse_tag_attributes(&chars, name_end);

            if hit_nested_lt {
                // The outer tag never closed: emit it as text and continue at the nested `<`. A `<` in
                // its quoted values is text too; re-reading those as tags would scan the rest of the
                // document once per hidden tag (quadratic on hostile input).
                for &c in &chars[i..next_idx] {
                    if c == '<' {
                        out.push_str("&lt;");
                    } else {
                        out.push(c);
                    }
                }
                i = next_idx;
                continue;
            }

            let is_meta_http_equiv =
                folded_name == "meta" && attrs.iter().any(|a| a.folded_name == "http-equiv");

            if !closed {
                // A browser drops a tag the source ends in. Writing it would join it to the host's own markup.
                break;
            }

            let is_chart_library = folded_name == "script"
                && attrs.iter().any(|a| {
                    a.folded_name == "src"
                        && a.raw_value.as_deref().is_some_and(is_chart_library_url)
                });
            if is_chart_library || is_forbidden_element(&folded_name, strip_script_surface, is_svg)
            {
                if !self_closing {
                    skip_until = Some(folded_name);
                }
                i = next_idx;
                continue;
            }

            if is_forbidden_void_tag(&folded_name) || is_meta_http_equiv {
                i = next_idx;
                continue;
            }

            write_reconstructed_tag(
                &mut out,
                &raw_name,
                &attrs,
                self_closing,
                strip_script_surface,
                is_svg,
            );
            if !self_closing {
                if matches!(folded_name.as_str(), "svg" | "math") {
                    foreign_depth = foreign_depth.saturating_add(1);
                }
                if folded_name == "script" && !strip_script_surface {
                    raw_text_until = Some("script");
                } else if folded_name == "style" && !is_svg && foreign_depth == 0 {
                    // Only treat HTML `<style>` as raw text; inside `<svg>`/`<math>` foreign content,
                    // browsers parse `<style>` in Data state so child tags must be tokenized and stripped.
                    raw_text_until = Some("style");
                } else if folded_name == "xmp" && !is_svg && foreign_depth == 0 {
                    raw_text_until = Some("xmp");
                } else if folded_name == "textarea" && !is_svg && foreign_depth == 0 {
                    raw_text_until = Some("textarea");
                } else if folded_name == "title" && !is_svg && foreign_depth == 0 {
                    raw_text_until = Some("title");
                }
            }
            i = next_idx;
            continue;
        }

        // Defeat deep `<<<<<script></script>script>` splice chains: a bare `<` immediately
        // before another `<` outside raw-text elements is neutralized to `&lt;`.
        if i + 1 < len && chars[i + 1] == '<' {
            out.push_str("&lt;");
        } else {
            out.push(chars[i]);
        }
        i += 1;
    }

    out
}

/// Finds the end of an HTML5 comment starting immediately after `<!--`, handling abrupt
/// closures (`<!-->`, `<!--->`) as well as standard `-->` and `--!>` (WHATWG 13.2.5.45-51).
fn find_comment_end(chars: &[char], from: usize) -> Option<usize> {
    if chars.get(from) == Some(&'>') {
        return Some(from + 1);
    }
    if chars.get(from) == Some(&'-') && chars.get(from + 1) == Some(&'>') {
        return Some(from + 2);
    }
    let mut pos = from;
    while pos + 2 < chars.len() {
        if chars[pos] == '-' && chars[pos + 1] == '-' {
            if chars[pos + 2] == '>' {
                return Some(pos + 3);
            }
            if chars[pos + 2] == '!' && chars.get(pos + 3) == Some(&'>') {
                return Some(pos + 4);
            }
        }
        pos += 1;
    }
    None
}

const CDATA_OPEN: &[char] = &['<', '!', '[', 'C', 'D', 'A', 'T', 'A', '['];

/// Whether the `<` at `at` starts a tag or an end tag for an HTML tokenizer.
fn starts_tag(chars: &[char], at: usize) -> bool {
    chars
        .get(at + 1)
        .is_some_and(|&next| next == '/' || is_tag_name_start(next))
}

/// Writes a plain `</name>` and returns the index after the source end tag. Its attributes mean nothing,
/// and copying them would let a stray quote hide the markup behind it.
fn write_end_tag(out: &mut String, chars: &[char], name_start: usize, name_end: usize) -> usize {
    let (_, _, closed, next_idx, hit_nested_lt) = parse_tag_attributes(chars, name_end);
    if closed || hit_nested_lt {
        out.push_str("</");
        out.extend(&chars[name_start..name_end]);
        out.push('>');
    }
    next_idx
}

/// Writes an SVG/MathML CDATA section as escaped text and returns the index after its `]]>`.
fn write_cdata_as_text(out: &mut String, chars: &[char], from: usize) -> usize {
    let mut pos = from;
    while pos < chars.len() {
        if chars[pos..].starts_with(&[']', ']', '>']) {
            return pos + 3;
        }
        match chars[pos] {
            '<' => out.push_str("&lt;"),
            '&' => out.push_str("&amp;"),
            c => out.push(c),
        }
        pos += 1;
    }
    pos
}

/// Quote-aware HTML5 attribute parser handling whitespace, `/` separators, and adjacent quoted attrs.
/// Returns `(attrs, self_closing, closed, next_index, hit_nested_lt)`.
fn parse_tag_attributes(chars: &[char], from: usize) -> (Vec<ParsedAttr>, bool, bool, usize, bool) {
    let len = chars.len();
    let mut pos = from;
    let mut attrs = Vec::new();
    let mut self_closing = false;

    while pos < len {
        // Skip whitespace and standalone `/` attribute separators (`<img/onerror=1>`).
        while pos < len && (chars[pos].is_whitespace() || chars[pos] == '/') {
            if chars[pos] == '/' && pos + 1 < len && chars[pos + 1] == '>' {
                self_closing = true;
                return (attrs, self_closing, true, pos + 2, false);
            }
            pos += 1;
        }
        if pos >= len {
            return (attrs, self_closing, false, len, false);
        }
        if chars[pos] == '>' {
            return (attrs, self_closing, true, pos + 1, false);
        }
        if chars[pos] == '<' {
            return (attrs, self_closing, false, pos, true);
        }

        // Read attribute name.
        let attr_start = pos;
        while pos < len && is_attr_name_char(chars[pos]) {
            pos += 1;
        }
        if pos == attr_start {
            // Unexpected delimiter like stray quote or `=`; skip 1 char to guarantee progress.
            pos += 1;
            continue;
        }
        let raw_name: String = chars[attr_start..pos].iter().collect();
        let folded_name = fold_string(&chars[attr_start..pos]);

        // Optional whitespace before `=`.
        let mut look = pos;
        while look < len && chars[look].is_whitespace() {
            look += 1;
        }

        let (raw_value, quote) = if look < len && chars[look] == '=' {
            pos = look + 1;
            while pos < len && chars[pos].is_whitespace() {
                pos += 1;
            }
            if pos >= len {
                (Some(String::new()), None)
            } else if chars[pos] == '"' || chars[pos] == '\'' {
                let q = chars[pos];
                pos += 1;
                let val_start = pos;
                while pos < len && chars[pos] != q {
                    pos += 1;
                }
                let val: String = chars[val_start..pos].iter().collect();
                if pos < len {
                    pos += 1; // consume closing quote
                }
                (Some(val), Some(q))
            } else {
                let val_start = pos;
                while pos < len && !chars[pos].is_whitespace() && chars[pos] != '>' {
                    pos += 1;
                }
                let val: String = chars[val_start..pos].iter().collect();
                (Some(val), None)
            }
        } else {
            (None, None)
        };

        attrs.push(ParsedAttr {
            raw_name,
            folded_name,
            raw_value,
            quote,
        });
    }

    (attrs, self_closing, false, len, false)
}

fn write_reconstructed_tag(
    out: &mut String,
    raw_name: &str,
    attrs: &[ParsedAttr],
    self_closing: bool,
    strip_script_surface: bool,
    is_svg: bool,
) {
    out.push('<');
    out.push_str(raw_name);
    let mut ends_unquoted = false;
    for attr in attrs {
        if strip_script_surface && attr.folded_name.len() >= 3 && attr.folded_name.starts_with("on")
        {
            continue;
        }
        if is_svg
            && matches!(attr.folded_name.as_str(), "href" | "xlink:href" | "src")
            && attr
                .raw_value
                .as_deref()
                .is_some_and(is_dangerous_svg_link_value)
        {
            continue;
        }
        if matches!(
            attr.folded_name.as_str(),
            "href" | "xlink:href" | "src" | "action" | "formaction"
        ) && attr.raw_value.as_deref().is_some_and(is_script_url)
        {
            continue;
        }
        out.push(' ');
        if attr.folded_name == "shadowrootmode" {
            // The frame guard of the lockdown attaches the root itself, so that it can see into it.
            out.push_str("shadowrootmodx");
        } else {
            out.push_str(&attr.raw_name);
        }
        ends_unquoted = attr.raw_value.is_some() && attr.quote.is_none();
        if let Some(val) = &attr.raw_value {
            // The same value to a browser, but it can never be read as a tag.
            let val = val.replace('<', "&lt;");
            out.push('=');
            match attr.quote {
                Some(q) => {
                    out.push(q);
                    out.push_str(&val);
                    out.push(q);
                }
                None => out.push_str(&val),
            }
        }
    }
    if self_closing {
        // Right after an unquoted value the slash would become part of that value.
        out.push_str(if ends_unquoted { " />" } else { "/>" });
    } else {
        out.push('>');
    }
}

fn normalized_url(raw_value: &str) -> String {
    decode_html_entities(raw_value)
        .chars()
        .filter(|&c| (c as u32) > 0x20 && !c.is_whitespace())
        .map(fold_char)
        .collect()
}

fn is_script_url(raw_value: &str) -> bool {
    let url = normalized_url(raw_value);
    url.starts_with("javascript:") || url.starts_with("vbscript:")
}

fn is_dangerous_svg_link_value(raw_value: &str) -> bool {
    let normalized = normalized_url(raw_value);

    if normalized.is_empty() || normalized.starts_with('#') {
        return false;
    }
    if normalized.starts_with("//")
        || is_script_url(raw_value)
        || normalized.starts_with("data:text/html")
        || normalized.starts_with("data:image/svg")
        || normalized.starts_with("http:")
        || normalized.starts_with("https:")
        || normalized.starts_with("file:")
        || normalized.starts_with("blob:")
    {
        return true;
    }
    // Fail closed on any other URI scheme except safe raster `data:image/*`.
    if let Some(colon_idx) = normalized.find(':') {
        let before = &normalized[..colon_idx];
        if !before.contains('/') && !before.contains('?') && !before.contains('#') {
            return !(normalized.starts_with("data:image/png;")
                || normalized.starts_with("data:image/jpeg;")
                || normalized.starts_with("data:image/jpg;")
                || normalized.starts_with("data:image/gif;")
                || normalized.starts_with("data:image/webp;"));
        }
    }
    false
}

/// Decodes numeric (`&#106;`, `&#x6a;`) and common named HTML character references
/// (including optional semicolon for legacy HTML5 compatibility) in linear time.
fn decode_html_entities(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some((decoded, consumed)) = decode_entity_at(&input[i..])
        {
            out.push(decoded);
            i += consumed;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_entity_at(slice: &str) -> Option<(char, usize)> {
    let rest = slice.strip_prefix('&')?;
    if let Some(num_rest) = rest.strip_prefix('#') {
        let (is_hex, digits_start) = if let Some(h) = num_rest
            .strip_prefix('x')
            .or_else(|| num_rest.strip_prefix('X'))
        {
            (true, h)
        } else {
            (false, num_rest)
        };
        let digit_len = digits_start
            .bytes()
            .take_while(|b| {
                if is_hex {
                    b.is_ascii_hexdigit()
                } else {
                    b.is_ascii_digit()
                }
            })
            .count();
        if digit_len == 0 {
            return None;
        }
        let radix: u32 = if is_hex { 16 } else { 10 };
        let mut val: u32 = 0;
        for &b in &digits_start.as_bytes()[..digit_len] {
            let d = match b {
                b'0'..=b'9' => u32::from(b - b'0'),
                b'a'..=b'f' => u32::from(b - b'a' + 10),
                b'A'..=b'F' => u32::from(b - b'A' + 10),
                _ => 0,
            };
            val = val.saturating_mul(radix).saturating_add(d).min(0x11_0000);
        }
        let ch = if val == 0 {
            '\u{FFFD}'
        } else {
            char::from_u32(val).unwrap_or('\u{FFFD}')
        };
        let prefix_len = 2 + usize::from(is_hex);
        let semi = usize::from(digits_start.as_bytes().get(digit_len) == Some(&b';'));
        return Some((ch, prefix_len + digit_len + semi));
    }

    let name_len = rest
        .bytes()
        .take(16)
        .take_while(u8::is_ascii_alphanumeric)
        .count();
    if name_len == 0 {
        return None;
    }
    let name = &rest[..name_len];
    let has_semi = rest.as_bytes().get(name_len) == Some(&b';');
    let ch = match name.to_ascii_lowercase().as_str() {
        "colon" => ':',
        "tab" => '\t',
        "newline" => '\n',
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => return None,
    };
    Some((ch, 1 + name_len + usize::from(has_semi)))
}
