//! The reply a caller waits for after `thread.send`: `thread.wait` in reply mode (`afterSeq`, `inputId`,
//! `returnReply`) and `thread.send {waitForReply}`'s `reply` (docs/lanes/goat2_mcp_reply_delivery.md S1).
//! GOAT 1 composes the same answer in its CLI: wait for the run that carries the message, then read that
//! run's last assistant message (apps/server/src/cli/thread.ts:477-490, :578-652 @916b5ccc1b2).
use crate::{InputId, RequestId, RunId, RunOutcome, ThreadId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Longest `replyText` a reply wait returns, in characters; a longer reply is cut and
/// `replyTruncated` is set (the whole text stays readable with `thread.read`).
pub const THREAD_REPLY_TEXT_MAX_CHARS: usize = 16_000;

/// How a reply wait ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadReplyOutcome {
    /// The awaited run finished `completed`.
    Replied,
    /// The timeout passed while the run goes on; nothing was stopped.
    StillRunning,
    /// A request is open on the awaited run (or on the run a still-queued input waits behind).
    NeedsHuman,
    /// The awaited run finished otherwise, or the input was cancelled or refused before it ran.
    Failed,
    /// Nothing runs or waits on the thread, and no run ended after `afterSeq`.
    Idle,
}

/// `thread.wait` in reply mode, and `thread.send {waitForReply}`'s `reply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadReplyWait {
    pub thread_id: ThreadId,
    pub outcome: ThreadReplyOutcome,
    /// The awaited run, once one is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
    /// How that run ended (`replied` and `failed` after a run end).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_outcome: Option<RunOutcome>,
    /// The input the wait followed, when the caller named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_id: Option<InputId>,
    /// `needs_human`: the open request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub request_id: Option<RequestId>,
    /// Log sequence of the run's final assistant message, when it wrote one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub reply_seq: Option<u64>,
    /// `returnReply: true`: that message's text, at most [THREAD_REPLY_TEXT_MAX_CHARS] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply_text: Option<String>,
    /// Set when `replyText` is only the start of the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply_truncated: Option<bool>,
    /// Pass as `afterSeq` to wait for what comes next (unchanged after `still_running`).
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub next_after_seq: u64,
    /// Why the wait ended this way, in words (a run's failure reason, a dropped input).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    /// The machine that answered, on a wait with `host`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host: Option<String>,
}
