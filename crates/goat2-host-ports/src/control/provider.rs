//! The provider instance id check (moved from goat2-host `control/provider.rs`, PART_HOT Wave 2 W2-ports):
//! the settings validators and the host's `provider.*` handlers use it.

/// Validates a provider instance id: 1..=64 ASCII chars, starts with an ASCII letter,
/// followed by ASCII alphanumeric, `_`, or `-`.
pub fn validate_instance_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
