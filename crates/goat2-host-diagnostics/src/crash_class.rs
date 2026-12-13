//! Structured crash classification for abnormal main, renderer, child, or host exits.
//!
//! Order is fixed: an out-of-memory line is also a Node FATAL ERROR, a V8 check failure is also
//! a V8 fatal block, and a Rust panic can also mention SIGABRT. The first match wins.
//! A bare kill signal (SIGKILL / SIGTERM / signal 9 / exit 137) is intentionally NOT classified:
//! GOAT itself sends SIGKILL/SIGTERM when it cancels a command or stops a child.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrashClass {
    ProcessOom,
    Watchdog,
    V8Abort,
    V8Check,
    NodeFatal,
    NodeCheck,
    Panic,
    #[serde(rename = "signal")]
    FatalSignal,
    IpcDisconnect,
    #[serde(other)]
    Unknown,
}

/// High-level crash category grouping for summary reporting and cross-surface parity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrashCategory {
    Oom,
    Watchdog,
    Panic,
    Signal,
    IpcDisconnect,
    RuntimeFatal,
    Unknown,
}

impl CrashClass {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProcessOom => "process_oom",
            Self::Watchdog => "watchdog",
            Self::V8Abort => "v8_abort",
            Self::V8Check => "v8_check",
            Self::NodeFatal => "node_fatal",
            Self::NodeCheck => "node_check",
            Self::Panic => "panic",
            Self::FatalSignal => "signal",
            Self::IpcDisconnect => "ipc_disconnect",
            Self::Unknown => "unknown",
        }
    }

    pub const fn category(self) -> CrashCategory {
        match self {
            Self::ProcessOom => CrashCategory::Oom,
            Self::Watchdog => CrashCategory::Watchdog,
            Self::Panic => CrashCategory::Panic,
            Self::FatalSignal => CrashCategory::Signal,
            Self::IpcDisconnect => CrashCategory::IpcDisconnect,
            Self::V8Abort | Self::V8Check | Self::NodeFatal | Self::NodeCheck => {
                CrashCategory::RuntimeFatal
            }
            Self::Unknown => CrashCategory::Unknown,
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

/// Authoritative structured exit classification from OS exit code, Unix signal number, and/or
/// Electron process-gone `reason`. Bare cancellation signals (SIGKILL=9, SIGTERM=15, SIGINT=2,
/// SIGHUP=1) and Electron `"clean-exit"` / `"killed"` stay `None`.
pub fn classify_exit(
    exit_code: Option<i32>,
    signal: Option<i32>,
    reason: Option<&str>,
) -> Option<CrashClass> {
    if let Some(raw_reason) = reason {
        let lower = raw_reason.trim().to_ascii_lowercase();
        match lower.as_str() {
            "oom" | "out-of-memory" | "out_of_memory" => return Some(CrashClass::ProcessOom),
            "unresponsive" | "watchdog" | "watchdog-timeout" | "watchdog_timeout" => {
                return Some(CrashClass::Watchdog);
            }
            "ipc-disconnected" | "ipc_disconnected" | "ipc-channel-closed" => {
                return Some(CrashClass::IpcDisconnect);
            }
            "panic" => return Some(CrashClass::Panic),
            "crashed" | "abnormal-exit" | "launch-failed" | "integrity-failure" => {
                return Some(CrashClass::FatalSignal);
            }
            "clean-exit" | "killed" => return None,
            _ => {}
        }
    }

    if let Some(sig) = signal {
        if is_fatal_crash_signal(sig) {
            return Some(CrashClass::FatalSignal);
        }
        return None;
    }

    // Standard Rust panic abort exit code (101) without a normal signal.
    if exit_code == Some(101) {
        return Some(CrashClass::Panic);
    }
    None
}

const fn is_fatal_crash_signal(sig: i32) -> bool {
    // 4=SIGILL, 5=SIGTRAP, 6=SIGABRT, 7=SIGBUS (Linux), 8=SIGFPE, 10=SIGBUS (macOS/BSD), 11=SIGSEGV.
    // Explicitly excludes 1=SIGHUP, 2=SIGINT, 9=SIGKILL, 15=SIGTERM.
    matches!(sig, 4 | 5 | 6 | 7 | 8 | 10 | 11)
}

/// Classifies free-form diagnostic text. `None` when it is not one of the known crash patterns.
/// Anchored to avoid false positives on routine operational logs (e.g. `"low-memory watchdog [warning]"`).
pub fn classify_crash(text: &str) -> Option<CrashClass> {
    let lower = text.to_ascii_lowercase();
    if let Some(structured) = classify_structured_log_line(&lower) {
        return structured;
    }
    if lower.contains("javascript heap out of memory")
        || lower.contains("reached heap limit")
        || lower.contains("fatal process out of memory")
        || lower.contains("fatal javascript out of memory")
        || lower.contains("ineffective mark-compacts near heap limit")
    {
        return Some(CrashClass::ProcessOom);
    }
    if is_watchdog_crash(&lower) {
        return Some(CrashClass::Watchdog);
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
    if is_rust_or_runtime_panic(&lower) {
        return Some(CrashClass::Panic);
    }
    if is_fatal_signal_text(&lower) {
        return Some(CrashClass::FatalSignal);
    }
    if is_ipc_disconnect_text(&lower) {
        return Some(CrashClass::IpcDisconnect);
    }
    None
}

/// Parses structured desktop renderer/child-process-gone log lines (`render process gone: <reason>`,
/// `crashclass=<class>`) so `clean-exit` and `killed` stay `None` and `oom`/`crashed`/`unresponsive`
/// map to their authoritative crash class instead of `IpcDisconnect`.
fn classify_structured_log_line(lower: &str) -> Option<Option<CrashClass>> {
    if let Some(idx) = lower.find("crashclass=") {
        let token = lower[idx + "crashclass=".len()..]
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')'))
            .next()
            .unwrap_or("");
        if let Some(cls) = parse_crash_class_token(token) {
            return Some(Some(cls));
        }
    }
    if let Some(idx) = lower.find("render process gone:") {
        let reason = lower[idx + "render process gone:".len()..]
            .trim_start()
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';'))
            .next()
            .unwrap_or("");
        if !reason.is_empty() {
            return Some(classify_exit(None, None, Some(reason)));
        }
    }
    None
}

