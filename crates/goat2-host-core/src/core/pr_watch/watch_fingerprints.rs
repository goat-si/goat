/// A full read at least every fifth poll catches edits absent from the fingerprint.
pub(super) const FULL_READ_INTERVAL: u8 = 5;

pub(super) fn needs_full_read(
    previous: Option<&str>,
    current: Option<&str>,
    skipped: u8,
    force: bool,
) -> bool {
    force
        || previous.is_none()
        || current.is_none()
        || previous != current
        || skipped >= FULL_READ_INTERVAL - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_fingerprint_skips_but_change_missing_and_deadline_read() {
        assert!(!needs_full_read(Some("same"), Some("same"), 0, false));
        assert!(needs_full_read(Some("same"), Some("changed"), 0, false));
        assert!(needs_full_read(Some("same"), None, 0, false));
        assert!(needs_full_read(None, Some("same"), 0, false));
        assert!(needs_full_read(Some("same"), Some("same"), 0, true));
    }

    #[test]
    fn periodic_full_read_is_not_postponed_by_unchanged_polls() {
        for skipped in 0..FULL_READ_INTERVAL - 1 {
            assert!(!needs_full_read(Some("same"), Some("same"), skipped, false));
        }
        assert!(needs_full_read(
            Some("same"),
            Some("same"),
            FULL_READ_INTERVAL - 1,
            false
        ));
    }
}
