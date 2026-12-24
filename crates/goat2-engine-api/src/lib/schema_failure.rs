//! An answer that cannot satisfy its required output schema (Claude 5.6 `schema_enforcement_failed`).
//!
//! One set of rules for every engine that can run Claude: how the failure is recognised, how often
//! a one-shot generation may try again, and what a person is told about a failed live turn. GOAT never
//! re-prompts a live turn by itself, because its tools may already have acted.

use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::time::Instant;

use super::EngineError;

/// The provider's stop reason, and the code GOAT gives the failure.
pub const SCHEMA_ENFORCEMENT_FAILED: &str = "schema_enforcement_failed";

/// How often one generation may be tried again after its first attempt.
pub const MAX_SCHEMA_RETRIES: u32 = 3;

/// Whether a stop reason, finish reason or error code names the failure.
pub fn is_schema_enforcement_failure(reason: &str) -> bool {
    reason
        .trim()
        .eq_ignore_ascii_case(SCHEMA_ENFORCEMENT_FAILED)
}

/// Whether provider error text names the failure as a word of its own.
pub fn names_schema_enforcement_failure(text: &str) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/' | b'.');
    let bytes = text.as_bytes();
    text.match_indices(SCHEMA_ENFORCEMENT_FAILED)
        .any(|(at, m)| {
            let after = &bytes[at + m.len()..];
            // A period counts as the end of a sentence only when nothing follows it directly.
            let ends = match after.first() {
                Some(b'.') => after.get(1).is_none_or(u8::is_ascii_whitespace),
                Some(b) => !word(*b),
                None => true,
            };
            ends && (at == 0 || !word(bytes[at - 1]))
        })
}

/// What to do after a schema failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaFailureStep {
    /// Nothing was shown yet and a retry is left.
    Retry,
    /// Part of the answer is already shown: continue from it, never start over.
    ContinueHint,
    /// Every retry was used.
    GiveUp,
}

/// The next step after a failure with `retries_used` retries behind it.
pub fn schema_failure_step(retries_used: u32, partial_text: bool) -> SchemaFailureStep {
    if partial_text {
        SchemaFailureStep::ContinueHint
    } else if retries_used < MAX_SCHEMA_RETRIES {
        SchemaFailureStep::Retry
    } else {
        SchemaFailureStep::GiveUp
    }
}

/// The message of a live turn that ended this way. `progress` says that it already showed text or used a
/// tool, so sending the message again could repeat work.
pub fn schema_failure_message(engine: &str, progress: bool) -> String {
    let next = if progress {
        "The work so far is kept. Ask it to continue."
    } else {
        "Send the message again to retry."
    };
    format!("{engine} stopped: the response could not satisfy the required output schema. {next}")
}

/// The message of a one-shot generation that ended this way.
pub fn schema_generation_message(engine: &str) -> String {
    format!(
        "{engine} could not generate text: the response could not satisfy the required output schema."
    )
}

/// Runs one-shot generations until one ends with something other than a schema failure, at most
/// [MAX_SCHEMA_RETRIES] more times after the first and never past `timeout` in total.
///
/// `attempt` gets the time that is left (never zero) and must have cleaned up when it returns.
pub async fn retry_schema_failures<T, F, Fut>(
    timeout: Duration,
    attempt: F,
) -> Result<T, EngineError>
where
    F: FnMut(Duration) -> Fut,
    Fut: Future<Output = Result<T, EngineError>>,
{
    retry_schema_failures_counting(timeout, &AtomicU32::new(0), attempt).await
}

/// [retry_schema_failures] for an engine that also tries again by itself: it adds every failure it
/// saw to `failures`, so its own retries use up the same limit. A failed attempt that added
/// none counts as one.
pub async fn retry_schema_failures_counting<T, F, Fut>(
    timeout: Duration,
    failures: &AtomicU32,
    mut attempt: F,
) -> Result<T, EngineError>
where
    F: FnMut(Duration) -> Fut,
    Fut: Future<Output = Result<T, EngineError>>,
{
    let deadline = Instant::now() + timeout;
    let mut left = timeout;
    loop {
        let before = failures.load(Ordering::Relaxed);
        let result = attempt(left).await;
        if !matches!(result, Err(EngineError::SchemaEnforcement { .. })) {
            return result;
        }
        if failures.load(Ordering::Relaxed) == before {
            failures.fetch_add(1, Ordering::Relaxed);
        }
        let retries = failures.load(Ordering::Relaxed) - 1;
        left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || schema_failure_step(retries, false) != SchemaFailureStep::Retry {
            return result;
        }
    }
}

#[cfg(test)]
#[path = "schema_failure_tests.rs"]
mod tests;
