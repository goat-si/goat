//! Batched read marks (mark_read_many): the entries a client sends and what the host could not mark.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::limits::MARK_READ_MANY_MAX;
use crate::{AgentSurfaceErrorCode, ThreadId};

/// One thread's read position, as mark_read carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadMark {
    pub thread_id: ThreadId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
}

/// A thread of the batch that was not marked, with the code and reason mark_read would refuse it with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadMarkFailure {
    pub thread_id: ThreadId,
    pub code: AgentSurfaceErrorCode,
    pub reason: String,
}

/// Result of mark_read_many: every thread of the batch absent from failed was marked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarkReadManyResult {
    pub failed: Vec<ReadMarkFailure>,
}

/// 1 to [MARK_READ_MANY_MAX] entries.
pub(crate) fn bounded_read_marks<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<ReadMark>, D::Error> {
    let entries = Vec::<ReadMark>::deserialize(d)?;
    if (1..=MARK_READ_MANY_MAX).contains(&entries.len()) {
        Ok(entries)
    } else {
        Err(serde::de::Error::custom(
            "entries must hold 1 to 500 read marks",
        ))
    }
}
