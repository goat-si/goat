//! Thread reporting and input events.

use super::*;

crate::open_enum! {
    pub enum ThreadReportOutcome {
    Succeeded => "succeeded",
    Failed => "failed",
    Blocked => "blocked",
    Cancelled => "cancelled",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadReport {
    pub run_id: RunId,
    pub outcome: ThreadReportOutcome,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChildRegistration {
    pub child_thread_id: ThreadId,
    /// Child lifetime input count when this round was registered. Equality after a restart proves
    /// that this round accepted no input, even when earlier rounds ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub accepted_inputs_before: Option<u64>,
}

/// Who put an input in the mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum InputSource {
    User,
    /// A child's result, after the parent's `child.reported` line.
    Child {
        thread_id: ThreadId,
    },
    System,
    /// A human message received from a Slack channel or thread.
    Slack {
        connection_id: String,
        team_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        team_name: Option<String>,
        channel_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        channel_name: Option<String>,
        user_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        user_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        is_direct_message: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        thread_ts: Option<String>,
        message_ts: String,
        reply_address: crate::slack::ReplyAddress,
    },
    /// A human message received from a Discord channel, thread, or DM.
    Discord {
        connection_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        guild_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        guild_name: Option<String>,
        channel_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        channel_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        thread_id: Option<String>,
        user_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        user_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        is_direct_message: Option<bool>,
        message_id: String,
    },
    /// A human message received from a Telegram chat or forum topic.
    Telegram {
        connection_id: String,
        chat_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        chat_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        message_thread_id: Option<String>,
        user_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        user_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        is_direct_message: Option<bool>,
        message_id: String,
    },
    /// A message relayed by a loopback sidecar slot from an unlinked external sender.
    Sidecar {
        slot_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        slot_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        platform_name: Option<String>,
        sender_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        sender_name: Option<String>,
        /// The sidecar's conversation id, when the event named one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        conversation_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        room_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        is_direct_message: Option<bool>,
        /// The host's restart-durable dedup key of the event.
        event_key: String,
    },
}

impl InputSource {
    /// Returns `true` for inputs authored directly by a person (local UI or external channel).
    pub fn is_human(&self) -> bool {
        matches!(
            self,
            Self::User
                | Self::Slack { .. }
                | Self::Discord { .. }
                | Self::Telegram { .. }
                | Self::Sidecar { .. }
        )
    }
}

crate::open_enum! {
    /// Optional provenance of a system input, tolerant of future kinds.
    pub enum InputKind => InputKindKnown {
    MergeBack => "merge_back",
    }
}

crate::open_enum! {
    /// How an input is admitted while a run may be active.
    pub enum InputMode => InputModeKnown {
    Steer => "steer",
    Followup => "followup",
    Collect => "collect",
    /// Only from the explicit "stop and send" button.
    Interrupt => "interrupt",
    }
}

/// `input.accepted`: an input entered the thread's mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputAccepted {
    pub input_id: InputId,
    pub from: InputSource,
    /// The mode the sender asked for. What reached the engine is in `input.delivered`.
    pub mode: InputMode,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ChatAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::ComposerContextRecord>>")]
    pub context_records: Vec<crate::ComposerContextRecord>,
    /// Idempotency key, kept so the host dedupes across restarts. Host-generated for child and
    /// system inputs.
    pub client_request_id: String,
    /// Lane E's host slice sets these from its authenticated caller (including the MCP session's
    /// thread), never from a UI client; today's host leaves them absent. `from` remains the input
    /// source; these fields identify who inside it sent the input. Lane E adds the sender note
    /// only to engine text, never logged text: when `createdBy` is `agent` and `senderThreadId` is
    /// present, `[GOAT: the agent in GOAT thread "<id>" sent this message, not the user.]`; otherwise
    /// when `createdBy` is `agent` and `creationSource` is `mcp`,
    /// `[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]`.
    /// A leading slash command or $skill receives no note (v1 LEADING_COMMAND).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Actor")]
    pub created_by: Option<Actor>,
    /// The sending agent's own authenticated thread, including a parent thread.send or user.send.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadId")]
    pub sender_thread_id: Option<ThreadId>,
    /// Authenticated caller's source; `mcp` denotes an agent tool call.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "CreationSource")]
    pub creation_source: Option<CreationSource>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "InputKind")]
    pub kind: Option<InputKind>,
    /// Selected source fork and stable run boundary.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::MergeBackSource")]
    pub source: Option<crate::MergeBackSource>,
    /// Keyed digest of canonical source, target and requested run arguments.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_request_hash"
    )]
    #[ts(optional)]
    #[schemars(with = "String", regex(pattern = r"^[0-9a-f]{64}$"))]
    pub request_hash: Option<String>,
    /// The host admitted this input to start the thread's next run right away: no active run
    /// (or the active run already has a Stop sent and only waits for the engine's answer), no
    /// Stop hold, no resend hold, no collect window, and run admission open. A UI shows it as
    /// the start of the next run, never as a queued message. Withdrawn by `input.changed`
    /// `startsRun: false` when that start does not happen now; confirmed by the `run.started`
    /// that carries it. Omitted when false (lines written before it read as false = queued).
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(type = "true", optional)]
    pub starts_run: bool,
    /// `send_input.modelOverride`: this input's reply runs on that model, alone in its run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<crate::ReplyModelOverride>")]
    #[schemars(with = "Option<crate::ReplyModelOverride>")]
    pub model_override: Option<Box<crate::ReplyModelOverride>>,
    /// The message this input quotes. The host gives the model its whole text at delivery; `text` stays what the
    /// person wrote. Absent on inputs without a quote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<crate::QuotedMessage>")]
    #[schemars(with = "Option<crate::QuotedMessage>")]
    pub quoted_message: Option<Box<crate::QuotedMessage>>,
    /// The background work whose end started this continuation. Absent on every other input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<crate::ContinuationTrigger>")]
    #[schemars(with = "Option<crate::ContinuationTrigger>")]
    pub trigger: Option<Box<crate::ContinuationTrigger>>,
}