fn parse_crash_class_token(token: &str) -> Option<CrashClass> {
    match token {
        "process_oom" => Some(CrashClass::ProcessOom),
        "watchdog" => Some(CrashClass::Watchdog),
        "v8_abort" => Some(CrashClass::V8Abort),
        "v8_check" => Some(CrashClass::V8Check),
        "node_fatal" => Some(CrashClass::NodeFatal),
        "node_check" => Some(CrashClass::NodeCheck),
        "panic" => Some(CrashClass::Panic),
        "signal" => Some(CrashClass::FatalSignal),
        "ipc_disconnect" => Some(CrashClass::IpcDisconnect),
        _ => None,
    }
}

fn is_watchdog_crash(lower: &str) -> bool {
    lower.contains("watchdog timeout")
        || lower.contains("watchdog kill")
        || lower.contains("killed by watchdog")
        || lower.contains("hang watchdog")
        || lower.contains("event-loop stall watchdog")
        || lower.contains("reason=unresponsive")
        || lower.contains("render process gone: unresponsive")
}

fn is_node_check(text: &str) -> bool {
    if text.contains("# Assertion failed:") {
        return true;
    }
    text.contains("node[") && text.contains("Assertion `") && text.contains("failed")
}

fn is_rust_or_runtime_panic(lower: &str) -> bool {
    (lower.contains("thread '") && lower.contains("panicked at "))
        || lower.contains("fatal runtime error:")
        || lower.contains("panic: runtime error:")
}

fn is_fatal_signal_text(lower: &str) -> bool {
    lower.contains("segmentation fault")
        || lower.contains("illegal instruction")
        || lower.contains("abort trap")
        || lower.contains("bus error")
        || [
            "sigsegv", "sigabrt", "sigbus", "sigill", "sigfpe", "sigtrap",
        ]
        .iter()
        .any(|sig| {
            lower.contains(&format!("terminated by signal {sig}"))
                || lower.contains(&format!("killed by signal {sig}"))
                || lower.contains(&format!("fatal signal {sig}"))
        })
}

