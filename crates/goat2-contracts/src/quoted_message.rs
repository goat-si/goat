//! The message a person quotes with their own ("quote reply"), carried beside the text so that the
//! text stays exactly what the person wrote (docs/design/devlog/2026-12-25-quote-reply-ux.md).
//!
//! The host looks up the whole original by [QuotedMessage::message_id] when it delivers the input and
//! falls back to the stored excerpt. Every field but the excerpt is optional.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The host capability that says `send_input.quotedMessage` is understood. An older host refuses the
/// closed frame, so a client sends [fallback_text] to it.
pub const QUOTED_REPLY_CAPABILITY: &str = "quoted_reply/1";

/// Most characters (Unicode scalar values) of [QuotedMessage::excerpt], its ellipsis included.
pub const QUOTE_EXCERPT_MAX_CHARS: usize = 600;
/// Most characters of [QuotedMessage::selected_text].
pub const QUOTE_SELECTION_MAX_CHARS: usize = 8_000;
const QUOTE_LABEL_MAX_CHARS: usize = 200;
const QUOTE_ID_MAX_CHARS: usize = 256;

crate::open_enum! {
    /// Who wrote a quoted message.
    pub enum QuoteAuthorKind => QuoteAuthorKindKnown {
    Person => "person",
    Bot => "bot",
    Agent => "agent",
    }
}

/// A quoted message. Text limits count Unicode scalar values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuotedMessage {
    /// Plain text for the quote block, at most [QUOTE_EXCERPT_MAX_CHARS].
    pub excerpt: String,
    /// The host's own id of the original: an `inputId`, an assistant `messageId` or item `id`, or
    /// `notify:<seq>` for a `user.notified` line. Absent when the original can no longer be named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_id: Option<String>,
    /// The part the person selected, when they quoted a part. At most [QUOTE_SELECTION_MAX_CHARS].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub selected_text: Option<String>,
    /// The author's name when the message was quoted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub author_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub author_kind: Option<QuoteAuthorKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub author_bot_id: Option<String>,
    /// The thread the original is in, when it is not the thread this input goes to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_thread_id: Option<crate::ThreadId>,
    /// The machine [QuotedMessage::source_thread_id] is on, when it is not the receiving host. Thread
    /// ids are unique per machine only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_machine_id: Option<String>,
}

impl QuotedMessage {
    /// Checks the limits. The message names the field, never its content.
    pub fn validate(&self) -> Result<(), String> {
        check_text("excerpt", &self.excerpt, QUOTE_EXCERPT_MAX_CHARS)?;
        if let Some(text) = &self.selected_text {
            check_text("selectedText", text, QUOTE_SELECTION_MAX_CHARS)?;
        }
        check_line("messageId", self.message_id.as_deref(), QUOTE_ID_MAX_CHARS)?;
        check_line(
            "authorLabel",
            self.author_label.as_deref(),
            QUOTE_LABEL_MAX_CHARS,
        )?;
        check_line(
            "authorBotId",
            self.author_bot_id.as_deref(),
            QUOTE_ID_MAX_CHARS,
        )?;
        let thread = self.source_thread_id.as_ref().map(|id| id.as_str());
        check_line("sourceThreadId", thread, QUOTE_ID_MAX_CHARS)?;
        check_line(
            "sourceMachineId",
            self.source_machine_id.as_deref(),
            QUOTE_ID_MAX_CHARS,
        )
    }

    /// The text to show a model or an older client when only the stored words are available.
    pub fn stored_text(&self) -> &str {
        self.selected_text.as_deref().unwrap_or(&self.excerpt)
    }
}

/// White space as every client counts it: Rust's and JavaScript's sets differ in U+0085 and U+FEFF, and
/// neither is a space here.
pub fn is_quote_space(c: char) -> bool {
    c.is_whitespace() && c != '\u{85}'
}

fn check_text(field: &str, value: &str, max: usize) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("quotedMessage.{field} must be non-empty"));
    }
    if value.chars().count() > max {
        return Err(format!("quotedMessage.{field} exceeds {max} characters"));
    }
    if value
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(format!("quotedMessage.{field} contains control characters"));
    }
    Ok(())
}

fn check_line(field: &str, value: Option<&str>, max: usize) -> Result<(), String> {
    let Some(value) = value else { return Ok(()) };
    check_text(field, value, max)?;
    if value.contains(['\n', '\t']) {
        return Err(format!("quotedMessage.{field} contains control characters"));
    }
    Ok(())
}

/// Whether `text` is a slash command (`/goal pause`): a slash, an ASCII letter, then letters, digits,
/// `_`, `-` or `:` up to a space or the end. A path (`/tmp/a.log`) is not one. A command never carries
/// a quote, because everything after its name is its argument.
pub fn is_slash_command(text: &str) -> bool {
    let Some(rest) = text.trim_start_matches(is_quote_space).strip_prefix('/') else {
        return false;
    };
    let name = rest.split(is_quote_space).next().unwrap_or_default();
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':'))
}

/// `text` with the quote written above it as a Markdown block quote: what a host without
/// [QUOTED_REPLY_CAPABILITY] receives. Sender and dedupe use this one function, so a retry in the
/// other form is recognised as the same message.
pub fn fallback_text(quote: &QuotedMessage, text: &str) -> String {
    if is_slash_command(text) {
        return text.to_owned();
    }
    block_quote(quote.stored_text(), text)
}

/// `text` with the excerpt of its quote above it, for a transcript a model reads later. The whole
/// original is elsewhere in such a transcript or was given at delivery.
pub fn transcript_text(quote: Option<&QuotedMessage>, text: &str) -> String {
    match quote {
        Some(quote) if !is_slash_command(text) => block_quote(&quote.excerpt, text),
        _ => text.to_owned(),
    }
}

