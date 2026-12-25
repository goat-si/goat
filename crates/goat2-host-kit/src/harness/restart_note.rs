//! What a parent agent reads about a child the host restart cut off.

/// Stands before the last text of such a child: its last step may have finished.
pub const RESTART_DUPLICATE_NOTE: &str = "The host restarted while this child was working. Its last step may already have taken effect. Check the workspace and any outside system before running the same work again.";

/// The summary of a child without a report whose run the restart ended. The note comes first, so a
/// size limit never removes it.
pub fn cut_off_summary(last_text: &str) -> String {
    if last_text.trim().is_empty() {
        RESTART_DUPLICATE_NOTE.to_owned()
    } else {
        format!("{RESTART_DUPLICATE_NOTE}\n\n{last_text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES;

    #[test]
    fn the_note_comes_first_and_survives_the_size_limit() {
        assert_eq!(cut_off_summary(" "), RESTART_DUPLICATE_NOTE);
        assert_eq!(
            cut_off_summary("last text"),
            format!("{RESTART_DUPLICATE_NOTE}\n\nlast text")
        );
        let long = cut_off_summary(&"가".repeat(CHILD_SUMMARY_MAX_BYTES));
        let cut = goat2_contracts::text::clamp_bytes(&long, CHILD_SUMMARY_MAX_BYTES);
        assert!(cut.starts_with(RESTART_DUPLICATE_NOTE) && cut.len() <= CHILD_SUMMARY_MAX_BYTES);
    }
}
