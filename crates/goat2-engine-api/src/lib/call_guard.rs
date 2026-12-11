//! Repeated identical tool calls within one turn (a model stuck in a loop).
//!
//! An engine feeds each tool call of a turn to an [IdenticalCallTracker]; the tracker counts how
//! many calls in a row had the same tool name and the same input, and reports a streak once when
//! it reaches the notice threshold. The guard only reports: a call repeated on purpose (polling a
//! status, waiting for a build) is legitimate, so nothing here stops a turn.

use std::collections::HashSet;

use serde_json::Value;

/// Identical calls in a row before an engine shows the repeat notice.
pub const IDENTICAL_CALL_NOTICE_AT: u32 = 8;

/// A streak of identical calls that just reached the notice threshold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdenticalCallStreak {
    /// The repeated tool's name as the provider reported it.
    pub tool: String,
    /// Calls in the streak so far (the threshold when reported).
    pub count: u32,
}

impl IdenticalCallStreak {
    /// The turn notice for this streak; `provider` names the agent (e.g. "Claude").
    pub fn notice(&self, provider: &str) -> String {
        format!(
            "{provider} called `{}` {} times in a row with the same input. It may be stuck in a loop; stop the turn if it is not making progress.",
            self.tool, self.count
        )
    }
}

/// Counts consecutive identical tool calls (same name, same JSON input) within one turn.
#[derive(Debug, Clone)]
pub struct IdenticalCallTracker {
    threshold: u32,
    seen_call_ids: HashSet<String>,
    last: Option<(String, Value)>,
    streak: u32,
}

impl Default for IdenticalCallTracker {
    fn default() -> Self {
        Self::new(IDENTICAL_CALL_NOTICE_AT)
    }
}

impl IdenticalCallTracker {
    /// A tracker that reports a streak when it reaches `threshold` calls (at least 2).
    pub fn new(threshold: u32) -> Self {
        Self {
            threshold: threshold.max(2),
            seen_call_ids: HashSet::new(),
            last: None,
            streak: 0,
        }
    }

    /// Records one tool call. `call_id` is the provider's id for it: an id this tracker has seen
    /// before (a re-sent frame of the same call, in any order) is not another call. Returns the
    /// streak when this call made it reach the threshold, once per streak; a different call starts a
    /// new streak.
    pub fn observe(
        &mut self,
        call_id: &str,
        tool: &str,
        input: &Value,
    ) -> Option<IdenticalCallStreak> {
        if !self.seen_call_ids.insert(call_id.to_owned()) {
            return None;
        }
        match &self.last {
            Some((name, last_input)) if name == tool && last_input == input => {
                self.streak = self.streak.saturating_add(1);
            }
            _ => {
                self.last = Some((tool.to_owned(), input.clone()));
                self.streak = 1;
            }
        }
        (self.streak == self.threshold).then(|| IdenticalCallStreak {
            tool: tool.to_owned(),
            count: self.streak,
        })
    }

    /// Identical calls in a row so far, the latest included.
    pub fn streak(&self) -> u32 {
        self.streak
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reports_once_at_the_threshold_and_resets_on_a_different_call() {
        let mut tracker = IdenticalCallTracker::new(3);
        let input = json!({"command": "git status"});
        assert_eq!(tracker.observe("a", "Bash", &input), None);
        assert_eq!(tracker.observe("b", "Bash", &input), None);
        let streak = tracker
            .observe("c", "Bash", &input)
            .expect("third identical call");
        assert_eq!(
            streak,
            IdenticalCallStreak {
                tool: "Bash".into(),
                count: 3
            }
        );
        assert_eq!(
            tracker.observe("d", "Bash", &input),
            None,
            "once per streak"
        );
        assert_eq!(tracker.streak(), 4);
        // Same name, other input: a new streak.
        assert_eq!(
            tracker.observe("e", "Bash", &json!({"command": "git log"})),
            None
        );
        assert_eq!(tracker.streak(), 1);
        // Same input, other tool: a new streak.
        assert_eq!(
            tracker.observe("f", "Read", &json!({"command": "git log"})),
            None
        );
        assert_eq!(tracker.streak(), 1);
    }

    #[test]
    fn a_repeated_frame_of_one_call_is_not_another_call() {
        let mut tracker = IdenticalCallTracker::new(2);
        let input = json!({"path": "a.txt"});
        assert_eq!(tracker.observe("a", "Read", &input), None);
        assert_eq!(tracker.observe("a", "Read", &input), None);
        assert_eq!(tracker.streak(), 1);
        assert!(tracker.observe("b", "Read", &input).is_some());
    }

    #[test]
    fn a_replayed_multi_call_frame_does_not_count_again() {
        let mut tracker = IdenticalCallTracker::new(3);
        let a = json!({"path": "a.txt"});
        let b = json!({"path": "b.txt"});
        // One frame with calls A then B, then the same frame again: still one A and one B.
        for _ in 0..2 {
            assert_eq!(tracker.observe("call-a", "Read", &a), None);
            assert_eq!(tracker.observe("call-b", "Read", &b), None);
        }
        assert_eq!(tracker.streak(), 1);
        assert_eq!(tracker.observe("call-c", "Read", &b), None);
        assert!(tracker.observe("call-d", "Read", &b).is_some());
    }

    #[test]
    fn object_key_order_does_not_make_inputs_differ() {
        let mut tracker = IdenticalCallTracker::new(2);
        let first: Value = serde_json::from_str(r#"{"a":1,"b":2}"#).expect("json");
        let second: Value = serde_json::from_str(r#"{"b":2,"a":1}"#).expect("json");
        assert_eq!(tracker.observe("a", "T", &first), None);
        assert!(tracker.observe("b", "T", &second).is_some());
    }

    #[test]
    fn the_default_threshold_is_eight_and_the_notice_names_tool_and_count() {
        let mut tracker = IdenticalCallTracker::default();
        let input = json!({});
        for n in 1..IDENTICAL_CALL_NOTICE_AT {
            assert_eq!(tracker.observe(&n.to_string(), "Bash", &input), None);
        }
        let streak = tracker.observe("last", "Bash", &input).expect("8th call");
        let notice = streak.notice("Claude");
        assert!(
            notice.starts_with("Claude called `Bash` 8 times in a row"),
            "{notice}"
        );
    }
}
