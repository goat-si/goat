//! Machine alias normalization, shared by the remote update coordinator (`goat2_host::remote_update`)
//! and the fleet updater (goat2-host-service); moved out of `remote_update.rs` (PART_HOT Wave 2).

/// Normalizes a machine alias (trims whitespace, lowercases ASCII, strips trailing DNS dots and
/// surrounding IPv6 brackets). Returns `None` when empty.
pub fn normalize_alias(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}
