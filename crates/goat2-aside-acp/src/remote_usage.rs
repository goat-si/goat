//! The context size of a Remote Control turn, from the token usage Aside sends with its messages.
//!
//! Only the size goes out. The client takes a token breakdown once a turn and reads it as the size of the
//! context, which a sum over the steps of the turn is not.

use serde_json::{Value, json};
use tokio::sync::mpsc;

pub(crate) struct ContextGauge {
    updates: mpsc::UnboundedSender<Value>,
    /// The context window of the model, when Aside named it.
    window: Option<u64>,
    messages: usize,
    reported: bool,
}

impl ContextGauge {
    pub(crate) fn new(updates: mpsc::UnboundedSender<Value>, window: Option<u64>) -> Self {
        Self {
            updates,
            window,
            messages: 0,
            reported: false,
        }
    }

    /// Reports the usage of an assistant message: all it read and wrote is in the context now.
    pub(crate) fn message(&mut self, message: &Value) {
        self.messages += 1;
        self.report(message);
    }

    /// Reports the usage of a turn that ended, when no message had any. With more than one message it is
    /// a sum over steps that each read the same context again.
    pub(crate) fn turn_end(&mut self, event: &Value) {
        if !self.reported && self.messages <= 1 {
            self.report(event);
        }
    }

    fn report(&mut self, source: &Value) {
        let Some(used) = source.get("usage").and_then(used_tokens) else {
            return;
        };
        self.reported = true;
        let _ = self.updates.send(usage_update(used, self.window));
    }
}

pub(crate) fn usage_update(used: u64, window: Option<u64>) -> Value {
    json!({
        "sessionUpdate": "usage_update",
        "used": used,
        // ACP needs a number. The client takes zero for unknown and looks in a table of its own.
        "size": window.unwrap_or(0)
    })
}

/// The tokens a usage counts, cached ones included. None for zero, which an aborted message reports.
fn used_tokens(usage: &Value) -> Option<u64> {
    let count = |keys: &[&str]| keys.iter().find_map(|key| usage.get(key)?.as_u64());
    let total = count(&["totalTokens"]).filter(|total| *total > 0);
    let sum = || {
        [
            count(&["input", "inputTokens"]),
            count(&["output", "outputTokens"]),
            count(&["cacheRead", "cachedReadTokens"]),
            count(&["cacheWrite", "cachedWriteTokens"]),
        ]
        .into_iter()
        .flatten()
        .fold(0, u64::saturating_add)
    };
    total.or_else(|| Some(sum()).filter(|sum| *sum > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn used_tokens_are_the_total_or_the_sum_of_the_parts() {
        let used = |usage: Value| used_tokens(&usage);
        let parts = json!({ "input": 1, "output": 2, "cacheRead": 3, "cacheWrite": 4 });
        assert_eq!(used(parts), Some(10));
        assert_eq!(used(json!({ "input": 1, "totalTokens": 9 })), Some(9));
        assert_eq!(used(json!({ "input": 1, "totalTokens": 0 })), Some(1));
        let acp = json!({ "inputTokens": 5, "outputTokens": 6, "cachedReadTokens": 7 });
        assert_eq!(used(acp), Some(18));
        assert_eq!(
            used(json!({ "input": u64::MAX, "output": 1 })),
            Some(u64::MAX)
        );
        for none in [
            json!({}),
            json!(null),
            json!(7),
            json!({ "input": 0 }),
            json!({ "input": -1 }),
        ] {
            assert_eq!(used(none.clone()), None, "{none}");
        }
    }
}