/// `input.changed`: a person edited an input that is still queued (`edit_queued`,
/// `cancel_queued`, `reorder_queued`, `promote_to_steer`), or the host withdrew its admission to
/// start (`startsRun: false`). Only the changed fields are present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputChanged {
    pub input_id: InputId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    /// `promote_to_steer` writes `mode: steer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mode: Option<InputMode>,
    /// `cancel_queued`: the input leaves the queue and is never delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cancelled: Option<bool>,
    /// `reorder_queued`: 0-based index in the queue after the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub position: Option<u32>,
    /// `false`: the host withdrew `input.accepted.startsRun`; the start it was admitted for does
    /// not happen now (a Stop inside the start window, the run waiting for a slot, the session's
    /// terminal UI holding it) and the input waits in the queue. Only `false` is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub starts_run: Option<bool>,
}

crate::open_enum! {
    /// How an input was handed to the engine.
    pub enum DeliveredAs {
    /// Into the running turn (Codex `turn/steer`).
    Steer => "steer",
    /// As a new turn (Codex `turn/start`).
    Turn => "turn",
    }
}

crate::open_enum! {
    /// What the engine answered for a delivery.
    pub enum DeliveryOutcome {
    Accepted => "accepted",
    /// A declined steer stays queued and is later delivered as a turn with the same inputId.
    Declined => "declined",
    /// No answer (transport failure, restart).
    KnownUnknown => "unknown",
    /// Refused because GOAT never owned the native turn. Fails closed: the input leaves the queue
    /// and is never retried.
    Refused => "refused",
    }
}

/// `input.delivered`: the engine answered a steer or a turn start carrying this input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputDelivered {
    pub input_id: InputId,
    pub run_id: RunId,
    #[serde(rename = "as")]
    pub delivered_as: DeliveredAs,
    pub outcome: DeliveryOutcome,
}

/// `input.steering`: a steer's send boundary, written to disk before the host calls
/// `session.steer` with this queued input (as `run.started` is before a turn start). The input
/// moves from `Fold.queuedInputs` to `Fold.pendingSteers` until `input.delivered {as: steer}`
/// settles it; a run that ends first (including restart settlement) holds it for resend or drop,
/// so a crash in the send window never leads to a second automatic delivery. GOAT 2-only (v1 has
/// no durable steer boundary).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputSteering {
    pub input_id: InputId,
    /// The active run the steer goes into.
    pub run_id: RunId,
}

/// `input.steer_read`: the engine confirmed it consumed an accepted steer during the active run
/// (`EngineEvent::SteerUpdated` `Completed`). Removing the input from `Fold.steeredInputs`
/// durably distinguishes steers the engine already read from accepted-but-unread steers that
/// must still be held for resend on a host crash/restart.
///
/// Downgrade / rollback behavior: because `input.steer_read` is an additive format-v1 event, an
/// older build that does not know this tag skips the line as [ParsedLine::Unknown] without parse
/// error (see [parse_log_line]). Before compaction, that older build conservatively leaves the
/// steer in `Fold.steeredInputs` until the next `run.started` (or restart hold) rather than
/// dropping it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputSteerRead {
    pub input_id: InputId,
    /// The active run whose engine consumed the steer.
    pub run_id: RunId,
}
