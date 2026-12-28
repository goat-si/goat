//! Session histories the model refuses for good: too long for its context window, or ending in a tool
//! call without a result. Resuming such a session fails every time, so the next turn needs a new one.

use goat2_engine_api::EngineInput;
use sha2::{Digest, Sha256};

use super::{
    AntigravityMidTurnFailure, AntigravityRecoveryPlan, MAX_SCAN_BYTES, bounded_slice,
    is_quota_exhausted, is_transient_transport_drop,
};
use crate::flavor::PromptError;
use crate::stderr::sanitize_error_text;

const OVERFLOW_MESSAGE: &str = "This conversation no longer fits the model's context window. Its session was retired; send your message again to continue in a fresh session.";
const ABANDONED_MESSAGE: &str = "This conversation ends in a tool call without a result, which the model refuses. Its session was retired; send your message again to continue in a fresh session.";
const REPLAY_MESSAGE: &str = "This message is too long for the model's context window, also in a fresh session. Shorten it or attach less, then send it again.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    AbandonedToolTurn,
    ContextOverflow,
}

/// Whole phrases of the model APIs. Every phrase of one row has to be there.
const PHRASES: &[(Refusal, &[&str])] = &[
    (
        Refusal::AbandonedToolTurn,
        &["function call turn comes immediately after a user turn"],
    ),
    (
        Refusal::AbandonedToolTurn,
        &["function response turn comes immediately after a function call turn"],
    ),
    (
        Refusal::AbandonedToolTurn,
        &["number of function response parts is equal to the number of function call parts"],
    ),
    (
        Refusal::AbandonedToolTurn,
        &["tool_use", "ids were found without", "tool_result"],
    ),
    (
        Refusal::AbandonedToolTurn,
        &["tool_calls", "must be followed by tool messages"],
    ),
    (
        Refusal::ContextOverflow,
        &["input token count", "exceeds the maximum number of tokens"],
    ),
    (Refusal::ContextOverflow, &["prompt is too long", "maximum"]),
    (Refusal::ContextOverflow, &["context_length_exceeded"]),
    (
        Refusal::ContextOverflow,
        &["maximum context length is", "tokens"],
    ),
    (
        Refusal::ContextOverflow,
        &["exceeds the context window of", "model"],
    ),
];

fn refusal(text: &str) -> Option<Refusal> {
    let lower = bounded_slice(text, MAX_SCAN_BYTES).to_ascii_lowercase();
    PHRASES
        .iter()
        .find(|(_, phrases)| phrases.iter().all(|phrase| lower.contains(phrase)))
        .map(|(refusal, _)| *refusal)
}

/// The error's own words. Other strings in its data can repeat what the person or a tool wrote, and
/// retiring a session loses its history.
pub(super) fn error_texts(error: &PromptError) -> impl Iterator<Item = &str> {
    let data = error.data.as_ref();
    std::iter::once(error.message.as_str()).chain(
        ["/message", "/error", "/error/message", "/details"]
            .into_iter()
            .filter_map(move |field| data?.pointer(field)?.as_str()),
    )
}

pub(super) fn classify(
    error: &PromptError,
    replay_id: Option<&str>,
    extra_secrets: &[String],
) -> Option<AntigravityRecoveryPlan> {
    let (failure, message) = match error_texts(error).find_map(refusal)? {
        Refusal::AbandonedToolTurn => (
            AntigravityMidTurnFailure::AbandonedToolTurn {
                message: sanitize_error_text(
                    bounded_slice(&error.message, MAX_SCAN_BYTES),
                    extra_secrets,
                ),
            },
            ABANDONED_MESSAGE,
        ),
        Refusal::ContextOverflow => (
            AntigravityMidTurnFailure::ContextOverflow {
                replay_id: replay_id.map(str::to_owned),
            },
            OVERFLOW_MESSAGE,
        ),
    };
    Some(AntigravityRecoveryPlan {
        failure,
        restart_process: true,
        retire_session: true,
        user_message: Some(message.to_owned()),
        usage_limit_reset_at: None,
    })
}

/// What to tell the person when a fatal log line of the runtime names such a refusal. Other log lines do
/// not count: the agent can log one and recover by itself.
pub(crate) fn fatal_line_message(line: &str) -> Option<&'static str> {
    let lower = bounded_slice(line, MAX_SCAN_BYTES).to_ascii_lowercase();
    // As for a prompt's error: neither says anything about the history.
    if is_quota_exhausted(&lower) || is_transient_transport_drop(&lower, true) {
        return None;
    }
    refusal(line).map(|refusal| match refusal {
        Refusal::AbandonedToolTurn => ABANDONED_MESSAGE,
        Refusal::ContextOverflow => OVERFLOW_MESSAGE,
    })
}

/// The text for a message that overflowed before, in the session retired for it.
pub(crate) fn replay_message() -> String {
    REPLAY_MESSAGE.to_owned()
}

