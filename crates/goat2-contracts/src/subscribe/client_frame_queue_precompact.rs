//! `ClientFrame` variants, part 11 of 12: queued-turn hold/list RPCs with CAS, side-chat creation,
//! and 65% context fork pre-compaction. Passes its variants on to `client_frame_cloud_agent!`.

macro_rules! client_frame_queue_precompact {
    ($($variants:tt)*) => {
        client_frame_cloud_agent! {
            $($variants)*
            /// Hold (pause) or release a thread's queued inputs with optional `expectedQueueRevision` CAS.
            #[serde(deserialize_with = "closed_hold_queue")]
            #[schemars(extend("additionalProperties" = false))]
            HoldQueue {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// `true` (default when omitted) holds the queue; `false` releases the hold.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                held: Option<bool>,
                /// Optimistic CAS revision from the caller's latest queue snapshot.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_nonnull"
                )]
                #[ts(optional, type = "number")]
                #[schemars(with = "u64")]
                expected_queue_revision: Option<u64>,
            },
            /// Read the current ordered queue, hold flag, and monotonic `queueRevision` for a thread.
            #[serde(deserialize_with = "closed_list_queued")]
            #[schemars(extend("additionalProperties" = false))]
            ListQueued {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Create a side chat beside a parent thread (`thread.side_chat.create`).
            #[serde(deserialize_with = "closed_create_side_chat")]
            #[schemars(extend("additionalProperties" = false))]
            CreateSideChat {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                title: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                prompt: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ModelSelection")]
                model_selection: Option<ModelSelection>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::ComposerContextRecord>")]
                context_records: Option<Vec<crate::ComposerContextRecord>>,
            },
            /// Fork a thread into a clean context seeded with a 9-section structured checkpoint
            /// summary once context usage reaches the 65% pre-compaction threshold (or `force: true`).
            #[serde(deserialize_with = "closed_pre_compact_fork")]
            #[schemars(extend("additionalProperties" = false))]
            PreCompactFork {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                force: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                title: Option<String>,
            },
            /// On-demand bounded backfill for a `replayGap` range `[fromSeq, beforeSeq)`.
            /// Returns up to `limit` (1..=500) newest lines in `[fromSeq, beforeSeq)` within `maxBytes`,
            /// ordered oldest-first, in `HostFrame::HistoryBackfill`.
            HistoryBackfill {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                /// Destination machine; omitted for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Inclusive lower sequence bound (>= 1).
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(min = 1))]
                from_seq: u64,
                /// Exclusive upper sequence bound (> `from_seq`).
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(min = 2))]
                before_seq: u64,
                limit: u32,
                /// Optional raw byte cap for this backfill slice (clamped by host; always admits >= 1 line).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "u32")]
                max_bytes: Option<u32>,
            },
        }
    };
}
