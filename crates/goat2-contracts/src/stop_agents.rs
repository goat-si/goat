//! `stop_agents` (C5-12): stop chosen agents of one thread, each fenced by the run the client saw.
//!
//! GOAT 2-only, requested by P3-A (agents view); shape agreed with lane E (host owner) and E2
//! (who builds the host part). The rules on [crate::ClientFrame::StopAgents] are requirements for
//! that host: today's real host refuses the command with `not_available`.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

use crate::card::EngineDriver;
use crate::ids::{RunId, ThreadId};

/// Most targets one `stop_agents` may name (and results it answers with).
pub const STOP_AGENTS_MAX_TARGETS: usize = 256;

/// One agent a `stop_agents` command names. Closed: an unknown `kind`, a missing field or an
/// extra field refuses the whole frame. `expectedRunId` is required because a client offers Stop
/// only for an agent it saw active, and the host stops nothing but that run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum StopAgentTarget {
    /// An app-owned child thread of the command's `threadId`; `expectedRunId` is the child's run
    /// the client saw active.
    Thread {
        thread_id: ThreadId,
        expected_run_id: RunId,
    },
    /// A provider-native subagent of the command's thread (`NativeAgentSummary`): `driver` and
    /// `subagentId` as there (1..=256 UTF-16 units), and `expectedRunId` the parent's run the
    /// subagent belongs to (`NativeAgentSummary.runId`).
    Native {
        driver: EngineDriver,
        #[serde(with = "crate::log::native_agent_fields::id")]
        #[ts(as = "String")]
        #[schemars(with = "String", length(min = 1, max = 256))]
        subagent_id: String,
        expected_run_id: RunId,
    },
}

crate::open_enum! {
    /// How one target of a `stop_agents` ended up; the UI owns the sentences. Open: a newer host
    /// may add values, which an older client shows as not stopped.
    pub enum StopAgentStatus => StopAgentStatusKnown {
    /// The fenced run reached its terminal outcome: a thread target's `run.finished`, a native
    /// target's terminal subagent item status.
    Stopped => "stopped",
    /// The stop was delivered but the run was not terminal within the host's 10 s wait; follow
    /// the card / item stream for the outcome.
    Stopping => "stopping",
    /// `expectedRunId` is not the active run (another run, or none); nothing was stopped.
    NotRunning => "not_running",
    /// The driver cannot stop a single native subagent.
    Unsupported => "unsupported",
    /// The stop could not be delivered (engine error), or the target is not this thread's agent;
    /// nothing was stopped by this command.
    Failed => "failed",
    }
}

/// One entry of `CommandValue.stopAgents`, in the order of the request's targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StopAgentResult {
    /// The target as the request named it.
    pub target: StopAgentTarget,
    pub status: StopAgentStatus,
    /// The run that was stopped or is stopping (`stopped` / `stopping`). Absent otherwise; never
    /// null.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "RunId")]
    pub run_id: Option<RunId>,
}

/// `stop_agents.targets`: 1..=256 entries, each agent named once (a child thread by `threadId`, a
/// native subagent by `driver` and `subagentId`, whatever its `expectedRunId`). JSON Schema's
/// `uniqueItems` cannot express that; serde is authoritative.
pub(crate) fn targets<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<StopAgentTarget>, D::Error> {
    let v = Vec::<StopAgentTarget>::deserialize(d)?;
    if v.is_empty() || v.len() > STOP_AGENTS_MAX_TARGETS {
        return Err(de::Error::custom("invalid stop_agents targets"));
    }
    let mut seen = std::collections::HashSet::new();
    for t in &v {
        let key = match t {
            StopAgentTarget::Thread { thread_id, .. } => (None, thread_id.as_str()),
            StopAgentTarget::Native {
                driver,
                subagent_id,
                ..
            } => (Some(driver), subagent_id.as_str()),
        };
        if !seen.insert(key) {
            return Err(de::Error::custom("invalid stop_agents targets"));
        }
    }
    Ok(v)
}

/// `CommandValue.stopAgents`: absent-only (never null), at most 256 entries.
pub(crate) mod results {
    use super::*;
    pub fn serialize<S: Serializer>(
        v: &Option<Vec<StopAgentResult>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match v {
            Some(v) if v.len() > STOP_AGENTS_MAX_TARGETS => {
                Err(ser::Error::custom("too many stop_agents results"))
            }
            _ => v.serialize(s),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<StopAgentResult>>, D::Error> {
        let v = Vec::<StopAgentResult>::deserialize(d)?;
        if v.len() > STOP_AGENTS_MAX_TARGETS {
            return Err(de::Error::custom("too many stop_agents results"));
        }
        Ok(Some(v))
    }
}
