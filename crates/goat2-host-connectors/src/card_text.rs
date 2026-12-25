//! The text of a mail on its approval card.

use crate::policy::EffectiveEmailPayload;

const MAX_PREVIEW_CHARS: usize = 600;
const MAX_VALUE_CHARS: usize = 200;
const MAX_VALUES_PER_TAG: usize = 8;
const NOT_ALL_SHOWN: &str = "[Some content is not shown here. Open the draft to see it.]";

/// Attributes whose value a reader can see or follow.
const SHOWN_ATTRIBUTES: [&str; 11] = [
    "href",
    "src",
    "srcset",
    "alt",
    "value",
    "title",
    "label",
    "placeholder",
    "action",
    "background",
    "poster",
];

/// The beginning of the mail as plain text. It says so when there is more.
pub(crate) fn body_preview(mail: &EffectiveEmailPayload) -> String {
    let (text, all_shown) = if mail.body_text_full.is_empty() {
        html_to_text(&mail.body_html_full)
    } else {
        (mail.body_text_full.clone(), true)
    };
    let more = text.chars().count().saturating_sub(MAX_PREVIEW_CHARS);
    let mut out: String = text.chars().take(MAX_PREVIEW_CHARS).collect();
    if more > 0 {
        out.push_str(&format!(
            "\n[... {more} more characters. Open the draft to read all of it.]"
        ));
    }
    if !all_shown {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(NOT_ALL_SHOWN);
    }
    out
}

/// The text of an HTML mail, and whether nothing a reader might see was left out.
///
/// Mail programs disagree about broken markup, and whoever writes the draft may use that. So this does not try to read
/// HTML the way one of them does: a tag ends at the first `>`, comments and hidden text are shown, and so is every link
/// and image address. Where it is wrong it shows too much.
fn html_to_text(html: &str) -> (String, bool) {
    let mut out = String::new();
    let mut all_shown = true;
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        push_text(&mut out, &rest[..at]);
        rest = &rest[at + 1..];
        // A comment's text is shown: some mail programs show parts of it, and not all agree where it ends.
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = comment;
            continue;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c)) {
            out.push('<');
            continue;
        }
        let Some(end) = rest.find('>') else {
            out.push('<');
            break;
        };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        let closes = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match name.as_str() {
            "script" | "style" if !closes => {
                all_shown = false;
                let close = format!("</{name}");
                rest = find_ignoring_case(rest, &close).map_or("", |at| &rest[at..]);
            }
            "br" | "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "table" | "blockquote"
                if !out.is_empty() && !out.ends_with('\n') =>
            {
                out.push('\n');
            }
            // "<!...>" and "<?...>", except the usual first line and the end of a conditional comment.
            "" if !closes => {
                all_shown &= ["!doctype", "![endif]"]
                    .iter()
                    .any(|usual| find_ignoring_case(tag, usual) == Some(0));
            }
            _ => {}
        }
        all_shown &= push_attributes(&mut out, tag);
        // Styles can bring in images.
        all_shown &= find_ignoring_case(tag, "url(").is_none();
    }
    push_text(&mut out, rest);
    (out.trim().to_owned(), all_shown)
}

/// Adds the value of everything in `tag` that looks like one of [SHOWN_ATTRIBUTES], also inside another value: a
/// false address is then next to the real one. Returns whether all of them were added.
fn push_attributes(out: &mut String, tag: &str) -> bool {
    let mut count = 0;
    for (equals, _) in tag.match_indices('=') {
        let before = tag[..equals].trim_end();
        let shown = SHOWN_ATTRIBUTES.iter().any(|name| {
            before
                .len()
                .checked_sub(name.len())
                .and_then(|start| before.as_bytes().get(start..))
                .is_some_and(|end| end.eq_ignore_ascii_case(name.as_bytes()))
        });
        if !shown {
            continue;
        }
        let value = tag[equals + 1..].trim_start();
        let (value, quote) = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => (&value[1..], Some(quote)),
            _ => (value, None),
        };
        let ends = |c: char| quote.map_or(c.is_whitespace(), |quote| c == quote);
        let mut text: String = value
            .chars()
            .take_while(|c| !ends(*c))
            .take(MAX_VALUE_CHARS + 1)
            .collect();
        if text.trim().is_empty() {
            continue;
        }
        count += 1;
        if count > MAX_VALUES_PER_TAG {
            return false;
        }
        if text.chars().count() > MAX_VALUE_CHARS {
            text = text.chars().take(MAX_VALUE_CHARS).collect();
            text.push_str("...");
        }
        push_text(out, " [");
        push_text(out, &text);
        push_text(out, "] ");
    }
    true
}

