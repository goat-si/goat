//! Makes tool-call markup inside untrusted output inert.
//!
//! A web page or a file can hold text that looks like a model's own tool call. The first character of
//! such a tag is replaced, so it reads the same to a person and no longer parses as a call. In JSON
//! the character is written as its escape instead: the parsed value stays exactly equal.

use std::borrow::Cow;

use serde::de::IgnoredAny;

/// Tag names models use for tool calls and their results.
const TAGS: [&str; 11] = [
    "function_calls",
    "function_call",
    "function_results",
    "function_result",
    "invoke",
    "parameter",
    "tool_calls",
    "tool_call",
    "tool_use",
    "tool_result",
    "tool_response",
];
const PREFIX: &str = "antml:";

fn starts_with(text: &[u8], word: &str) -> bool {
    text.get(..word.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(word.as_bytes()))
}

/// Whether `rest`, which starts at `<` or `[`, opens or closes tool markup.
fn is_markup(rest: &[u8]) -> bool {
    if rest[0] == b'[' {
        return starts_with(&rest[1..], "TOOL_CALLS]");
    }
    let mut tag = &rest[1..];
    if let Some(token) = tag.strip_prefix(b"|") {
        return starts_with(token, "tool") || starts_with(token, "/tool");
    }
    // JSON may write the slash of an end tag as "\/".
    tag = tag.strip_prefix(b"\\").unwrap_or(tag);
    tag = tag.strip_prefix(b"/").unwrap_or(tag);
    if starts_with(tag, PREFIX) || starts_with(tag, "function=") {
        return true;
    }
    TAGS.iter().any(|name| {
        starts_with(tag, name)
            && tag
                .get(name.len())
                .is_none_or(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    })
}

fn replace<'a>(text: &'a str, less: &str, bracket: &str) -> Cow<'a, str> {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    for (at, byte) in bytes.iter().enumerate() {
        if matches!(byte, b'<' | b'[') && is_markup(&bytes[at..]) {
            out.push_str(&text[copied..at]);
            out.push_str(if *byte == b'<' { less } else { bracket });
            copied = at + 1;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// `text` with the first character of every tool tag replaced by a look-alike.
pub fn defuse_tool_markup(text: &str) -> Cow<'_, str> {
    replace(text, "\u{2039}", "\u{ff3b}")
}

/// The same for text that is JSON: only the spelling changes, never a parsed value.
pub fn defuse_tool_markup_json(json: &str) -> Cow<'_, str> {
    replace(json, "\\u003c", "\\u005b")
}

/// For output whose shape is not known: a JSON value at the start keeps its exact value, and any text
/// after it (a saved answer with its long texts below) uses the visible form.
pub fn defuse_untrusted_output(text: &str) -> Cow<'_, str> {
    let plain = defuse_tool_markup(text);
    if matches!(plain, Cow::Borrowed(_)) {
        return plain;
    }
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<IgnoredAny>();
    match values.next() {
        Some(Ok(_)) => {
            let (json, rest) = text.split_at(values.byte_offset());
            Cow::Owned(defuse_tool_markup_json(json).into_owned() + &defuse_tool_markup(rest))
        }
        _ => plain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn every_kind_of_tool_tag_is_broken_and_stays_readable() {
        for tag in [
            "<invoke name=\"x\">",
            "</invoke>",
            "<INVOKE>",
            "<function_calls>",
            "<parameter name=\"a\">",
            "<tool_call>",
            "</tool_result>",
            "<function=run>",
            "<|tool_call_begin|>",
            "<|/tool_calls|>",
            concat!("<", "antml", ":x>"),
            concat!("</", "antml", ":invoke>"),
            "[TOOL_CALLS]",
        ] {
            let text = format!("before {tag} after");
            let out = defuse_tool_markup(&text);
            assert!(!out.contains(tag), "{out}");
            assert!(out.contains(&tag[1..]), "{out}");
            assert_eq!(out.chars().count(), text.chars().count());
            assert_eq!(defuse_tool_markup(&out), out, "stable");
        }
    }

    #[test]
    fn other_text_is_returned_as_it_is() {
        for text in [
            "",
            "a < b && c > d",
            "Vec<Parameters>",
            "<invoker>",
            "<parameter-list>",
            "<div class=\"tool_use\">",
            "[tool]",
            "<",
            "한국어 <b>",
        ] {
            assert!(
                matches!(defuse_untrusted_output(text), Cow::Borrowed(t) if t == text),
                "{text}"
            );
        }
    }

    #[test]
    fn json_keeps_its_exact_value() {
        let value =
            json!({"<invoke>": ["a <invoke name=\"x\">", "\\<tool_call>", "[TOOL_CALLS]"], "n": 1});
        for text in [
            value.to_string(),
            serde_json::to_string_pretty(&value).unwrap(),
        ] {
            let out = defuse_untrusted_output(&text);
            assert!(
                !out.contains("<invoke") && !out.contains("<tool_call"),
                "{out}"
            );
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), value);
        }
    }

    #[test]
    fn a_saved_answer_keeps_its_json_and_shows_the_rest() {
        let text = "{\"a\": \"<tool_call>\"}\n\n--- /b ---\n<invoke name=\"x\">";
        let out = defuse_untrusted_output(text);
        let (json, rest) = out.split_once("\n\n").unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(json).unwrap(),
            json!({"a": "<tool_call>"})
        );
        assert!(!json.contains('<'), "{json}");
        assert_eq!(rest, "--- /b ---\n\u{2039}invoke name=\"x\">");
    }
}
