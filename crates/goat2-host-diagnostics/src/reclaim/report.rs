//! The areas, when their entries go, and what the passes over each did.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::DAY;
use super::tree::Reads;

pub(super) const MIB: u64 = 1024 * 1024;

/// Passes in a row that load may hold back.
pub const MAX_HELD: u32 = 4;

/// Passes in a row with work left and nothing removed before the diagnostics warn.
pub const STALLED_AFTER: u32 = 3;

/// An area above its high mark for this long is a warning, whatever keeps it there.
const HIGH_FOR_LONG: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// A thread is tried once a day, so this is the third failure.
const STUCK_FOR_LONG: Duration = Duration::from_secs(2 * 24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    AgentTemp,
    AgentCaches,
    AgentLogs,
    AgentConversations,
}

/// When entries of an area go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    pub max_idle: Duration,
    /// Never within this time, whatever the sizes.
    pub min_idle: Duration,
    pub high_bytes: u64,
    pub low_bytes: u64,
}

impl Area {
    pub const ALL: [Self; 4] = [
        Self::AgentTemp,
        Self::AgentCaches,
        Self::AgentLogs,
        Self::AgentConversations,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentTemp => "agent_temp",
            Self::AgentCaches => "agent_caches",
            Self::AgentLogs => "agent_logs",
            Self::AgentConversations => "agent_conversations",
        }
    }

    /// The reference scan reads every conversation; its database and write-ahead log show its use.
    pub(super) fn reads(self) -> Reads {
        if self == Self::AgentConversations {
            Reads::Ignore
        } else {
            Reads::Count
        }
    }

    pub fn rules(self) -> Rules {
        let (high, low) = match self {
            Self::AgentTemp => (1024 * MIB, 512 * MIB),
            Self::AgentCaches => (8192 * MIB, 4096 * MIB),
            Self::AgentLogs => (100 * MIB, 50 * MIB),
            Self::AgentConversations => (8192 * MIB, 4096 * MIB),
        };
        Rules {
            max_idle: 7 * DAY,
            min_idle: DAY,
            high_bytes: high,
            low_bytes: low,
        }
    }
}

/// What the passes over one area did, kept on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AreaReport {
    /// Unix seconds.
    pub last_pass_at: Option<u64>,
    pub last_progress_at: Option<u64>,
    /// Bytes of the entries that may be removed at some time, before and after the last pass.
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub bytes_reclaimed: u64,
    pub removed: u64,
    /// Entries that should have gone in the last pass and are still there.
    pub remaining: u64,
    /// Why entries stayed, with how many each.
    pub skipped: BTreeMap<String, u64>,
    /// Passes in a row that host pressure held back.
    pub consecutive_skips: u32,
    /// Passes in a row that left work and removed nothing.
    pub consecutive_stalls: u32,
    /// The area was above its high mark after the last pass.
    pub over_high_mark: bool,
    /// Since when, without a break.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub over_high_mark_since: Option<u64>,
    /// Threads only: since when some could not be compacted, at least every other day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stuck_since: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_stuck_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_reference_scan_at: Option<u64>,
    /// That scan could not read everything, so nothing is known.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reference_scan_failed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl AreaReport {
    /// Entries past their limit that are actionable now (excluding entries merely waiting for the
    /// next scheduled reference scan cadence or minimum byte threshold).
    pub(crate) fn actionable_remaining(&self) -> u64 {
        let deferred = self
            .skipped
            .get("reference_scan_not_due")
            .copied()
            .unwrap_or(0);
        self.remaining.saturating_sub(deferred)
    }

    pub(super) fn warn(&mut self, area: &str) {
        let why: Vec<String> = self
            .skipped
            .iter()
            .map(|(k, n)| format!("{k}: {n}"))
            .collect();
        self.warning = if self.consecutive_stalls >= STALLED_AFTER {
            Some(format!(
                "{area}: {} bytes and {} entries past their limit{}, but {} passes in a row removed \
                 nothing ({}).",
                self.bytes_after,
                self.actionable_remaining(),
                if self.over_high_mark {
                    ", above the high mark"
                } else {
                    ""
                },
                self.consecutive_stalls,
                why.join(", ")
            ))
        } else if let (Some(since), Some(now)) = (self.over_high_mark_since, self.last_pass_at)
            && now.saturating_sub(since) >= HIGH_FOR_LONG.as_secs()
        {
            Some(format!(
                "{area}: above the high mark for {} days with {} bytes; the rest was used too lately or \
                 stayed for a reason ({}).",
                now.saturating_sub(since) / DAY.as_secs(),
                self.bytes_after,
                why.join(", ")
            ))
        } else if let (Some(since), Some(now)) = (self.stuck_since, self.last_pass_at)
            && now.saturating_sub(since) >= STUCK_FOR_LONG.as_secs()
        {
            Some(format!(
                "{area}: some could not be compacted for {} days; the host log names them.",
                now.saturating_sub(since) / DAY.as_secs()
            ))
        } else if self.consecutive_skips > 4 * MAX_HELD {
            Some(format!(
                "{area}: host pressure held back {} passes in a row.",
                self.consecutive_skips
            ))
        } else {
            None
        };
    }
}

/// Every area by name; `threads` is the compaction of idle threads.
pub type ReclaimReport = BTreeMap<String, AreaReport>;
