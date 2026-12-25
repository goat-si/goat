//! How a model step ended when it did not end well.
//!
//! OpenCode reports such a step and still ends the execution normally, so without this the turn
//! would look finished. OpenCode 1 keeps only the finish reasons it knows, which often leaves a
//! schema failure as a plain `error`: that one fails the turn without the typed code.

use goat2_engine_api::{
    SCHEMA_ENFORCEMENT_FAILED, is_schema_enforcement_failure, names_schema_enforcement_failure,
    schema_failure_message,
};
use serde_json::Value;

use super::items::{ItemBase, error_item_with_reset_at};

/// The failure class of a schema failure (see [error_item_with_reset_at] for its code).
pub(crate) const SCHEMA_CLASS: &str = "validation_error";

/// Why a step's end fails the turn it was the last step of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepFailure {
    /// The answer could not satisfy its output schema.
    Schema,
    /// The provider ended the step with an error it did not name.
    Error,
}

impl StepFailure {
    /// Reads a step's finish reason and, where OpenCode sends it, the provider's own word for it.
    pub(crate) fn of(finish: Option<&str>, raw: Option<&str>) -> Option<Self> {
        if [finish, raw]
            .into_iter()
            .flatten()
            .any(is_schema_enforcement_failure)
        {
            Some(Self::Schema)
        } else {
            (finish == Some("error")).then_some(Self::Error)
        }
    }

    /// The person's message; `partial` when part of the answer is already shown.
    pub(crate) fn message(self, partial: bool) -> String {
        match self {
            Self::Schema => schema_failure_message("OpenCode", partial),
            Self::Error => "OpenCode stopped: the provider ended its answer with an error.".into(),
        }
    }

    pub(crate) fn item(self, base: &ItemBase<'_>, message: &str) -> Value {
        let class = match self {
            Self::Schema => SCHEMA_CLASS,
            Self::Error => "provider_error",
        };
        error_item_with_reset_at(base, message, class, None)
    }
}

/// Whether an error object names the schema failure, in any of the fields a code may sit in (a
/// `type` never hides a `code`) or in its text.
pub(crate) fn error_names_schema_failure(error: &Value) -> bool {
    [
        Some(error),
        error.get("data"),
        error.get("error"),
        error.pointer("/data/error"),
    ]
    .into_iter()
    .flatten()
    .any(|object| {
        let field = |key: &str| object.get(key).and_then(Value::as_str);
        ["code", "type", "errorType", "name", "rawFinish"]
            .into_iter()
            .filter_map(field)
            .any(is_schema_enforcement_failure)
            || ["message", "responseBody"]
                .into_iter()
                .filter_map(field)
                .any(names_schema_enforcement_failure)
    }) || error
        .pointer("/response/body")
        .and_then(Value::as_str)
        .is_some_and(names_schema_enforcement_failure)
}

/// The code of an error item of `class`, and whether trying again may help.
pub(super) fn code_of_class(class: &str) -> (Value, Value) {
    if class == SCHEMA_CLASS {
        (SCHEMA_ENFORCEMENT_FAILED.into(), true.into())
    } else {
        (Value::Null, Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_step_end_is_a_failure_only_when_it_says_so() {
        for (finish, raw, expected) in [
            (
                Some("schema_enforcement_failed"),
                None,
                Some(StepFailure::Schema),
            ),
            (
                Some("unknown"),
                Some("schema_enforcement_failed"),
                Some(StepFailure::Schema),
            ),
            (
                Some("error"),
                Some("schema_enforcement_failed"),
                Some(StepFailure::Schema),
            ),
            (Some("error"), Some("overloaded"), Some(StepFailure::Error)),
            (Some("error"), None, Some(StepFailure::Error)),
            (Some("unknown"), None, None),
            (Some("stop"), Some("end_turn"), None),
            (Some("tool-calls"), None, None),
            (None, None, None),
        ] {
            assert_eq!(StepFailure::of(finish, raw), expected, "{finish:?} {raw:?}");
        }
    }

    #[test]
    fn an_error_names_the_failure_in_a_code_or_as_a_word_of_its_text() {
        let name = "schema_enforcement_failed";
        for error in [
            json!({"type": "provider", "code": name}),
            json!({"name": "APIError", "data": {"code": name}}),
            json!({"data": {"message": format!("The model stopped ({name}).")}}),
            json!({"data": {"responseBody": format!("{{\"error\":{{\"code\":\"{name}\"}}}}")}}),
            json!({"response": {"body": format!("\"{name}\"")}}),
        ] {
            assert!(error_names_schema_failure(&error), "{error}");
        }
        for error in [
            json!(null),
            json!({"code": "rate_limit_error"}),
            json!({"message": "see /tmp/schema_enforcement_failed.log"}),
        ] {
            assert!(!error_names_schema_failure(&error), "{error}");
        }
    }
}
