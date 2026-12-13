//! Five-class label for an abnormal main, renderer or host exit.
//!
//! Order is fixed: an out-of-memory line is also a Node FATAL ERROR, and a V8 check
//! failure is also a V8 fatal block. The first match wins. A bare signal is not a class:
//! GOAT itself sends SIGKILL when it cancels a command.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrashClass {
    ProcessOom,
    V8Abort,
    V8Check,
    NodeFatal,
    NodeCheck,
}

impl CrashClass {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProcessOom => "process_oom",
            Self::V8Abort => "v8_abort",
            Self::V8Check => "v8_check",
            Self::NodeFatal => "node_fatal",
            Self::NodeCheck => "node_check",
        }
    }
}

/// Counts of classes seen, with no raw exit text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashSummary {
    pub counts: BTreeMap<CrashClass, u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<CrashClass>,
}

impl CrashSummary {
    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }
}

/// Classifies `text`. `None` when it is not one of the five classes.
pub fn classify_crash(text: &str) -> Option<CrashClass> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("javascript heap out of memory")
        || lower.contains("reached heap limit")
        || lower.contains("fatal process out of memory")
        || lower.contains("fatal javascript out of memory")
        || lower.contains("ineffective mark-compacts near heap limit")
    {
        return Some(CrashClass::ProcessOom);
    }
    if text.contains("Check failed:") || text.contains("Debug check failed:") {
        return Some(CrashClass::V8Check);
    }
    if text.contains("# Fatal error in") {
        return Some(CrashClass::V8Abort);
    }
    if is_node_check(text) {
        return Some(CrashClass::NodeCheck);
    }
    if text.contains("FATAL ERROR:") {
        return Some(CrashClass::NodeFatal);
    }
    None
}

fn is_node_check(text: &str) -> bool {
    if text.contains("# Assertion failed:") || text.contains("Assertion failed:") {
        return true;
    }
    text.contains("node[") && text.contains("Assertion `") && text.contains("failed")
}

/// Folds classified lines into a summary. Blank and unrecognized lines are ignored.
pub fn summarize<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<CrashSummary> {
    let mut counts = BTreeMap::new();
    let mut latest = None;
    for line in lines {
        let Some(class) = classify_crash(line) else {
            continue;
        };
        *counts.entry(class).or_insert(0) += 1;
        latest = Some(class);
    }
    if counts.is_empty() {
        None
    } else {
        Some(CrashSummary { counts, latest })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oom_wins_over_the_fatal_error_line_it_sits_inside() {
        let text = "FATAL ERROR: Ineffective mark-compacts near heap limit Allocation failed - JavaScript heap out of memory";
        assert_eq!(classify_crash(text), Some(CrashClass::ProcessOom));
    }

    #[test]
    fn check_wins_over_the_v8_fatal_block() {
        let text = "# Fatal error in v8::internal\n# Check failed: i < length";
        assert_eq!(classify_crash(text), Some(CrashClass::V8Check));
    }

    #[test]
    fn the_five_classes_and_a_bare_signal() {
        assert_eq!(
            classify_crash("# Fatal error in v8::Page"),
            Some(CrashClass::V8Abort)
        );
        assert_eq!(
            classify_crash("FATAL ERROR: something else"),
            Some(CrashClass::NodeFatal)
        );
        assert_eq!(
            classify_crash("node[123]: Assertion `x' failed."),
            Some(CrashClass::NodeCheck)
        );
        assert_eq!(classify_crash("signal 9"), None);
        assert_eq!(classify_crash("exit 137"), None);
    }

    #[test]
    fn summary_counts_classes_and_drops_unknown_lines() {
        let summary = summarize(["ok", "FATAL ERROR: no", "Reached heap limit"]).unwrap();
        assert_eq!(summary.counts.get(&CrashClass::NodeFatal), Some(&1));
        assert_eq!(summary.counts.get(&CrashClass::ProcessOom), Some(&1));
        assert_eq!(summary.latest, Some(CrashClass::ProcessOom));
    }
}
