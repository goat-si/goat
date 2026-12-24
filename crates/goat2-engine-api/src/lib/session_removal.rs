//! Removing one session from an engine's own store, for a confirmed connector disconnect
//! (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).

use std::collections::BTreeSet;
use std::path::PathBuf;

use goat2_contracts::EngineRef;
use serde::{Deserialize, Serialize};

use super::ProviderTarget;

/// Engines that stamp whole seconds round down, so a run's first message can look this much older
/// than the run. Nothing is allowed after a run's end: the person can open the session right then.
const ROUNDING_MS: i64 = 1_000;

/// One session GOAT started, and what GOAT's log knows of it. The person can continue the same
/// session in the engine's own app, and those turns are theirs: an engine must not remove a session
/// that holds a turn this does not explain.
#[derive(Debug, Clone)]
pub struct SessionRemoval {
    pub session: EngineRef,
    pub target: ProviderTarget,
    pub history: SessionHistory,
}

/// What GOAT's log knows of the turns in a session. Ids and times only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionHistory {
    /// The engine's ids of the turns GOAT started, here and in the threads this one was forked from.
    pub turns: BTreeSet<String>,
    /// Start and end (Unix milliseconds) of the thread's runs.
    pub runs: Vec<(i64, i64)>,
    /// The same for the threads this one was forked from. A native fork copies their turns, and some
    /// engines give the copies new ids.
    pub inherited_runs: Vec<(i64, i64)>,
    /// Sessions the engine started for its own subagents in this thread.
    pub subagents: BTreeSet<String>,
}

impl SessionHistory {
    /// Whether one of the thread's runs was going on at `at_ms`.
    pub fn during_run(&self, at_ms: i64) -> bool {
        during(&self.runs, at_ms)
    }

    /// The same for the threads this one was forked from.
    pub fn during_inherited_run(&self, at_ms: i64) -> bool {
        during(&self.inherited_runs, at_ms)
    }
}

fn during(runs: &[(i64, i64)], at_ms: i64) -> bool {
    runs.iter()
        .any(|(start, end)| at_ms >= start.saturating_sub(ROUNDING_MS) && at_ms <= *end)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionRemoved {
    /// The session is gone. `databases` still hold its deleted rows until they are compacted.
    Removed { databases: Vec<PathBuf> },
    /// The engine has no such session where it keeps them now. It can have been deleted before, or be
    /// in a home folder that is no longer set. `databases` as above: an earlier removal may have
    /// stopped before they were compacted.
    Missing { databases: Vec<PathBuf> },
    /// Kept: someone used it outside GOAT.
    UsedElsewhere,
    /// Kept: what it holds could not be compared with GOAT's log.
    NotComparable,
    /// Kept: GOAT cannot remove sessions of this engine.
    Unsupported,
}
