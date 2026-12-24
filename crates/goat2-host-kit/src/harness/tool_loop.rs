//! Stops an agent that sends the same invalid tool input again and again.
//!
//! Only calls whose input was refused before anything ran are counted: they cannot succeed until the
//! input changes. A call that ran, or a different call, starts over. (Repeated calls that do run
//! are legitimate, such as polling; `goat2_engine_api::IdenticalCallTracker` only reports those.)

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Identical refused inputs in a row before the call is blocked.
pub const IDENTICAL_INPUT_FAILURES: u32 = 3;
/// Threads followed at once; the table starts over when it is full.
const MAX_THREADS: usize = 1024;

/// One thread's streak of identical refused inputs.
#[derive(Debug, Default)]
pub struct ToolInputLoopDetector {
    last: Option<[u8; 32]>,
    streak: u32,
}

impl ToolInputLoopDetector {
    /// Records a refused input. True from the third identical one in a row on.
    pub fn input_failed(&mut self, tool: &str, input: &Value) -> bool {
        let mut hash = Sha256::new();
        hash.update((tool.len() as u64).to_be_bytes());
        hash.update(tool.as_bytes());
        hash.update(input.to_string().as_bytes());
        let call: [u8; 32] = hash.finalize().into();
        if self.last == Some(call) {
            self.streak = self.streak.saturating_add(1);
        } else {
            self.last = Some(call);
            self.streak = 1;
        }
        self.streak >= IDENTICAL_INPUT_FAILURES
    }

    /// The thread made a call whose input was accepted.
    pub fn input_accepted(&mut self) {
        *self = Self::default();
    }
}

/// The detectors of every thread of a host.
#[derive(Debug, Default)]
pub struct ToolInputLoops(Mutex<HashMap<String, ToolInputLoopDetector>>);

impl ToolInputLoops {
    /// [ToolInputLoopDetector::input_failed] for `thread`: the text of a blocked call, which keeps
    /// `error` (what is wrong with the input now).
    pub fn input_failed(
        &self,
        thread: &str,
        tool: &str,
        input: &Value,
        error: &str,
    ) -> Option<String> {
        let mut threads = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if threads.len() >= MAX_THREADS && !threads.contains_key(thread) {
            threads.clear();
        }
        threads
            .entry(thread.to_owned())
            .or_default()
            .input_failed(tool, input)
            .then(|| {
                format!(
                    "Blocked: {tool} was called {IDENTICAL_INPUT_FAILURES} or more times in a row with the same invalid input, and nothing ran. Change the input before calling it again. {error}"
                )
            })
    }

    pub fn input_accepted(&self, thread: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(thread);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_third_identical_failure_and_every_later_one_is_blocked() {
        let mut detector = ToolInputLoopDetector::default();
        let input = json!({"threadId": 7});
        assert!(!detector.input_failed("thread.read", &input));
        assert!(!detector.input_failed("thread.read", &input));
        assert!(detector.input_failed("thread.read", &input));
        assert!(detector.input_failed("thread.read", &input));
    }

    #[test]
    fn another_input_another_tool_or_an_accepted_call_starts_over() {
        let mut detector = ToolInputLoopDetector::default();
        let (a, b) = (json!({"x": 1}), json!({"x": 2}));
        for (tool, input) in [("t", &a), ("t", &a), ("t", &b), ("u", &b), ("u", &b)] {
            assert!(!detector.input_failed(tool, input));
        }
        detector.input_accepted();
        assert!(!detector.input_failed("u", &b));
    }

    #[test]
    fn threads_do_not_share_a_streak_and_the_error_is_kept() {
        let loops = ToolInputLoops::default();
        let input = json!({});
        for _ in 0..2 {
            assert_eq!(loops.input_failed("a", "t", &input, "missing x"), None);
            assert_eq!(loops.input_failed("b", "t", &input, "missing x"), None);
        }
        let blocked = loops.input_failed("a", "t", &input, "missing x").unwrap();
        assert!(blocked.starts_with("Blocked: t "), "{blocked}");
        assert!(blocked.ends_with("missing x"), "{blocked}");
        loops.input_accepted("b");
        assert_eq!(loops.input_failed("b", "t", &input, "missing x"), None);
    }

    #[test]
    fn the_table_is_bounded() {
        let loops = ToolInputLoops::default();
        for n in 0..MAX_THREADS * 2 + 1 {
            loops.input_failed(&n.to_string(), "t", &json!({}), "");
        }
        assert!(loops.0.lock().unwrap().len() <= MAX_THREADS);
    }
}
