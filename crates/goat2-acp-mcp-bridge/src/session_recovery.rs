//! What to do when a Streamable-HTTP server answers 404 to a request that named a session: the server ended the
//! session and did not run the request (MCP transport, "Session Management"). The caller opens a new one, sends the
//! request once more, and stops trying for a while when that keeps failing.
//!
//! The rules only; the stdio bridge and the host's MCP gateway each send with their own client.

use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Failed recoveries in a row before the server is left alone for [RECOVERY_COOLDOWN].
pub const MAX_FAILED_RECOVERIES: u32 = 3;
pub const RECOVERY_COOLDOWN: Duration = Duration::from_secs(60);
/// Longest one new handshake takes.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// Request id of GOAT's own `initialize`.
pub const RECOVERY_ID: &str = "goat-session-recovery";

/// Counts the failed recoveries of one server.
#[derive(Debug, Default)]
pub struct RecoveryBreaker {
    failed: u32,
    closed_until: Option<Instant>,
}

impl RecoveryBreaker {
    /// Whether a recovery may run now.
    pub fn admits(&self, now: Instant) -> bool {
        self.closed_until.is_none_or(|until| now >= until)
    }

    /// The request sent again was answered.
    pub fn succeeded(&mut self) {
        *self = Self::default();
    }

    /// No new session, or the request got 404 there too. After a cooldown one more failure starts the next one.
    pub fn failed(&mut self, now: Instant) {
        self.failed = self.failed.saturating_add(1);
        if self.failed >= MAX_FAILED_RECOVERIES {
            self.closed_until = Some(now + RECOVERY_COOLDOWN);
        }
    }
}

/// Whether a client message still means the same in a new session: it holds a request, and no part of a handshake.
/// Notifications and answers belong to requests of the old session.
pub fn may_repeat(message: &Value) -> bool {
    let items = match message {
        Value::Array(items) => items.as_slice(),
        item => std::slice::from_ref(item),
    };
    let method = |item: &Value| {
        item.get("method")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    items
        .iter()
        .any(|item| method(item).is_some() && item.get("id").is_some_and(|id| !id.is_null()))
        && !items.iter().any(|item| {
            matches!(
                method(item).as_deref(),
                Some("initialize" | "notifications/initialized")
            )
        })
}

/// The `initialize` of the new session, with what the client sent in its own.
pub fn initialize_again(params: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": RECOVERY_ID, "method": "initialize", "params": params})
}

pub fn initialized() -> Value {
    json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
}

/// The protocol version of an answer to [initialize_again], when the client can go on with it: it holds what it
/// agreed on before and is not told about the new session.
pub fn same_version(answer: &Value, held: Option<&str>) -> Option<String> {
    let version = answer.pointer("/result/protocolVersion")?.as_str()?;
    held.is_none_or(|held| held == version)
        .then(|| version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_failures_in_a_row_close_it_for_a_minute_and_then_one_is_enough() {
        let mut breaker = RecoveryBreaker::default();
        let start = Instant::now();
        breaker.failed(start);
        breaker.failed(start);
        breaker.succeeded();
        breaker.failed(start);
        breaker.failed(start);
        assert!(breaker.admits(start), "a success in between starts anew");
        breaker.failed(start);
        assert!(!breaker.admits(start));
        assert!(!breaker.admits(start + RECOVERY_COOLDOWN - Duration::from_millis(1)));
        let later = start + RECOVERY_COOLDOWN;
        assert!(breaker.admits(later));
        breaker.failed(later);
        assert!(!breaker.admits(later));
        breaker.succeeded();
        assert!(breaker.admits(later));
    }

    #[test]
    fn only_requests_outside_a_handshake_are_repeated() {
        let call = json!({"id": 1, "method": "tools/call"});
        let note = json!({"method": "notifications/cancelled"});
        for (message, repeats) in [
            (call.clone(), true),
            (json!([note, call]), true),
            (note, false),
            (json!({"id": 1, "result": {}}), false),
            (json!({"id": null, "method": "tools/call"}), false),
            (json!({"id": 1, "method": "initialize"}), false),
            (json!([call, {"id": 2, "method": "initialize"}]), false),
            (json!([]), false),
        ] {
            assert_eq!(may_repeat(&message), repeats, "{message}");
        }
    }

    #[test]
    fn a_new_session_must_speak_the_version_the_client_holds() {
        let answer = json!({"result": {"protocolVersion": "2025-06-18"}});
        assert!(same_version(&answer, Some("2025-06-18")).is_some());
        assert!(same_version(&answer, None).is_some());
        assert!(same_version(&answer, Some("2025-03-26")).is_none());
        assert!(same_version(&json!({"error": {}}), None).is_none());
    }
}