/// The same for every send of one message in one thread: what the person wrote and attached, without
/// the context GOAT puts around it.
pub(crate) fn replay_id(thread: &str, inputs: &[EngineInput]) -> String {
    let mut hash = Sha256::new();
    hash.update(thread);
    hash.update([0, 0]);
    for input in inputs {
        let authored = match input.verified_authored_range() {
            Ok(Some(range)) => input.text.get(range),
            _ => None,
        };
        hash.update(authored.unwrap_or(&input.text));
        for attachment in &input.attachments {
            hash.update([0]);
            hash.update(attachment.id.as_bytes());
        }
        hash.update([0, 0]);
    }
    hash.finalize()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{classify_prompt_error, classify_prompt_error_for};
    use super::*;

    fn failure(message: &str, data: Option<Value>) -> Option<AntigravityMidTurnFailure> {
        let error = PromptError {
            code: -32603,
            message: message.into(),
            data,
        };
        classify_prompt_error(&error).map(|plan| {
            let unusable = matches!(
                plan.failure,
                AntigravityMidTurnFailure::ContextOverflow { .. }
                    | AntigravityMidTurnFailure::AbandonedToolTurn { .. }
            );
            assert_eq!(plan.retire_session, unusable, "{message}");
            assert!(!unusable || plan.restart_process, "{message}");
            plan.failure
        })
    }

    #[test]
    fn a_history_the_model_refuses_retires_its_session() {
        for message in [
            "The input token count (1200000) exceeds the maximum number of tokens allowed (1048576).",
            "prompt is too long: 210000 tokens > 200000 maximum",
            "This model's maximum context length is 128000 tokens.",
        ] {
            assert_eq!(
                failure(message, None),
                Some(AntigravityMidTurnFailure::ContextOverflow { replay_id: None }),
                "{message}"
            );
        }
        for message in [
            "Please ensure that function call turn comes immediately after a user turn or after a function response turn.",
            "Please ensure that the number of function response parts is equal to the number of function call parts of the function call turn.",
            "messages.3: `tool_use` ids were found without `tool_result` blocks immediately after: toolu_1.",
        ] {
            assert_eq!(
                failure(message, None),
                Some(AntigravityMidTurnFailure::AbandonedToolTurn {
                    message: message.into()
                }),
                "{message}"
            );
        }
        assert!(matches!(
            failure(
                "Internal error",
                Some(json!({"error": {"message": "context_length_exceeded"}}))
            ),
            Some(AntigravityMidTurnFailure::ContextOverflow { .. })
        ));
    }

    #[test]
    fn a_limit_a_dropped_stream_or_repeated_text_keeps_the_session() {
        assert!(matches!(
            failure(
                "RESOURCE_EXHAUSTED: the input token count exceeds the maximum number of tokens per minute",
                None
            ),
            Some(AntigravityMidTurnFailure::QuotaExhausted { .. })
        ));
        let quoted = json!({"request": {"text": "why does it say context_length_exceeded?"}});
        assert!(matches!(
            failure("stream closed", Some(quoted.clone())),
            Some(AntigravityMidTurnFailure::TransientTransportDrop { .. })
        ));
        assert_eq!(failure("Internal error", Some(quoted)), None);
        assert_eq!(
            failure("the function call failed: file too long", None),
            None
        );
    }

    #[test]
    fn the_replay_id_is_the_persons_message() {
        let input = |context: &str, text: &str| EngineInput {
            authored_text: Some(text.into()),
            authored_range: Some(context.len()..context.len() + text.len()),
            source_range: None,
            native_skills: None,
            kind: goat2_engine_api::EngineInputKind::Prompt,
            input_id: "i".into(),
            text: format!("{context}{text}"),
            attachments: vec![],
        };
        let id = replay_id("t", &[input("", "hello")]);
        assert_eq!(id.len(), 16);
        assert_eq!(id, replay_id("t", &[input("A brief. ", "hello")]));
        assert_ne!(id, replay_id("t", &[input("", "hello!")]));
        assert_ne!(id, replay_id("other", &[input("", "hello")]));
        let error = PromptError {
            code: -32603,
            message: "context_length_exceeded".into(),
            data: None,
        };
        assert_eq!(
            classify_prompt_error_for(&error, Some(&id), &[]).map(|plan| plan.failure),
            Some(AntigravityMidTurnFailure::ContextOverflow {
                replay_id: Some(id)
            })
        );
    }
    /// A fatal line of the runtime ends its process, but only a refused history ends the session.
    #[test]
    fn a_fatal_line_retires_the_session_only_for_a_refused_history() {
        use crate::flavor::{AcpFlavor, StderrLine};
        let line = |error: &str| {
            crate::agents::antigravity::Antigravity::default().stderr_line_with_secrets(
                &format!(
                    "E1213 10:00:00.000000 1234 local_connection.py:88] harness stderr: Agent run failed: {error}"
                ),
                &[],
            )
        };
        assert!(matches!(
            line("prompt is too long: 210000 tokens > 200000 maximum"),
            StderrLine::FailAndRetire(_)
        ));
        for kept in [
            "RESOURCE_EXHAUSTED: the input token count exceeds the maximum number of tokens per minute",
            "stream closed: context_length_exceeded",
            "Internal error",
        ] {
            assert!(matches!(line(kept), StderrLine::Fail(_)), "{kept}");
        }
    }
}
