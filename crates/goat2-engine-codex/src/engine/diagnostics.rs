//! Diagnostic references and bounded tails of a Codex child's output.

use super::*;

pub(super) fn tail(text: &str, max: usize) -> &str {
    let start = text.len().saturating_sub(max);
    let start = (start..=text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
    &text[start..]
}

/// How the process ended, for a fixed reason: "status 1", "signal 9" or "status unknown".
pub(super) fn status_text(summary: &crate::process::ExitSummary) -> String {
    let Some(status) = summary.status else {
        return "status unknown".into();
    };
    if let Some(code) = status.code() {
        return format!("status {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    "status unknown".into()
}

/// Most of Codex's stderr a diagnostic keeps (its last lines).
pub(super) const DIAGNOSTIC_BYTES: usize = 8000;

/// Hand Codex's stderr (scrubbed) to the diagnostics sink; returns the "; details: diag <id>"
/// suffix for the reason, or nothing when there is no sink or no stderr.
pub(crate) fn diagnostic_ref(
    options: &CodexEngineOptions,
    redact: &Redactor,
    thread_id: &str,
    what: &'static str,
    stderr: &str,
) -> String {
    let Some(sink) = &options.diagnostics else {
        return String::new();
    };
    // Scrubbed whole, then cut at a line start: a cut through a key could leave a part the
    // scrub no longer recognises (API-key final review).
    let scrubbed = redact.diagnostic(stderr);
    let text = line_tail(&scrubbed, DIAGNOSTIC_BYTES);
    if text.trim().is_empty() {
        return String::new();
    }
    let id = diagnostic_id();
    let kept = sink(CodexDiagnostic {
        id: id.clone(),
        thread_id: thread_id.to_string(),
        what,
        text: text.to_string(),
    });
    if kept {
        format!("; details: diag {id}")
    } else {
        String::new()
    }
}

/// The last `max` bytes of `text` from a line start (the partial first line is left out).
pub(super) fn line_tail(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let cut = tail(text, max);
    cut.find('\n').map_or("", |i| &cut[i + 1..])
}

/// A short id for finding a diagnostic in the host log: 8 hex characters from the time and a
/// process counter.
pub(super) fn diagnostic_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mixed = (now ^ n.rotate_left(40)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    format!("{:08x}", (mixed >> 32) as u32)
}