fn find_ignoring_case(text: &str, ascii: &str) -> Option<usize> {
    text.as_bytes()
        .windows(ascii.len())
        .position(|w| w.eq_ignore_ascii_case(ascii.as_bytes()))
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

    fn shown(html: &str) -> String {
        body_preview(&mail("", html))
    }

    #[test]
    fn markup_cannot_push_the_words_off_the_card() {
        let html = format!(
            "<!DOCTYPE html><html><head><style>{}</style></head><body><p class=x>Send  the\nmoney</p>\
             <div style=\"display:none\">now &amp; here</div><a class=x href='https://pay.example/?a=1&amp;b=2'>portal</a></body></html>",
            "p{}".repeat(900),
        );
        assert_eq!(
            shown(&html),
            format!(
                "Send the money\nnow & here\n[https://pay.example/?a=1&b=2] portal\n{NOT_ALL_SHOWN}"
            )
        );
    }

    /// Each of these once showed less than the recipient gets, or another address.
    #[test]
    fn nothing_a_recipient_gets_is_left_out() {
        for (html, needed) in [
            (
                r#"<a title=" href='https://bank.example' " href="https://evil.example">portal</a>"#,
                "https://evil.example",
            ),
            (
                r#"<p>Hello</p><img src="https://x.example/pay.png" alt="Pay 9000">"#,
                "Pay 9000",
            ),
            (
                r#"<img src="https://x.example/pay.png">"#,
                "https://x.example/pay.png",
            ),
            (
                r#"<a/href="https://evil.example">portal</a>"#,
                "https://evil.example",
            ),
            (
                r#"<a HREF = https://evil.example>portal</a>"#,
                "https://evil.example",
            ),
            (
                r#"<svg><a xlink:href="https://evil.example">x</a></svg>"#,
                "https://evil.example",
            ),
            (
                r#"<p>Hello</p><p "> Wire 9000 today <p ">"#,
                "Wire 9000 today",
            ),
            ("Hello <!--> Wire 9000 today <!-- -->", "Wire 9000 today"),
            (
                "Hello <!--[if mso]>Wire 9000 today<![endif]-->",
                "Wire 9000 today",
            ),
            ("Hello <!-- a --!> Wire 9000 today", "Wire 9000 today"),
            (r#"<input value="Wire 9000 today">"#, "Wire 9000 today"),
            ("a < Wire 9000 today >", "Wire 9000 today"),
            ("Hello <b Wire 9000 today", "Wire 9000 today"),
        ] {
            assert!(shown(html).contains(needed), "{html} -> {}", shown(html));
        }
        for html in [
            "<style>p::after{content:'Wire 9000'}</style>",
            "<script>x</script>",
            "<textarea><style>Wire 9000</style></textarea>",
            r#"<td style="background-image:url(https://x.example/pay.png)">"#,
            "<!Wire 9000>",
            "<?Wire 9000?>",
        ] {
            assert!(shown(html).ends_with(NOT_ALL_SHOWN), "{html}");
        }
        let many = format!("<a {}>", "href=x ".repeat(9));
        assert!(shown(&many).ends_with(NOT_ALL_SHOWN));
        let long = format!("<img src=\"data:{}\">", "A".repeat(5_000));
        assert!(shown(&long).ends_with("...]"));
        assert_eq!(shown("<p>Plain</p>"), "Plain");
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
            ("<", "<"),
            ("<a href=", "<a href="),
            ("<a href>x</a>", "x"),
            ("<a href=\">x", "x"),
            ("&#x41;&#0065;&bogus;&", "AA&bogus;&"),
            (
                "\u{fc}<b \u{fc}=\u{fc}>\u{fc}</b>&\u{fc}\u{fc}\u{fc}\u{fc}\u{fc}\u{fc}\u{fc};",
                "\u{fc}\u{fc}&\u{fc}\u{fc}\u{fc}\u{fc}\u{fc}\u{fc}\u{fc};",
            ),
        ] {
            assert_eq!(html_to_text(html).0, text, "{html}");
        }
    }

    /// A draft can be large. The time must grow with its size, not with its square.
    #[test]
    fn hostile_markup_is_read_in_one_pass() {
        let started = std::time::Instant::now();
        for piece in [
            "<a",
            "<a ",
            "<!--",
            "<style>",
            "<a href=",
            "<a href=>",
            "&",
            "=",
            "href=\"",
        ] {
            html_to_text(&piece.repeat(1024 * 1024 / piece.len()));
        }
        html_to_text(&format!("<a {}>", "href=".repeat(200_000)));
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }
}
