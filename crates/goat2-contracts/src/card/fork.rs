//! Where a forked thread came from and what a merge back takes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{Epoch, RunId, ThreadId};

/// Origin of a fork (v1 orchestrationV2.ts:447 @ 916b5ccc1b2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForkedFrom {
    pub thread_id: ThreadId,
    /// GOAT 2 addition: the source card epoch at fork time. Absence means unknown; history
    /// readers must not match an unknown epoch using only threadId and seq.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Epoch")]
    pub epoch: Option<Epoch>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<RunId>")]
    pub run_id: Option<RunId>,
}

/// A merge source identifies an exact log generation and stable run boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MergeBackSource {
    pub thread_id: ThreadId,
    pub epoch: Epoch,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<RunId>")]
    pub run_id: Option<RunId>,
}