fn block_quote(source: &str, text: &str) -> String {
    let mut out = String::new();
    for line in source.trim_matches(is_quote_space).lines() {
        if line.chars().all(is_quote_space) {
            out.push_str(">\n");
        } else {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push('\n');
    out.push_str(text);
    out
}

/// The quote of a person's send: its limits checked, the chat it was typed in named when the message
/// went to another bot's chat, and none for a slash command (the engine gets no quote with one, so
/// the message must not show one).
pub fn admit_quote(
    quote: Option<Box<crate::QuotedMessage>>,
    text: &str,
    typed_in: &crate::ThreadId,
    goes_to: &crate::ThreadId,
) -> Result<Option<Box<crate::QuotedMessage>>, String> {
    let Some(mut quote) = quote.filter(|_| !crate::is_slash_command(text)) else {
        return Ok(None);
    };
    quote.validate()?;
    if typed_in != goes_to && quote.source_thread_id.is_none() {
        quote.source_thread_id = Some(typed_in.clone());
    }
    Ok(Some(quote))
}

/// For a peer without quoted_reply/1, which refuses the fields: the quote goes above the text.
pub fn write_quote_as_text(frame: &mut crate::ClientFrame) {
    match frame {
        crate::ClientFrame::SendInput {
            text,
            quoted_message,
            ..
        } => {
            if let Some(quote) = quoted_message.take() {
                *text = crate::fallback_text(&quote, text);
            }
        }
        crate::ClientFrame::RewindBranch {
            edited_input_id, ..
        } => *edited_input_id = None,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn quote(excerpt: &str) -> QuotedMessage {
        serde_json::from_value(json!({ "excerpt": excerpt })).unwrap()
    }

    #[test]
    fn a_quote_round_trips_and_omits_absent_fields() {
        assert_eq!(
            serde_json::to_value(quote("hi")).unwrap(),
            json!({ "excerpt": "hi" })
        );
        let full = json!({
            "excerpt": "표 요약", "messageId": "msg_1", "selectedText": "a\nb", "authorLabel": "GOAT",
            "authorKind": "bot", "authorBotId": "bot_1", "sourceThreadId": "thr_1", "sourceMachineId": "node-1",
        });
        let read: QuotedMessage = serde_json::from_value(full.clone()).unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), full);
        assert_eq!(read.validate(), Ok(()));
    }

    #[test]
    fn limits_count_characters_and_name_the_field() {
        assert_eq!(
            quote(&"가".repeat(QUOTE_EXCERPT_MAX_CHARS)).validate(),
            Ok(())
        );
        for (bad, field) in [
            (json!({ "excerpt": " " }), "excerpt"),
            (
                json!({ "excerpt": "가".repeat(QUOTE_EXCERPT_MAX_CHARS + 1) }),
                "excerpt",
            ),
            (json!({ "excerpt": "a\u{0}" }), "excerpt"),
            (
                json!({ "excerpt": "a", "selectedText": "b".repeat(QUOTE_SELECTION_MAX_CHARS + 1) }),
                "selectedText",
            ),
            (
                json!({ "excerpt": "a", "authorLabel": "a\nb" }),
                "authorLabel",
            ),
            (json!({ "excerpt": "a", "messageId": "" }), "messageId"),
            (
                json!({ "excerpt": "a", "sourceMachineId": "x".repeat(257) }),
                "sourceMachineId",
            ),
        ] {
            let read: QuotedMessage = serde_json::from_value(bad).unwrap();
            let refused = read.validate().unwrap_err();
            assert!(
                refused.starts_with(&format!("quotedMessage.{field} ")),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_path_is_not_a_command() {
        for command in ["/goal", "/goal pause", "  /plugin:run x", "/compact\nmore"] {
            assert!(is_slash_command(command), "{command}");
        }
        for text in [
            "/tmp/a.log compare",
            "/",
            "/ note",
            "/1",
            "a /goal",
            "\u{feff}/goal",
            "/goal\u{85}pause",
            "/요약",
            "",
        ] {
            assert!(!is_slash_command(text), "{text}");
        }
    }

    #[test]
    fn the_fallback_quotes_every_line_and_leaves_commands_alone() {
        assert_eq!(
            fallback_text(&quote("one\n\ntwo"), "why?"),
            "> one\n>\n> two\n\nwhy?"
        );
        assert_eq!(fallback_text(&quote("one"), "/goal pause"), "/goal pause");
        let mut part = quote("short");
        part.selected_text = Some("the chosen words".into());
        assert_eq!(fallback_text(&part, "why?"), "> the chosen words\n\nwhy?");
        assert_eq!(transcript_text(Some(&part), "why?"), "> short\n\nwhy?");
        assert_eq!(transcript_text(None, "why?"), "why?");
    }

    #[test]
    fn an_older_peer_gets_the_quote_as_text_and_no_edited_message() {
        let mut send: crate::ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "c", "threadId": "t", "text": "why?",
            "mode": "followup", "quotedMessage": { "excerpt": "one", "messageId": "m" },
        }))
        .unwrap();
        write_quote_as_text(&mut send);
        let sent = serde_json::to_value(&send).unwrap();
        assert_eq!(sent["text"], "> one\n\nwhy?");
        assert!(sent.get("quotedMessage").is_none());

        let mut rewind: crate::ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "rewind_branch", "reqId": "r", "clientRequestId": "c", "threadId": "t",
            "targetRunId": "run", "newText": "again", "editedInputId": "in-1",
        }))
        .unwrap();
        write_quote_as_text(&mut rewind);
        let sent = serde_json::to_value(&rewind).unwrap();
        assert_eq!(sent["newText"], "again");
        assert!(sent.get("editedInputId").is_none());
    }
}
