//! Removing one session from an engine's own store, for a confirmed connector disconnect
//! (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).

use std::collections::BTreeSet;
use std::path::PathBuf;

use goat2_contracts::EngineRef;

use super::ProviderTarget;

/// How far outside a run's recorded times a message of that run can be stamped by the engine.
const WINDOW_MARGIN_MS: i64 = 60_000;

/// One session GOAT started, and what GOAT's log knows of it. The person can continue the same
/// session in the engine's own app, and those turns are theirs: an engine must not remove a session
/// that holds a turn this does not explain.
#[derive(Debug, Clone)]
pub struct SessionRemoval {
    pub session: EngineRef,
    pub target: ProviderTarget,
    /// The engine's ids of the turns GOAT started.
    pub known_turns: BTreeSet<String>,
    /// Start and end (Unix milliseconds) of the runs GOAT recorded.
    pub runs: Vec<(i64, i64)>,
}

impl SessionRemoval {
    /// Whether GOAT was running a turn at `at_ms`.
    pub fn explains(&self, at_ms: i64) -> bool {
        self.runs.iter().any(|(start, end)| {
            at_ms >= start.saturating_sub(WINDOW_MARGIN_MS)
                && at_ms <= end.saturating_add(WINDOW_MARGIN_MS)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionRemoved {
    /// The session is gone. `databases` still hold its deleted rows until they are compacted.
    Removed { databases: Vec<PathBuf> },
    /// The engine has no such session. `databases` as above: an earlier removal may have stopped
    /// before they were compacted.
    Missing { databases: Vec<PathBuf> },
    /// Kept: someone used it outside GOAT.
    UsedElsewhere,
    /// Kept: what it holds could not be compared with GOAT's log.
    NotComparable,
    /// Kept: GOAT cannot remove sessions of this engine.
    Unsupported,
}