fn is_ipc_disconnect_text(lower: &str) -> bool {
    lower.contains("err_ipc_channel_closed")
        || lower.contains("ipc channel closed")
        || lower.contains("ipc disconnected")
        || lower.contains("messageport closed")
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
        assert_eq!(CrashClass::ProcessOom.category(), CrashCategory::Oom);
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
        assert_eq!(classify_crash("terminated by signal SIGKILL"), None);
    }

    #[test]
    fn classifies_watchdog_panic_fatal_signal_and_ipc_disconnect_without_false_positives() {
        assert_eq!(
            classify_crash("event-loop stall watchdog triggered after 30s"),
            Some(CrashClass::Watchdog)
        );
        // Routine low-memory watchdog warnings / status lines must NOT classify as crashes!
        assert_eq!(
            classify_crash("low-memory watchdog [warning] (rss_high): rss=900 MiB"),
            None
        );
        assert_eq!(
            classify_crash("low-memory watchdog: off (GOAT2_LOW_MEMORY_WATCHDOG=0)"),
            None
        );

        // Rust panic beats trailing SIGABRT mention.
        assert_eq!(
            classify_crash(
                "thread 'tokio-runtime-worker' panicked at src/main.rs:42:5 (terminated by signal SIGABRT)"
            ),
            Some(CrashClass::Panic)
        );
        assert_eq!(classify_crash("don't panic during setup"), None);

        assert_eq!(
            classify_crash("child process terminated by signal SIGSEGV"),
            Some(CrashClass::FatalSignal)
        );
        assert_eq!(
            classify_crash("Segmentation fault (core dumped)"),
            Some(CrashClass::FatalSignal)
        );
        // Plain mention of SIGSEGV in tool output without crash framing stays None.
        assert_eq!(classify_crash("test checked SIGSEGV handler ok"), None);

        assert_eq!(
            classify_crash("Error [ERR_IPC_CHANNEL_CLOSED]: Channel closed"),
            Some(CrashClass::IpcDisconnect)
        );
        assert_eq!(
            classify_crash("main window render process gone: crashed exit=11 crashClass=signal"),
            Some(CrashClass::FatalSignal)
        );
        assert_eq!(
            classify_crash("main window render process gone: oom exit=137 crashClass=process_oom"),
            Some(CrashClass::ProcessOom)
        );
        assert_eq!(
            classify_crash(
                "main window render process gone: unresponsive exit=0 crashClass=watchdog"
            ),
            Some(CrashClass::Watchdog)
        );
        assert_eq!(
            classify_crash("main window render process gone: clean-exit exit=0"),
            None
        );
        assert_eq!(
            classify_crash("main window render process gone: killed exit=137, reload in 500 ms"),
            None
        );
        assert_eq!(classify_crash("peer disconnected cleanly"), None);
    }

    #[test]
    fn structured_exit_classification_handles_signals_and_electron_reasons() {
        assert_eq!(
            classify_exit(None, None, Some("oom")),
            Some(CrashClass::ProcessOom)
        );
        assert_eq!(
            classify_exit(None, None, Some("unresponsive")),
            Some(CrashClass::Watchdog)
        );
        assert_eq!(
            classify_exit(None, None, Some("crashed")),
            Some(CrashClass::FatalSignal)
        );
        assert_eq!(
            classify_exit(None, None, Some("ipc-disconnected")),
            Some(CrashClass::IpcDisconnect)
        );
        assert_eq!(classify_exit(Some(0), None, Some("clean-exit")), None);
        assert_eq!(classify_exit(Some(137), Some(9), Some("killed")), None);
        assert_eq!(
            classify_exit(None, Some(11), None),
            Some(CrashClass::FatalSignal)
        );
        assert_eq!(classify_exit(None, Some(15), None), None);
        assert_eq!(
            classify_exit(Some(101), None, None),
            Some(CrashClass::Panic)
        );
    }

    #[test]
    fn unknown_serde_variant_deserializes_for_mesh_forward_compat() {
        let got: CrashClass = serde_json::from_str("\"future_crash_kind\"").unwrap();
        assert_eq!(got, CrashClass::Unknown);
        assert_eq!(got.category(), CrashCategory::Unknown);
    }

    #[test]
    fn summary_counts_classes_and_drops_unknown_lines() {
        let summary = summarize(["ok", "FATAL ERROR: no", "Reached heap limit"]).unwrap();
        assert_eq!(summary.counts.get(&CrashClass::NodeFatal), Some(&1));
        assert_eq!(summary.counts.get(&CrashClass::ProcessOom), Some(&1));
        assert_eq!(summary.latest, Some(CrashClass::ProcessOom));
    }
}
