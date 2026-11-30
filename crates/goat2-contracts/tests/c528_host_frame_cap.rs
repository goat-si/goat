//! C5-28: the host frame cap and the producer budgets that keep frames under it.
use goat2_contracts::limits::*;

/// The cap mirrors the client message cap, and every producer budget the cap's doc names leaves
/// room for a frame's envelope even when JSON escapes every byte as six (\u0001).
#[test]
#[allow(clippy::assertions_on_constants)] // the budgets are constants on purpose: this pins them
fn producer_budgets_fit_under_the_host_frame_cap() {
    assert_eq!(HOST_FRAME_MAX_BYTES, WS_MAX_CLIENT_MESSAGE_BYTES);
    for budget in [
        REPLAY_MAX_BYTES,
        INBOX_PART_MAX_BYTES,
        WORKSPACE_FILE_CONTENTS_MAX_BYTES,
        WORKSPACE_GIT_STATUS_MAX_PATH_BYTES,
    ] {
        assert!(budget * 6 < HOST_FRAME_MAX_BYTES, "{budget}");
    }
    assert!(BLOB_THRESHOLD_BYTES * 6 < REPLAY_MAX_BYTES);
}
