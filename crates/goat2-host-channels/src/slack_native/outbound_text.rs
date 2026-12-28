//! Model text on its way to Slack. A reply may mention people. It never pings a whole channel, and links only GOAT
//! opens show their title.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use crate::app_links::app_links_to_titles;

/// `<!channel>` and its like, also with the bracket or the mark escaped: Markdown would undo that.
static BROADCAST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(<|&lt;)(\\?!)(channel|here|everyone|group)(?-u:\b)").ok());
/// The same as a person types them, which Slack may link inside blocks. Mail addresses and paths are left alone.
static TYPED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)(^|[^A-Za-z0-9_.+/@-])@(channel|here|everyone)(?-u:\b)").ok()
});
/// An end that may still become a link, a mention or a broadcast.
static UNFINISHED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:\[(?:\\.|[^\]\[\\\n]|\[[^\]\[\n]*\]?)*\\?(?:\](?:\([^)\s]*)?)?",
        r"|<[^<>\s]*|&(?:lt?)?|&lt;[^\s&]*|@[a-z]*)$",
    ))
    .ok()
});
/// An end longer than this is prose with a stray bracket: it no longer waits.
const UNFINISHED_MAX: usize = 1_024;

/// `text` as Slack gets it, still Markdown. A zero-width space keeps a broadcast visible and dead.
pub(crate) fn outbound_text(text: &str) -> String {
    let text = app_links_to_titles(text);
    let text = replace(&text, &BROADCAST, "$1$2\u{200b}$3");
    replace(&text, &TYPED, "$1@\u{200b}$2").into_owned()
}

fn replace<'a>(text: &'a str, pattern: &Option<Regex>, with: &str) -> Cow<'a, str> {
    match pattern {
        Some(pattern) => pattern.replace_all(text, with),
        None => Cow::Borrowed(text),
    }
}

/// What a live stream appends next, and how far into `text` that reaches. Slack takes nothing back, so an unfinished
/// link or mention waits for the rest of it unless the message `ended`.
pub(crate) fn stream_piece(text: &str, sent: usize, ended: bool) -> Option<(String, usize)> {
    let left = text.get(sent..)?;
    let open = UNFINISHED
        .as_ref()
        .filter(|_| !ended)
        .and_then(|open| open.find(left))
        .filter(|open| open.len() <= UNFINISHED_MAX);
    let end = open.map_or(text.len(), |open| sent + open.start());
    if end <= sent {
        return None;
    }
    // Read from the start: whether a link is code depends on what came before.
    let (before, all) = (outbound_text(&text[..sent]), outbound_text(&text[..end]));
    let piece = match all.strip_prefix(before.as_str()) {
        Some(piece) => piece.to_owned(),
        None => outbound_text(&text[sent..end]),
    };
    Some((piece, end))
}

#[cfg(test)]
mod tests {
    use super::{outbound_text, stream_piece};

    #[test]
    fn broadcasts_are_dead_and_people_are_still_mentioned() {
        for (text, sent) in [
            (
                "<!channel> <!here|here>",
                "<!\u{200b}channel> <!\u{200b}here|here>",
            ),
            (
                "&lt;!everyone&gt; <\\!HERE>",
                "&lt;!\u{200b}everyone&gt; <\\!\u{200b}HERE>",
            ),
            ("[<!here](goat-thread://v1/x)>", "<!\u{200b}here>"),
            (
                "@channel\n@here에 (@everyone)",
                "@\u{200b}channel\n@\u{200b}here에 (@\u{200b}everyone)",
            ),
            (
                "ops@channel.io https://x.test/@here @hereafter",
                "ops@channel.io https://x.test/@here @hereafter",
            ),
            ("<@U0PERSON001> <#C0123>", "<@U0PERSON001> <#C0123>"),
        ] {
            assert_eq!(outbound_text(text), sent);
        }
    }

    /// Streams `parts` one by one, as the watcher does.
    fn stream(parts: &[&str]) -> Vec<String> {
        let (mut text, mut sent, mut out) = (String::new(), 0, Vec::new());
        for (index, part) in parts.iter().enumerate() {
            text.push_str(part);
            if let Some((piece, end)) = stream_piece(&text, sent, index + 1 == parts.len()) {
                out.push(piece);
                sent = end;
            }
        }
        assert_eq!(sent, text.len(), "nothing is lost");
        out
    }

    #[test]
    fn a_stream_waits_for_the_end_of_a_link_or_a_mention() {
        assert_eq!(
            stream(&["See [the ", "build](goat-thr", "ead://v1/x) now"]),
            ["See ", "the build now"]
        );
        assert_eq!(
            stream(&["Hi <@U0", "123> and @he", "re."]),
            ["Hi ", "<@U0123> and ", "@\u{200b}here."]
        );
        assert_eq!(
            stream(&["a <", "!cha", "nnel>"]),
            ["a ", "<!\u{200b}channel>"]
        );
        assert_eq!(
            stream(&["- [x] done", " and [a](https://x.test)"]),
            ["- [x] done", " and [a](https://x.test)"]
        );
        // The message may end on one.
        assert_eq!(
            stream(&["see [a", "", " <!here"]),
            ["see ", "[a <!\u{200b}here"]
        );
        let stray = format!("[{}", "a".repeat(2_000));
        assert_eq!(stream(&[&stray, "."]), [stray.as_str(), "."]);
    }

    #[test]
    fn a_link_in_streamed_code_stays_as_written() {
        let link = "[a](goat-thread://v1/x)";
        assert_eq!(
            stream(&["```md\n", link, "\n```\n", link]),
            ["```md\n", link, "\n```\n", "a"]
        );
    }
}
