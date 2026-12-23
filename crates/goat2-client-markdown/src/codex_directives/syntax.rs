//! The directive grammar of micromark-extension-directive 4 and the attribute values of mdast-util-directive 3
//! (character references as parse-entities 4 reads them in attributes), for a fixed set of names.

use crate::entities::html_entity;
use crate::inline::is_unicode_punct;

/// JavaScript's `\s` (also what `String.prototype.trim` removes).
pub(crate) fn is_js_space(c: char) -> bool {
    c == '\u{FEFF}' || (c.is_whitespace() && c != '\u{85}')
}

pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// Attributes in source order. A name may repeat: the last one counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Attributes(Vec<(String, String)>);

impl Attributes {
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// What follows a directive's name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DirectiveTail {
    /// Between the brackets.
    pub label: Option<(usize, usize)>,
    pub attributes: Attributes,
    pub end: usize,
}

/// `[label]{attributes}` after the name that ends at `at`, both optional. None when the name goes on, or when
/// a `:` follows it. `one_line`: a leaf directive, which cannot continue on the next line.
pub(crate) fn directive_tail(t: &str, at: usize, one_line: bool) -> Option<DirectiveTail> {
    let next = t[at..].chars().next();
    if next.is_some_and(|c| c == ':' || !ends_word(c, "")) {
        return None;
    }
    let mut tail = DirectiveTail {
        end: at,
        ..DirectiveTail::default()
    };
    if next == Some('[')
        && let Some(close) = label_close(t.as_bytes(), at, one_line)
    {
        tail.label = Some((at + 1, close));
        tail.end = close + 1;
    }
    if t.as_bytes().get(tail.end) == Some(&b'{')
        && let Some((attributes, end)) = attributes(t, tail.end, one_line)
    {
        tail.attributes = attributes;
        tail.end = end;
    }
    Some(tail)
}

/// The names end at whitespace and punctuation other than `-`, `_` and `also`.
fn ends_word(c: char, also: &str) -> bool {
    is_js_space(c) || (is_unicode_punct(c) && !matches!(c, '-' | '_') && !also.contains(c))
}

