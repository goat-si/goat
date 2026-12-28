//! Next-prompt suggestion: one short prompt the composer offers once a run completed. Live only: the
//! host sends it in the non-stored `prompt_suggestion` frame to the person's own UI sockets and to another
//! of their machines that shows the thread and asked for it, never into goat.jsonl, the card or a push.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::RunId;

/// Most UTF-16 code units a suggestion's text may hold (the host's quality filter keeps it far shorter).
pub const PROMPT_SUGGESTION_MAX_UTF16: usize = 160;

/// The predicted next prompt for a thread whose last run completed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromptSuggestion {
    /// One line of plain text, at most [PROMPT_SUGGESTION_MAX_UTF16] UTF-16 units and never empty.
    #[serde(deserialize_with = "bounded_text")]
    #[schemars(length(min = 1, max = 160))]
    pub text: String,
    /// The completed run the suggestion follows; clients key a dismissal on it.
    pub source_run_id: RunId,
    /// When the host made it (RFC 3339).
    pub generated_at: String,
}

impl PromptSuggestion {
    /// Whether `text` fits the wire bound: non-empty, one line, at most the UTF-16 limit.
    pub fn text_fits(text: &str) -> bool {
        !text.trim().is_empty()
            && !text.contains(['\n', '\r'])
            && text.encode_utf16().count() <= PROMPT_SUGGESTION_MAX_UTF16
    }
}

fn bounded_text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let text = String::deserialize(d)?;
    if PromptSuggestion::text_fits(&text) {
        Ok(text)
    } else {
        Err(serde::de::Error::custom(
            "prompt suggestion text must be one non-empty line of at most 160 UTF-16 units",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_suggestion_and_refuses_text_outside_the_bound() {
        let ok: PromptSuggestion = serde_json::from_value(serde_json::json!({
            "text": "Run the tests", "sourceRunId": "run_1", "generatedAt": "2026-12-12T00:00:00Z"
        }))
        .expect("a short line reads");
        assert_eq!(ok.text, "Run the tests");
        for text in ["", "   ", "two\nlines", &"x".repeat(161)] {
            let refused = serde_json::from_value::<PromptSuggestion>(serde_json::json!({
                "text": text, "sourceRunId": "run_1", "generatedAt": "2026-12-12T00:00:00Z"
            }));
            assert!(refused.is_err(), "{text:?} must be refused");
        }
        assert!(PromptSuggestion::text_fits(&"가".repeat(160)));
    }
}
