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

/// One reply filed in an outside MCP client's inbox (`thread.replies_inbox`, S3): the run that took
/// a message the client sent ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadReplyDelivery {
    /// `<epoch>-<n>`: `epoch` names the host run and `n` only grows within it, so an id is never
    /// given twice; pass the last one read as `afterDeliveryId`. Opaque to the client.
    pub delivery_id: String,
    pub thread_id: ThreadId,
    pub in_reply_to_input_id: InputId,
    /// `replied` or `failed` (`failed` without `runId`: the reply could not be followed, the summary
    /// says why).
    pub outcome: ThreadReplyOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
    /// Log sequence of the run's final assistant message; read it whole with `thread.read`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub reply_seq: Option<u64>,
    /// The start of the final answer (at most [THREAD_REPLY_SUMMARY_MAX_CHARS] characters), or why
    /// the message did not get one.
    pub summary: String,
}

/// Longest [ThreadReplyDelivery::summary], in characters.
pub const THREAD_REPLY_SUMMARY_MAX_CHARS: usize = 500;

/// `thread.replies_inbox`: the caller's deliveries after its cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadRepliesInbox {
    pub deliveries: Vec<ThreadReplyDelivery>,
    /// Pass as `afterDeliveryId` next time (the same position when nothing new arrived).
    pub next_after_delivery_id: String,
    /// Sent messages still waiting for their reply.
    pub pending: u32,
    /// A delivery after the cursor was dropped before it was read (by the inbox bound or after its
    /// hour), or the cursor is from before the host restarted (its deliveries are gone; the read
    /// started over).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub missed: Option<bool>,
}

/// The URI template of a thread's replies resource (docs/lanes/goat2_mcp_reply_delivery.md S2).
pub const THREAD_REPLIES_URI_TEMPLATE: &str = "goat://threads/{threadId}/replies";

/// `resources/read goat://threads/<threadId>/replies`: where the thread's replies stand. A
/// `notifications/resources/updated` for that uri (`subscriptions/listen`) says it changed: a run
/// started or ended, or a request opened or was answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadRepliesSnapshot {
    pub thread_id: ThreadId,
    /// The last log line; pass it as `thread.wait` `afterSeq` to wait for the next reply.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub last_seq: u64,
    /// A run is going.
    pub running: bool,
    /// The latest run end with its final answer (`replyText` cut at
    /// [THREAD_REPLY_TEXT_MAX_CHARS] characters); absent before the first run ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_reply: Option<ThreadReplyWait>,
    /// An open request on the active run, or a resend request (which holds the queue).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub needs_human: Option<ThreadRepliesNeedsHuman>,
}

/// [ThreadRepliesSnapshot::needs_human].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadRepliesNeedsHuman {
    pub request_id: RequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
}

/// The replies resource uri of a thread.
pub fn thread_replies_uri(thread: &ThreadId) -> String {
    format!("goat://threads/{}/replies", thread.as_str())
}

/// The thread of a replies resource uri, or None for any other uri. The id is one path segment
/// of 1 to 256 characters with no control characters, `/`, `?` or `#`.
pub fn parse_thread_replies_uri(uri: &str) -> Option<ThreadId> {
    let id = uri
        .strip_prefix("goat://threads/")?
        .strip_suffix("/replies")?;
    let valid = !id.is_empty()
        && id.chars().count() <= 256
        && !id
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '?' | '#'));
    valid.then(|| ThreadId::new(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_uris_round_trip_and_refuse_anything_else() {
        let id = ThreadId::new("thr_1");
        assert_eq!(thread_replies_uri(&id), "goat://threads/thr_1/replies");
        assert_eq!(parse_thread_replies_uri(&thread_replies_uri(&id)), Some(id));
        for bad in [
            "goat://threads//replies",
            "goat://threads/a/b/replies",
            "goat://threads/a/replies?x",
            "goat://threads/a",
            "file:///etc/passwd",
            "goat://threads/a\n/replies",
        ] {
            assert_eq!(parse_thread_replies_uri(bad), None, "{bad}");
        }
    }
}