/// The `]` of the label that opens at `at`. Brackets inside balance, at most 32 deep.
fn label_close(b: &[u8], at: usize, one_line: bool) -> Option<usize> {
    let mut depth = 0usize;
    let mut escapes = 0usize;
    let mut i = at + 1;
    loop {
        match *b.get(i)? {
            _ if escapes > 999 => return None,
            b']' if depth == 0 => return Some(i),
            b']' => depth -= 1,
            b'[' => {
                depth += 1;
                if depth > 32 {
                    return None;
                }
            }
            b'\n' | b'\r' if one_line => return None,
            b'\\' if matches!(b.get(i + 1), Some(b'[' | b'\\' | b']')) => {
                escapes += 1;
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
}

/// The attributes in the braces that open at `at`, and the end.
fn attributes(t: &str, at: usize, one_line: bool) -> Option<(Attributes, usize)> {
    let b = t.as_bytes();
    let is_eol = |i: usize| matches!(b.get(i), Some(b'\n' | b'\r'));
    let is_blank = |i: usize| matches!(b.get(i), Some(b' ' | b'\t')) || (!one_line && is_eol(i));
    let skip_blank = |mut i: usize| {
        while is_blank(i) {
            i += 1;
        }
        i
    };
    let ends_value = |i: usize| matches!(b.get(i), Some(b'}' | b' ' | b'\t' | b'\n' | b'\r'));
    let mut out = Vec::new();
    let mut i = at + 1;
    loop {
        i = skip_blank(i);
        let c = t[i..].chars().next()?;
        if matches!(c, '#' | '.') {
            // `#id` and `.class` carry nothing the Codex directives use.
            i += 1;
            let from = i;
            while !ends_value(i) && !matches!(b.get(i), Some(b'#' | b'.')) {
                if matches!(b.get(i)?, b'"' | b'\'' | b'<' | b'=' | b'>' | b'`') {
                    return None;
                }
                i += 1;
            }
            if i == from {
                return None;
            }
            continue;
        }
        if ends_word(c, "") {
            return (c == '}').then_some((Attributes(out), i + 1));
        }
        let from = i;
        i += t[i..].find(|c| ends_word(c, ".:")).unwrap_or(t.len() - i);
        let name = t[from..i].to_string();
        i = skip_blank(i);
        if b.get(i) != Some(&b'=') {
            out.push((name, String::new()));
            continue;
        }
        i = skip_blank(i + 1);
        let value = match *b.get(i)? {
            b'<' | b'=' | b'>' | b'`' | b'}' | b'\n' | b'\r' => return None,
            quote @ (b'"' | b'\'') => {
                let from = i + 1;
                i = from;
                while *b.get(i)? != quote {
                    if one_line && is_eol(i) {
                        return None;
                    }
                    i += 1;
                }
                i += 1;
                if !ends_value(i) {
                    return None;
                }
                &t[from..i - 1]
            }
            _ => {
                let from = i;
                // The first character is part of the value whatever it is.
                i += t[i..].chars().next().map_or(0, char::len_utf8);
                while !ends_value(i) {
                    if matches!(b.get(i)?, b'"' | b'\'' | b'<' | b'=' | b'>' | b'`') {
                        return None;
                    }
                    i += 1;
                }
                &t[from..i]
            }
        };
        out.push((name, decode_attribute(value)));
    }
}

/// Named references that also work without their semicolon.
const LEGACY_NAMES: [&str; 106] = [
    "AElig", "AMP", "Aacute", "Acirc", "Agrave", "Aring", "Atilde", "Auml", "COPY", "Ccedil",
    "ETH", "Eacute", "Ecirc", "Egrave", "Euml", "GT", "Iacute", "Icirc", "Igrave", "Iuml", "LT",
    "Ntilde", "Oacute", "Ocirc", "Ograve", "Oslash", "Otilde", "Ouml", "QUOT", "REG", "THORN",
    "Uacute", "Ucirc", "Ugrave", "Uuml", "Yacute", "aacute", "acirc", "acute", "aelig", "agrave",
    "amp", "aring", "atilde", "auml", "brvbar", "ccedil", "cedil", "cent", "copy", "curren", "deg",
    "divide", "eacute", "ecirc", "egrave", "eth", "euml", "frac12", "frac14", "frac34", "gt",
    "iacute", "icirc", "iexcl", "igrave", "iquest", "iuml", "laquo", "lt", "macr", "micro",
    "middot", "nbsp", "not", "ntilde", "oacute", "ocirc", "ograve", "ordf", "ordm", "oslash",
    "otilde", "ouml", "para", "plusmn", "pound", "quot", "raquo", "reg", "sect", "shy", "sup1",
    "sup2", "sup3", "szlig", "thorn", "times", "uacute", "ucirc", "ugrave", "uml", "uuml",
    "yacute", "yen", "yuml",
];
const LONGEST_LEGACY_NAME: usize = 6;

/// The Windows-1252 meanings HTML gives to references into the C1 control range (128..=159).
const C1: [Option<char>; 32] = [
    Some('€'),
    None,
    Some('‚'),
    Some('ƒ'),
    Some('„'),
    Some('…'),
    Some('†'),
    Some('‡'),
    Some('ˆ'),
    Some('‰'),
    Some('Š'),
    Some('‹'),
    Some('Œ'),
    None,
    Some('Ž'),
    None,
    None,
    Some('‘'),
    Some('’'),
    Some('“'),
    Some('”'),
    Some('•'),
    Some('–'),
    Some('—'),
    Some('˜'),
    Some('™'),
    Some('š'),
    Some('›'),
    Some('œ'),
    None,
    Some('ž'),
    Some('Ÿ'),
];

fn decode_attribute(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let used = reference(rest, &mut out);
        if used == 0 {
            out.push('&');
        }
        rest = &rest[used.max(1)..];
    }
    out.push_str(rest);
    if out.contains('\0') {
        out = out.replace('\0', "\u{FFFD}");
    }
    out
}

/// Decodes the reference at the start of `s` (a `&`) into `out`: the bytes used, 0 when it is plain text.
fn reference(s: &str, out: &mut String) -> usize {
    let b = s.as_bytes();
    if b.get(1) == Some(&b'#') {
        let hex = matches!(b.get(2), Some(b'x' | b'X'));
        let from = 2 + usize::from(hex);
        let radix = if hex { 16 } else { 10 };
        let digits = b[from..]
            .iter()
            .take_while(|&&c| (c as char).is_digit(radix))
            .count();
        if digits == 0 {
            return 0;
        }
        let to = from + digits;
        let code = u32::from_str_radix(&s[from..to], radix).unwrap_or(u32::MAX);
        out.push(match code {
            0 => '\u{FFFD}',
            128..=159 => C1[code as usize - 128]
                .or(char::from_u32(code))
                .unwrap_or('\u{FFFD}'),
            _ => char::from_u32(code).unwrap_or('\u{FFFD}'),
        });
        return to + usize::from(b.get(to) == Some(&b';'));
    }
    let len = b[1..]
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    let name = &s[1..1 + len];
    if b.get(1 + len) == Some(&b';')
        && let Some(decoded) = html_entity(name)
    {
        out.push_str(decoded);
        return len + 2;
    }
    let legacy = (1..=len.min(LONGEST_LEGACY_NAME))
        .rev()
        .find(|&end| LEGACY_NAMES.binary_search(&&name[..end]).is_ok());
    match legacy {
        // In an attribute, `&copy=` and `&copyright` are text.
        Some(end)
            if !b
                .get(1 + end)
                .is_some_and(|c| *c == b'=' || c.is_ascii_alphanumeric()) =>
        {
            out.push_str(html_entity(&name[..end]).unwrap_or_default());
            end + 1
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_names_are_sorted_and_known() {
        assert!(LEGACY_NAMES.is_sorted());
        for name in LEGACY_NAMES {
            assert!(html_entity(name).is_some(), "{name}");
            assert!(name.len() <= LONGEST_LEGACY_NAME, "{name}");
        }
    }

    #[test]
    fn attribute_references() {
        for (value, want) in [
            ("a&amp;copy;", "a&copy;"),
            ("&copy", "©"),
            ("&copy.", "©."),
            ("&copy=1", "&copy=1"),
            ("&copyright", "&copyright"),
            ("&notit;", "&notit;"),
            ("&CounterClockwiseContourIntegral;", "∳"),
            ("&#65;&#x42;&#67", "ABC"),
            (
                "&#0;&#128;&#xD800;&#99999999999;",
                "\u{FFFD}€\u{FFFD}\u{FFFD}",
            ),
            ("&#;&#x;& &", "&#;&#x;& &"),
            ("&bsol;&NewLine;&Tab;", "\\\n\t"),
        ] {
            assert_eq!(decode_attribute(value), want, "{value}");
        }
    }

    #[test]
    fn attribute_syntax() {
        let read = |s: &str| directive_tail(s, 0, false).map(|tail| (tail.attributes.0, tail.end));
        let pairs = |list: &[(&str, &str)]| {
            list.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<Vec<_>>()
        };
        for (source, want, end) in [
            (
                "{a=b c='d e' f}",
                pairs(&[("a", "b"), ("c", "d e"), ("f", "")]),
                15,
            ),
            ("{ #x.y a = \"1\n 2\" }", pairs(&[("a", "1\n 2")]), 19),
            ("{a.b:c-d_e=1}", pairs(&[("a.b:c-d_e", "1")]), 13),
            ("{a=\"1\"b=2}", vec![], 0),
            ("{a=}", vec![], 0),
            ("{a='1", vec![], 0),
            ("[x]{a=1}", pairs(&[("a", "1")]), 8),
            ("[x{a=1}", vec![], 0),
        ] {
            assert_eq!(read(source), Some((want, end)), "{source}");
        }
        assert_eq!(read(":a"), None);
        assert_eq!(read("-a"), None);
        assert_eq!(
            directive_tail("{a='1\n'}", 0, true).map(|tail| tail.end),
            Some(0)
        );
    }
}
