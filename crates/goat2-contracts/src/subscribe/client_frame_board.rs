//! `ClientFrame` variants, part 12 of 12: the thread board (capability [crate::BOARD_WS_CAPABILITY]):
//! watching a board live and the person's board actions. Calls `client_frame_enum!` in `subscribe.rs`.
//! With `machine` (host status `remoteBoard`) the host forwards the frame to the board's machine over
//! Pen 2, and the `board_update` frames that follow carry the same `machine`.

macro_rules! client_frame_board {
    ($($variants:tt)*) => {
        client_frame_artifacts! {
            $($variants)*
            /// Watch a board: answered by a `command_result` whose `boardSubscription` carries the board's
            /// summary (absent when the owner has none yet; nothing is created), then `board_update` frames for
            /// what commits after `afterSeq`. With `afterSeq` (and the `epoch` it belongs to) a reconnecting
            /// client gets the events it missed first, without duplicates; a cursor the board no longer keeps
            /// answers `cursor_expired`, another epoch `epoch_mismatch` (the error's `details` is the
            /// [crate::BoardErrorBody]). A second subscribe to the same board replaces the first. Read-only.
            #[serde(deserialize_with = "closed_subscribe_board")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeBoard {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                board_id: crate::BoardId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_nonnull"
                )]
                #[ts(optional, as = "Option<u64>")]
                #[schemars(with = "u64")]
                after_seq: Option<u64>,
                /// The epoch `afterSeq` belongs to; required with `afterSeq`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::BoardEpoch")]
                epoch: Option<crate::BoardEpoch>,
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                v2: bool,
                /// The board's machine when its owner thread runs on another one (host status `remoteBoard`):
                /// this host forwards the watch there. Omitted for this host's own boards.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Stop watching a board; answered by an empty `command_result` (also when it was not watched).
            #[serde(deserialize_with = "closed_unsubscribe_board")]
            #[schemars(extend("additionalProperties" = false))]
            UnsubscribeBoard {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                board_id: crate::BoardId,
                /// The machine the board was watched on (the subscribe's `machine`); omitted for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// One board action by the person ([crate::BoardWsAction]); answered by a `command_result` whose
            /// `boardAction` is the [crate::BoardWsActionResult]. A refusal's `reason` is the board error
            /// code and its `details` the [crate::BoardErrorBody]. `post` is kept idempotent by its own
            /// `input.clientRequestId`.
            #[serde(deserialize_with = "closed_board_action")]
            #[schemars(extend("additionalProperties" = false))]
            BoardAction {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                action: crate::BoardWsAction,
                /// The board's machine when its owner thread runs on another one (host status `remoteBoard`):
                /// this host forwards the action there. Omitted for this host's own boards.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
        }
    };
}
