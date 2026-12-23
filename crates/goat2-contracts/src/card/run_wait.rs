//! Why a thread or its active run waits: the write fence, the provider, a held start, a stop.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::RunId;

crate::open_enum! {
    /// Reason the thread actor stopped writing.
    pub enum FenceReason {
        LogWriteFailed => "log_write_failed",
    }
}

/// In-memory thread write fence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFence {
    pub at: crate::IsoDateTime,
    pub reason: FenceReason,
}

crate::open_enum! {
    /// [ProviderWait::state].
    pub enum ProviderWaitState {
        /// The engine said it is retrying the provider (Codex `error` with `willRetry`, Claude
        /// `api_retry`); `failure` and `retry` say why and which attempt.
        Retrying => "retrying",
        /// No event from the engine for a while, with no tool, approval or background task
        /// pending: the model may never answer. Stop still works; nothing else happens.
        Silent => "silent",
        /// The host's wait ran out (per-cause budget, or silence after a connection retry): the
        /// run was stopped and failed with `failure`. Offer Retry and Change model.
        Exhausted => "exhausted",
    }
}

/// [ThreadCard::provider_wait]: the active run waits on its model (P0 2026-12-03 "A turn waits
/// forever when the model never answers"; GOAT 1 `ProviderRetryStallWatch.ts`,
/// `CodexAdapterV2.ts:4121` @ 916b5ccc1b2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderWait {
    pub state: ProviderWaitState,
    /// The run that waits (or, for `exhausted`, the run that failed).
    pub run_id: RunId,
    /// The cause: the provider's failure the engine is retrying, or the failure the run ended
    /// with. Absent for `silent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failure: Option<crate::ProviderFailure>,
    /// The engine's attempt (and its limit when it has one). Absent for `silent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retry: Option<crate::ProviderRetry>,
    /// When this wait began (the first retry signal, or the last engine event before silence).
    pub since: crate::IsoDateTime,
    /// When the engine's next attempt is due, when it said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_retry_at: Option<crate::IsoDateTime>,
    /// When the host gives up on this wait unless the model answers (absent for `exhausted`,
    /// and for `silent`, which only informs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gives_up_at: Option<crate::IsoDateTime>,
}

crate::open_enum! {
    /// [RunStartHold::reason]: why a queued run start waits for an active native turn to clear
    /// (GOAT 1 `RunStartHoldReactor.ts`).
    pub enum RunStartHoldReason {
        UnownedTurn => "unowned_turn",
        RestartSurvivor => "restart_survivor",
    }
}

/// [ThreadCard::start_hold]: a queued start waits behind an active native turn in the engine
/// (GOAT 1 `RunStartHold.ts`, `RunStartHoldReactor.ts`). In memory only: cleared when the held
/// turn begins or finishes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunStartHold {
    pub run_id: RunId,
    pub reason: RunStartHoldReason,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub native_turn_id: Option<String>,
}

/// [ThreadCard::run_stop]: an interrupt/stop was requested for an active run and is waiting for
/// the engine turn to settle (GOAT 1 `Orchestrator.ts` `run_interrupt_request`). In memory only:
/// cleared when the run finishes or the session exits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunStopState {
    pub run_id: RunId,
    pub requested_at: crate::IsoDateTime,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IsoDateTime")]
    pub unresponsive_at: Option<crate::IsoDateTime>,
    pub background: bool,
}
