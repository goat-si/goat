//! The phone policy of the `bot_channel` ops, split out of [super::phone_frame_policy].

use super::*;

/// Exhaustive paired-phone policy for every [goat2_contracts::BotChannelOp] variant (no wildcard).
/// Reads require `orchestration:read`, routing/OAuth/ping/link/BYOB config ops require
/// `settings:write`, and destructive disconnect/connection removal stay strictly `LocalUiOnly`.
/// Sidecar slots: listing is a read, a stream reconnect (no `POST /shutdown`) is
/// `settings:write`, and upsert (it carries the write-only bearer token), stop-and-restart (it
/// sends `POST /shutdown`) and removal stay `LocalUiOnly`.
pub fn bot_channel_policy(op: &goat2_contracts::BotChannelOp) -> PhoneFramePolicy {
    use goat2_contracts::BotChannelOp as Op;
    match op {
        Op::ListConnections { .. }
        | Op::GetConnection { .. }
        | Op::ListScopes { .. }
        | Op::ListSidecarSlots => PhoneFramePolicy::Scope("orchestration:read"),
        Op::StartOAuth { .. }
        | Op::CompleteOAuth { .. }
        | Op::ConfigureByob { .. }
        | Op::TestPing { .. }
        | Op::Reconnect { .. }
        | Op::IssueLinkCode { .. }
        | Op::UnlinkUser { .. }
        | Op::UpdateRouting { .. }
        | Op::ReconnectSidecarSlot { .. } => PhoneFramePolicy::Scope("settings:write"),
        Op::Disconnect { .. }
        | Op::RemoveConnection { .. }
        | Op::UpsertSidecarSlot { .. }
        | Op::StopAndRestartSidecarSlot { .. }
        | Op::RemoveSidecarSlot { .. } => PhoneFramePolicy::LocalUiOnly,
    }
}
