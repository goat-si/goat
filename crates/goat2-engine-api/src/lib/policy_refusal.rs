//! An answer the provider's content policy stopped.
//!
//! Each provider has its own word for it. These rules give every engine the same reading of those
//! words and the same failure, so a refusal looks and ends the same whoever refused.

use goat2_contracts::{ProviderFailure, ProviderFailureClass};

/// The code GOAT gives the failure.
pub const POLICY_REFUSAL: &str = "policy_refusal";

/// Stop reasons that name a content policy: Anthropic, OpenAI, Bedrock, then Gemini.
const STOP_REASONS: &[&str] = &[
    "refusal",
    "sensitive",
    "content_filter",
    "content_filtered",
    "guardrail_intervened",
    "safety",
    "prohibited_content",
    "blocklist",
    "spii",
    "image_safety",
    "image_prohibited_content",
    "model_armor",
];

/// Whether a stop or finish reason says that the content policy ended the answer. A reason a gateway
/// joined from two (`incomplete.content_filter`, `stop.SAFETY`) counts when either part does.
pub fn is_policy_refusal(reason: &str) -> bool {
    reason.trim().split('.').any(|part| {
        STOP_REASONS
            .iter()
            .any(|known| part.eq_ignore_ascii_case(known))
    })
}

/// The message of a turn that ended this way. Fixed, value-free text.
pub fn policy_refusal_message(engine: &str) -> String {
    format!(
        "{engine} stopped: the provider's content policy refused this request. Rephrase it or choose another model."
    )
}

/// The failure of a turn that ended this way. The same request would be refused again.
pub fn policy_refusal_failure(message: String) -> ProviderFailure {
    ProviderFailure {
        class: ProviderFailureClass::ProviderError,
        message,
        code: Some(POLICY_REFUSAL.to_owned()),
        retryable: Some(false),
        reset_at: None,
        log: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_providers_word_for_a_policy_stop_is_one_refusal() {
        for reason in [
            "refusal",
            "sensitive",
            "content_filter",
            "content_filtered",
            "guardrail_intervened",
            "SAFETY",
            "PROHIBITED_CONTENT",
            " refusal ",
            "incomplete.content_filter",
            "content_filter.SAFETY",
        ] {
            assert!(is_policy_refusal(reason), "{reason}");
        }
        for reason in [
            "",
            "end_turn",
            "stop",
            "max_tokens",
            "incomplete.max_output_tokens",
            "error",
            "cancelled",
            "RECITATION",
            "no refusal",
        ] {
            assert!(!is_policy_refusal(reason), "{reason}");
        }
    }
}
