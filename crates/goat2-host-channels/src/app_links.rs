//! Links only GOAT opens (`goat-thread://`, `goat-artifact://`, ...), as a chat app can show them: by their title. No chat app
//! opens these addresses, and most print the raw `[title](address)` instead.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

/// Code comes first and has no title group, so a link inside it stays as written. An open fence runs to the end.
static LINK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?s:```.*?(?:```|\z))|(?ms:^ {0,3}~~~.*?(?:^ {0,3}~~~|\z))|`[^`\n]+`",
        r"|\[((?:\\.|[^\]\[\\\n]|\[[^\]\[\n]*\])+)\]\((?:goat|t3)-[a-z]+://[^)\s]*\)",
    ))
    .ok()
});

/// Replaces every Markdown link to a GOAT address outside code with its title.
pub(crate) fn app_links_to_titles(text: &str) -> Cow<'_, str> {
    let Some(link) = LINK.as_ref() else {
        return Cow::Borrowed(text);
    };
    link.replace_all(text, |found: &Captures<'_>| {
        let title = found.get(1).map(|title| title.as_str());
        title
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(&found[0])
            .to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::app_links_to_titles;

    #[test]
    fn a_goat_link_becomes_its_title_and_everything_else_stays() {
        for (text, shown) in [
            (
                "완료![빌드](goat-thread://v1/thr_1)입니다",
                "완료!빌드입니다",
            ),
            (
                "[[Lane] a](goat-thread://v1/x) and [b](goat-artifact://v1/y?host=z)",
                "[Lane] a and b",
            ),
            ("**[c](t3-thread://v1/x)**", "**c**"),
            ("[PR](https://x.test/1)", "[PR](https://x.test/1)"),
            ("`[a](goat-thread://v1/x)`", "`[a](goat-thread://v1/x)`"),
            (
                "```md\n[a](goat-thread://v1/x)\n```\n[b](goat-thread://v1/x)",
                "```md\n[a](goat-thread://v1/x)\n```\nb",
            ),
            (
                "~~~\n[a](goat-thread://v1/x)\n~~~\n[b](goat-thread://v1/x)",
                "~~~\n[a](goat-thread://v1/x)\n~~~\nb",
            ),
            ("[ ](goat-thread://v1/x)", "[ ](goat-thread://v1/x)"),
        ] {
            assert_eq!(app_links_to_titles(text), shown);
        }
    }
}
