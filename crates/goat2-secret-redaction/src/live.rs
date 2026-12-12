//! Live secret values: exact values the host handed to a running child process (project secrets
//! injected into a script's environment, P15-PR5). While a registration lives, every redaction call
//! in this crate ([crate::redact_text], [crate::redact_diagnostic] and their variants) replaces the
//! value too, so text GOAT stores (tool output, script log lines, diagnostics) never holds it, even
//! when the value has no credential shape the ruleset could recognise.
//!
//! Values stay in memory only. Dropping a [LiveSecret] removes its entry and zeroes both copies.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, RwLock};

/// Values shorter than this many bytes are not registered: every redaction call in the process
/// replaces a registered value, so a short one (`root`, `true`, a port) would rewrite unrelated
/// text of every thread while it is registered. Shorter values still reach the child; the shared
/// ruleset is all that redacts them.
pub const MIN_LIVE_SECRET_BYTES: usize = 8;

struct Entry {
    id: u64,
    value: Vec<u8>,
}

/// Registered values, longest first so a value that contains another is replaced whole.
static LIVE: LazyLock<RwLock<Vec<Entry>>> = LazyLock::new(|| RwLock::new(Vec::new()));
/// Entries in [LIVE]; read without the lock so redaction with nothing registered costs one load.
static LIVE_COUNT: AtomicUsize = AtomicUsize::new(0);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// One registered value. Dropping it unregisters the value. `Debug` never shows it.
pub struct LiveSecret {
    id: u64,
}

impl std::fmt::Debug for LiveSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveSecret(<redacted>)")
    }
}

/// Registers `value` until the returned guard drops. Values shorter than
/// [MIN_LIVE_SECRET_BYTES] are refused (`None`).
pub fn register_live_secret(value: &str) -> Option<LiveSecret> {
    if value.len() < MIN_LIVE_SECRET_BYTES {
        return None;
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut live = LIVE.write().unwrap_or_else(|p| p.into_inner());
    let at = live
        .iter()
        .position(|entry| entry.value.len() < value.len())
        .unwrap_or(live.len());
    live.insert(
        at,
        Entry {
            id,
            value: value.as_bytes().to_vec(),
        },
    );
    LIVE_COUNT.store(live.len(), Ordering::SeqCst);
    Some(LiveSecret { id })
}

impl Drop for LiveSecret {
    fn drop(&mut self) {
        let mut live = LIVE.write().unwrap_or_else(|p| p.into_inner());
        if let Some(at) = live.iter().position(|entry| entry.id == self.id) {
            let mut entry = live.remove(at);
            zero(&mut entry.value);
        }
        LIVE_COUNT.store(live.len(), Ordering::SeqCst);
    }
}

fn zero(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(&mut *bytes);
    std::sync::atomic::compiler_fence(Ordering::SeqCst);
}

/// How many values are registered right now.
pub fn live_secret_count() -> usize {
    LIVE_COUNT.load(Ordering::SeqCst)
}

/// `text` with only the registered values replaced (no ruleset): for output that another redactor
/// already passed, to be sure a live value never survives its early returns.
pub fn redact_live_values(text: &str, replacement: &str) -> String {
    redact_live(text, replacement.as_bytes()).unwrap_or_else(|| text.to_owned())
}

/// `text` with every registered value replaced by `replacement`; `None` when nothing is registered
/// or nothing matched. Registered values are valid UTF-8 and start on a character boundary, so a match
/// never splits a character and the result stays UTF-8.
pub(crate) fn redact_live(text: &str, replacement: &[u8]) -> Option<String> {
    if LIVE_COUNT.load(Ordering::SeqCst) == 0 || text.is_empty() {
        return None;
    }
    let live = LIVE.read().unwrap_or_else(|p| p.into_inner());
    let bytes = text.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let hit = live
            .iter()
            .find(|entry| rest.starts_with(&entry.value))
            .map(|entry| entry.value.len());
        match hit {
            Some(len) => {
                let out = out.get_or_insert_with(|| Vec::with_capacity(bytes.len()));
                out.extend_from_slice(&bytes[copied..at]);
                out.extend_from_slice(replacement);
                at += len;
                copied = at;
            }
            None => at += 1,
        }
    }
    let mut out = out?;
    out.extend_from_slice(&bytes[copied..]);
    Some(
        String::from_utf8(out)
            .unwrap_or_else(|bad| String::from_utf8_lossy(bad.as_bytes()).into_owned()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test: the registry is process-wide, so a second test registering in parallel would make
    // the counts below race.
    #[test]
    fn a_live_value_is_redacted_while_registered_and_only_then() {
        const VALUE: &str = "live-canary-Qx7Lm2";
        const LONGER: &str = "live-canary-Qx7Lm2-and-more";
        let before = live_secret_count();
        assert!(
            register_live_secret("seven77").is_none(),
            "short values are refused"
        );
        assert!(!crate::redact_text(&format!("a {VALUE} b")).contains("[REDACTED]"));

        let guard = register_live_secret(VALUE).unwrap();
        assert_eq!(live_secret_count(), before + 1);
        assert!(!format!("{guard:?}").contains(VALUE));
        let redacted = crate::redact_text(&format!("x={VALUE}; y={VALUE}"));
        assert_eq!(redacted, "x=[REDACTED]; y=[REDACTED]");
        assert!(!crate::redact_diagnostic(&format!("failed: {VALUE}")).contains(VALUE));
        assert_eq!(redact_live_values(&format!("<{VALUE}>"), "***"), "<***>");
        assert_eq!(
            crate::redact_text_with_replacement(&format!("é{VALUE}é"), "***"),
            "é***é"
        );

        // Longest first: a value containing another is replaced whole.
        let longer = register_live_secret(LONGER).unwrap();
        assert_eq!(crate::redact_text(&format!("<{LONGER}>")), "<[REDACTED]>");
        drop(longer);

        drop(guard);
        assert_eq!(live_secret_count(), before);
        assert_eq!(
            crate::redact_text(&format!("a {VALUE} b")),
            format!("a {VALUE} b"),
            "an unregistered value is left alone"
        );
    }
}
