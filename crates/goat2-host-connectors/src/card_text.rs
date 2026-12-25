//! The text of a mail on its approval card.

use crate::policy::EffectiveEmailPayload;

const MAX_PREVIEW_CHARS: usize = 600;

/// The beginning of the mail as plain text. It says so when there is more.
pub(crate) fn body_preview(mail: &EffectiveEmailPayload) -> String {
    let text = if mail.body_text_full.is_empty() {
        html_to_text(&mail.body_html_full)
    } else {
        mail.body_text_full.clone()
    };
    let more = text.chars().count().saturating_sub(MAX_PREVIEW_CHARS);
    if more == 0 {
        return text;
    }
    let shown: String = text.chars().take(MAX_PREVIEW_CHARS).collect();
    format!("{shown}\n[... {more} more characters. Open the draft to read all of it.]")
}

/// The text of an HTML mail with the address behind each link. Text a mail program would hide is kept, because whoever
/// receives the mail can find it.
fn html_to_text(html: &str) -> String {
    let mut out = String::new();
    let mut links: Vec<String> = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        push_text(&mut out, &rest[..at]);
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        // A browser reads "<" as text unless a tag follows, and so does this: what a reader sees must be on the card.
        let opens = rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c));
        let Some(end) = tag_end(rest).filter(|_| opens) else {
            out.push('<');
            rest = &rest[1..];
            continue;
        };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let name: String = tag
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match name.as_str() {
            "script" | "style" => {
                let close = format!("</{name}");
                rest = find_ignoring_case(rest, &close).map_or("", |at| &rest[at..]);
            }
            "a" => links.push(attribute(tag, "href").unwrap_or_default()),
            "/a" => {
                if let Some(link) = links.pop().filter(|l| !l.is_empty()) {
                    out.push_str(&format!(" ({link})"));
                }
            }
            "br" | "br/" | "p" | "/p" | "div" | "/div" | "tr" | "/tr" | "li" | "/li" | "h1"
            | "/h1" | "h2" | "/h2" | "h3" | "/h3" | "table" | "/table" | "blockquote"
            | "/blockquote"
                if !out.is_empty() && !out.ends_with('\n') =>
            {
                out.push('\n');
            }
            _ => {}
        }
    }
    push_text(&mut out, rest);
    out.trim().to_owned()
}

/// Where the tag at the start of `html` ends. A `>` inside a quoted attribute does not end it.
fn tag_end(html: &str) -> Option<usize> {
    let mut quote = None;
    for (at, c) in html.char_indices().skip(1) {
        match (quote, c) {
            (None, '>') => return Some(at),
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            _ => {}
        }
    }
    None
}

fn find_ignoring_case(text: &str, ascii: &str) -> Option<usize> {
    text.as_bytes()
        .windows(ascii.len())
        .position(|w| w.eq_ignore_ascii_case(ascii.as_bytes()))
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(found) = find_ignoring_case(&tag[from..], name) {
        let at = from + found;
        from = at + name.len();
        let starts =
            tag[..at].ends_with(|c: char| c.is_ascii_whitespace() || c == '"' || c == '\'');
        let Some(value) = tag[from..].trim_start().strip_prefix('=') else {
            continue;
        };
        if !starts {
            continue;
        }
        let value = value.trim_start();
        let value = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => value[1..].split(quote).next(),
            _ => value.split_ascii_whitespace().next(),
        };
        return value.map(unescaped);
    }
    None
}

/// Adds text the way a mail program sets it: runs of white space are one space.
fn push_text(out: &mut String, raw: &str) {
    for c in unescaped(raw).chars() {
        if !c.is_whitespace() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with(char::is_whitespace) {
            out.push(' ');
        }
    }
}

fn unescaped(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = rest
            .char_indices()
            .take(12)
            .find(|(_, c)| *c == ';')
            .and_then(|(end, _)| entity(&rest[1..end]).map(|c| (c, end)));
        match known {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(text: &str, html: &str) -> EffectiveEmailPayload {
        EffectiveEmailPayload {
            account_id: String::new(),
            connector_id: String::new(),
            action: String::new(),
            from_label: String::new(),
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: String::new(),
            body_text_full: text.to_owned(),
            body_html_full: html.to_owned(),
            attachments: Vec::new(),
            draft_id: None,
            resolved_draft_canonical_digest: None,
            policy_version: 0,
        }
    }

    #[test]
    fn markup_cannot_push_the_words_off_the_card() {
        let html = format!(
            "<html><head><style>{}</style></head><!-- {} --><body><p title=\"a>b\">Send  the\nmoney</p>\
             <div style=\"display:none\">now &amp; here</div><a class=x href='https://pay.example/?a=1&amp;b=2'>portal</a></body></html>",
            "p{}".repeat(900),
            "x".repeat(900)
        );
        assert_eq!(
            body_preview(&mail("", &html)),
            "Send the money\nnow & here\nportal (https://pay.example/?a=1&b=2)"
        );
    }

    #[test]
    fn a_cut_is_shown() {
        assert_eq!(body_preview(&mail("short", "<p>other</p>")), "short");
        let long = body_preview(&mail(&"é".repeat(700), ""));
        assert!(long.starts_with(&"é".repeat(600)) && long.contains("100 more characters"));
    }

    #[test]
    fn broken_markup_is_shown_and_never_panics() {
        for (html, text) in [
            ("a < b", "a < b"),
            ("a < hidden words > b", "a < hidden words > b"),
            ("<", "<"),
            ("<a href=", "<a href="),
            ("<a href>x</a>", "x"),
            ("&#x41;&#0065;&bogus;&", "AA&bogus;&"),
            ("<style>gone", ""),
            ("<!-- gone", ""),
            (
                "\u{fc}<b>\u{fc}</b>&\u{fc}\u{fc}\u{fc}\u{fc}\u{fc}\u{fc}\u{fc};",
                "\u{fc}\u{fc}&\u{fc}\u{fc}\u{fc}\u{fc}\u{fc}\u{fc}\u{fc};",
            ),
        ] {
            assert_eq!(html_to_text(html), text, "{html}");
        }
    }
}
