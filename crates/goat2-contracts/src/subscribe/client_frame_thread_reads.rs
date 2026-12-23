//! `ClientFrame` variants, thread page reads (between parts 4 and 5). Appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_thread_reads {
    ($($variants:tt)*) => {
        client_frame_forge_search! {
            $($variants)*
            /// Older lines for scroll-back: up to `limit` lines with `seq < before`.
            /// A page also stops before [crate::limits::REPLAY_MAX_BYTES] of encoded lines (v1
            /// threadHistoryPaging.ts:16-21 @ 916b5ccc1b2), except that its first line always goes, so a
            /// page is at most that budget plus one line. Item text above the blob threshold is kept in a
            /// blob, so a line near [crate::limits::HOST_FRAME_MAX_BYTES] is not expected. If a page's first
            /// line would still put the page over the cap, the request gets an `error` frame with its
            /// `reqId` and code `payload_too_large` (C5-28 rule 3). Known limit: scroll-back cannot pass that
            /// line; nothing is cut or skipped silently.
            ReadPage {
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
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                before: u64,
                limit: u32,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_inherited: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "InheritedHistoryCursor")]
                inherited_cursor: Option<InheritedHistoryCursor>,
                /// Optional cap on the page's encoded bytes, for a slow link (the host clamps it to
                /// 4096..=REPLAY_MAX_BYTES). The page keeps the newest lines that fit, always at least one,
                /// and `hasMore` says whether older ones remain: ask again with `before` set to the first
                /// line's `seq`. A host older than this ignores it, so keep `limit` small as well. Absent:
                /// up to REPLAY_MAX_BYTES, as before. Absent-only (null is invalid).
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
