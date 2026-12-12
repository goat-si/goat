//! The TurnItem subset from GOAT v1 `OrchestrationV2TurnItem` that Part 1 renders.
//!
//! Source: goat-si/goat dev `packages/contracts/src/orchestrationV2.ts` (TurnItem union and
//! its base fields). Field names and `type` tags are unchanged so the chat renderer draws
//! these as v1 did. Dropped from the base: `nodeId` (no execution-node tree in GOAT 2) and the
//! tool icon/surface fields (Part 2). Variants Part 1 does not produce are omitted.
//!
//! v1 `Schema.NullOr(T)` is `Option<T>` written as `null`; v1 `Schema.optional(T)` is
//! `Option<T>` that is omitted when absent (`field?: T` in TypeScript).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{
    CheckpointId, CheckpointScopeId, ItemId, MessageId, PlanId, ProviderInstanceId, RequestId,
    RunId, ThreadId,
};
use crate::vcs::{CheckpointFileSummary, CheckpointFileTotals};

mod assistant_reply;
mod body;
mod routing;
mod sanitize;
mod types;
pub use assistant_reply::*;
pub use body::*;
pub use routing::*;
pub use sanitize::*;
pub use types::*;

#[cfg(test)]
mod screen_call_privacy_tests;
#[cfg(test)]
#[path = "turn_item/screen_identity_tests.rs"]
mod screen_identity_regressions;
