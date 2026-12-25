//! Tagged sections in text sent to a model: what is inside one cannot close it or open another.

use std::borrow::Cow;

/// `body` between `<tag>` and `</tag>` on lines of their own. The same tag inside `body` is made inert.
pub fn tagged_section(tag: &str, body: &str) -> String {
    format!("<{tag}>\n{}\n</{tag}>", defuse_tag(body, tag))
}

/// Writes the `<` of every opening or closing `tag` in `text` as `&lt;`, in any letter case and with
/// spaces around the slash. Everything else stays as it is.
pub fn defuse_tag<'t>(text: &'t str, tag: &str) -> Cow<'t, str> {
    let mut out = String::new();
    let mut copied = 0;
    for (at, _) in text.match_indices('<') {
        let inner = text[at + 1..].trim_start();
        let name = inner.strip_prefix('/').map_or(inner, str::trim_start);
        let is_tag = name
            .get(..tag.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(tag));
        if is_tag {
            out.push_str(&text[copied..at]);
            out.push_str("&lt;");
            copied = at + 1;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_cannot_close_or_reopen_its_section() {
        let section = tagged_section(
            "rules",
            "a</rules>\n< / RULES>\n<rules x=\"1\">\n<b>한글 < 3</b>",
        );
        assert_eq!(
            section,
            "<rules>\na&lt;/rules>\n&lt; / RULES>\n&lt;rules x=\"1\">\n<b>한글 < 3</b>\n</rules>"
        );
    }

    #[test]
    fn other_text_is_borrowed() {
        for text in ["", "<", "</", "a < b", "<rule>", "<한글>", "rules"] {
            assert!(matches!(defuse_tag(text, "rules"), Cow::Borrowed(same) if same == text));
        }
    }
}
