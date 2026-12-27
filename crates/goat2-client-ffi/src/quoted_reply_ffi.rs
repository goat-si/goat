//! Quoted replies for Swift and Kotlin: [goat2_client_core::quoted_reply] and the wire form of a quote, so both apps
//! clean, split and send quotes as the web does. Synchronous and panic-contained: a failure reads as "no quote".

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::quoted_reply as core;
use goat2_contracts::QuotedMessage;

/// goat2_contracts::QuotedMessage. `author_kind` is person, bot or agent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiQuotedMessage {
    pub excerpt: String,
    pub message_id: Option<String>,
    pub selected_text: Option<String>,
    pub author_label: Option<String>,
    pub author_kind: Option<String>,
    pub author_bot_id: Option<String>,
    pub source_thread_id: Option<String>,
    pub source_machine_id: Option<String>,
}

impl From<QuotedMessage> for FfiQuotedMessage {
    fn from(v: QuotedMessage) -> Self {
        Self {
            excerpt: v.excerpt,
            message_id: v.message_id,
            selected_text: v.selected_text,
            author_label: v.author_label,
            author_kind: v.author_kind.map(|kind| kind.as_str().to_owned()),
            author_bot_id: v.author_bot_id,
            source_thread_id: v.source_thread_id.map(|id| id.as_str().to_owned()),
            source_machine_id: v.source_machine_id,
        }
    }
}

impl From<FfiQuotedMessage> for QuotedMessage {
    fn from(v: FfiQuotedMessage) -> Self {
        Self {
            excerpt: v.excerpt,
            message_id: v.message_id,
            selected_text: v.selected_text,
            author_label: v.author_label,
            author_kind: v
                .author_kind
                .and_then(|kind| serde_json::from_value(serde_json::Value::String(kind)).ok()),
            author_bot_id: v.author_bot_id,
            source_thread_id: v.source_thread_id.map(goat2_contracts::ThreadId::new),
            source_machine_id: v.source_machine_id,
        }
    }
}

/// A message saved with its quote written above the text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLegacyQuote {
    pub quoted: String,
    pub excerpt: String,
    pub body: String,
}

fn contained<T>(otherwise: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(otherwise)
}

/// The plain words of a message for a quote block, at most 600 characters, never empty.
#[uniffi::export]
pub fn quoted_reply_excerpt(markdown: String) -> String {
    contained("…".to_owned(), || core::quote_excerpt(&markdown))
}

/// A message that starts with a block quote and a blank line, split into its quote and the person's words.
#[uniffi::export]
pub fn quoted_reply_split_legacy(text: String, has_attachments: bool) -> Option<FfiLegacyQuote> {
    contained(None, || {
        core::split_legacy_quote(&text, has_attachments).map(|v| FfiLegacyQuote {
            quoted: v.quoted,
            excerpt: v.excerpt,
            body: v.body,
        })
    })
}

/// The text for a host without `quoted_reply/1`: the quote written above it.
#[uniffi::export]
pub fn quoted_reply_fallback_text(quote: FfiQuotedMessage, text: String) -> String {
    contained(text.clone(), || core::fallback_text(&quote.into(), &text))
}

/// A slash command never carries a quote.
#[uniffi::export]
pub fn quoted_reply_is_command(text: String) -> bool {
    contained(false, || core::is_slash_command(&text))
}

/// A `quotedMessage` object of the wire or of a saved draft; None when it is no valid quote.
#[uniffi::export]
pub fn quoted_reply_from_json(json: String) -> Option<FfiQuotedMessage> {
    contained(None, || {
        let quote: QuotedMessage = serde_json::from_str(&json).ok()?;
        quote.validate().ok()?;
        Some(quote.into())
    })
}

/// The `quotedMessage` object to send or save; None when the quote breaks a limit.
#[uniffi::export]
pub fn quoted_reply_to_json(quote: FfiQuotedMessage) -> Option<String> {
    contained(None, || {
        let quote: QuotedMessage = quote.into();
        quote.validate().ok()?;
        serde_json::to_string(&quote).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quote_goes_through_json_and_a_broken_one_does_not() {
        let json = r#"{"excerpt":"one","messageId":"m","authorKind":"bot","sourceThreadId":"t"}"#;
        let quote = quoted_reply_from_json(json.into()).unwrap();
        assert_eq!(quote.author_kind.as_deref(), Some("bot"));
        assert_eq!(quoted_reply_to_json(quote.clone()).as_deref(), Some(json));
        assert_eq!(
            quoted_reply_fallback_text(quote.clone(), "why?".into()),
            "> one\n\nwhy?"
        );
        assert_eq!(quoted_reply_from_json("{}".into()), None);
        assert_eq!(quoted_reply_from_json(r#"{"excerpt":" "}"#.into()), None);
        let long = FfiQuotedMessage {
            excerpt: "a".repeat(601),
            ..quote
        };
        assert_eq!(quoted_reply_to_json(long), None);
    }

    #[test]
    fn a_legacy_message_splits() {
        let split = quoted_reply_split_legacy("> **one**\n\nwhy?".into(), false).unwrap();
        assert_eq!(
            (split.excerpt.as_str(), split.body.as_str()),
            ("one", "why?")
        );
        assert_eq!(quoted_reply_split_legacy("why?".into(), false), None);
        assert_eq!(quoted_reply_excerpt("# T".into()), "T");
        assert!(quoted_reply_is_command("/goal x".into()));
    }
}
