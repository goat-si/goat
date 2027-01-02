//! Detection and refusal of literal vault fill-marker placeholders (for example `[filled from ...]`)
//! when an agent attempts to type, paste, or write them into an input field.
//!
//! Pure linear-time scanner (O(n), zero backtracking regex) so untrusted inputs of any size stay
//! bounded and deterministic.

/// Stable machine-readable refusal code returned when a fill-marker placeholder is rejected.
pub const FILL_MARKER_REFUSED_CODE: &str = "fill_marker_refused";

/// Guidance message attached to typed fill-marker refusal errors.
pub const FILL_MARKER_GUIDANCE: &str = "Never type or paste vault fill-marker placeholders such as '[filled from ...]' into input fields. Use tab.fillSecret, tab.fillLogin, or tab.fillOneTimeCode (or app.fillSecret / phone.fillSecret) to inject credentials directly from the Vault.";

/// Fixed error message returned when a fill-marker placeholder is rejected.
pub const FILL_MARKER_ERROR_MESSAGE: &str =
    "Refused to type or paste a literal vault fill-marker placeholder; nothing was sent.";

/// Maximum byte span allowed inside `[...]` for a fill-marker placeholder match.
const MAX_MARKER_INNER_BYTES: usize = 256;

/// Canonical ASCII prefixes recognized inside `[...]` (matched case-insensitively after trimming
/// leading ASCII whitespace inside the brackets).
const MARKER_PREFIXES: &[&str] = &[
    "filled from",
    "filled-from",
    "filled_from",
    "vault-filled",
    "vault filled",
];

/// Structured refusal returned by [refuse_vault_fill_marker].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{FILL_MARKER_ERROR_MESSAGE}")]
pub struct FillMarkerError {
    pub code: &'static str,
    pub guidance: &'static str,
}

impl FillMarkerError {
    pub const fn new() -> Self {
        Self {
            code: FILL_MARKER_REFUSED_CODE,
            guidance: FILL_MARKER_GUIDANCE,
        }
    }
}

impl Default for FillMarkerError {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns `true` if `text` contains a literal vault fill-marker placeholder such as
/// `[filled from vault]`, `[filled from saved login]`, or `[filled from ...]`.
pub fn contains_vault_fill_marker(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'[' {
            i += 1;
            continue;
        }
        let inner_start = i + 1;
        let scan_end = bytes.len().min(inner_start + MAX_MARKER_INNER_BYTES + 1);
        let mut close_at = None;
        for (offset, &b) in bytes[inner_start..scan_end].iter().enumerate() {
            if b == b'\n' || b == b'\r' || b == b'[' {
                break;
            }
            if b == b']' {
                close_at = Some(inner_start + offset);
                break;
            }
        }
        if let Some(end) = close_at {
            let inner = &text[inner_start..end];
            if matches_marker_body(inner) {
                return true;
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    false
}

/// Rejects `text` with a typed [FillMarkerError] if it contains a literal vault fill-marker.
pub fn refuse_vault_fill_marker(text: &str) -> Result<(), FillMarkerError> {
    if contains_vault_fill_marker(text) {
        Err(FillMarkerError::new())
    } else {
        Ok(())
    }
}

fn matches_marker_body(inner: &str) -> bool {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Collapse runs of Unicode whitespace (including NBSP and repeated spaces) into a single space.
    let mut normalized = String::with_capacity(trimmed.len());
    let mut prev_ws = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                normalized.push(' ');
                prev_ws = true;
            }
        } else {
            normalized.push(ch.to_ascii_lowercase());
            prev_ws = false;
        }
    }
    for prefix in MARKER_PREFIXES {
        if let Some(rest) = normalized.strip_prefix(prefix) {
            if rest.is_empty() {
                return true;
            }
            let next = rest.as_bytes()[0];
            if next.is_ascii_whitespace() || matches!(next, b':' | b'-' | b'_' | b'/' | b'(') {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_literal_vault_fill_markers_and_returns_typed_guidance() {
        for sample in [
            "[filled from vault]",
            "[filled from ...]",
            "[FILLED FROM saved login \"GitHub\"]",
            "[  filled from credential store  ]",
            "[filled\u{00A0} from  vault]",
            "prefix [filled from vault: api-key] suffix",
            "Bearer [filled-from-vault: prod]",
            "[vault-filled: password]",
            "[vault filled]",
        ] {
            let err = refuse_vault_fill_marker(sample).expect_err(sample);
            assert_eq!(err.code, FILL_MARKER_REFUSED_CODE);
            assert!(err.guidance.contains("fillSecret"));
            assert!(err.guidance.contains("fillLogin"));
        }
    }

    #[test]
    fn allows_ordinary_prose_and_unrelated_brackets() {
        for sample in [
            "The form was filled from top to bottom.",
            "filled from vault without brackets",
            "[redacted]",
            "[ok]",
            "[filled form submitted]",
            "[filled from\nmultiline should not match]",
            "hello world",
            "",
        ] {
            assert!(refuse_vault_fill_marker(sample).is_ok(), "{sample}");
        }
    }
}
