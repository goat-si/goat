//! One home for the refusals of options GOAT 2 accepts in a schema but has not shipped yet: the MCP
//! router (goat2-host-mcp), the host effects and command paths (goat2-host-core), the remote
//! prechecks and the WebSocket feed router (goat2-host-ws) all refuse with these texts, so each
//! wording lives once. Every `Unshipped::<Variant>` use counts toward the
//! `unwired-stub-placeholders` ratchet (`scripts/lib/ratchet-source.ts` `UNSHIPPED_HOME`): shipping
//! an option removes its variant and its uses, never only the text.

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};

/// An option or feed a caller can ask for that this host does not serve yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unshipped {
    /// `thread.fork` from a checkpoint source point.
    CheckpointFork,
    /// `thread.merge_back` from a checkpoint source point.
    CheckpointMergeBack,
    /// A `watch_*` feed this host does not provide.
    Feed,
}

impl Unshipped {
    /// The reason every refusal carries.
    pub const REASON: &'static str = "not_available";

    /// The refusal text, byte-identical on every path that refuses this option.
    pub const fn message(self) -> &'static str {
        match self {
            Self::CheckpointFork => "checkpoint fork is not available yet",
            Self::CheckpointMergeBack => "checkpoint merge-back is not available yet",
            Self::Feed => "this feed is not available yet",
        }
    }

    /// The agent-surface error: `unavailable` / `not_available`, never retryable (asking again
    /// cannot succeed until the option ships).
    pub fn surface_error(self) -> SurfaceError {
        SurfaceError::new(ErrorCode::Unavailable, Self::REASON, self.message(), false)
    }

    /// [Self::surface_error] as a result.
    pub fn surface(self) -> SurfaceResult {
        SurfaceResult::Error {
            error: self.surface_error(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_unavailable_not_available_and_never_retryable() {
        let SurfaceResult::Error { error } = Unshipped::CheckpointFork.surface() else {
            panic!("an unshipped option is refused");
        };
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert_eq!(error.reason, "not_available");
        assert_eq!(error.message, "checkpoint fork is not available yet");
        assert!(!error.retryable);
        assert!(error.details.is_none());
    }
}
