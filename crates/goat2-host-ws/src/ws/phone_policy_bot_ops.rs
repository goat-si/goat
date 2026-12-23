//! Phone policy of the bot API, Slack channel and bot channel operations, by operation.

use super::PhoneFramePolicy;

/// B-08: a paired phone may read a bot's API status and call audit; turning the API on or off,
/// minting or replacing a key and the owner grant stay on this computer (a key is shown once, and
/// the owner grant widens what an outside caller can do). No wildcard arm.
pub fn bot_api_policy(op: &goat2_contracts::bot_api::BotApiOp) -> PhoneFramePolicy {
    use goat2_contracts::bot_api::BotApiOp as Op;
    match op {
        Op::Status { .. } | Op::ListAttempts { .. } => {
            PhoneFramePolicy::Scope("orchestration:read")
        }
        Op::Enable { .. }
        | Op::RotateKey { .. }
        | Op::Disable { .. }
        | Op::SetActsAsOwner { .. } => PhoneFramePolicy::LocalUiOnly,
    }
}

/// The `slack_channel` ops a paired phone may run: none that carries or changes a Slack token.
/// Reads take `orchestration:read` (v1 RpcAuthorization.ts:88 `slackChannel.getSettings`); the
/// ops that act on the connection or its linked people take `settings:write`. `configure` (which
/// carries the write-only `xapp-`/`xoxb-` tokens) and `disconnect` stay on this computer, as v1
/// kept `slackChannel.configure`/`disconnect` off its phone table. No wildcard arm: a new op
/// needs its own decision before it compiles.
pub fn slack_channel_policy(op: &goat2_contracts::SlackChannelOp) -> PhoneFramePolicy {
    use goat2_contracts::SlackChannelOp as Op;
    match op {
        Op::GetSettings | Op::ListChannels { .. } => PhoneFramePolicy::Scope("orchestration:read"),
        Op::TestPing { .. }
        | Op::Reconnect { .. }
        | Op::IssueLinkCode { .. }
        | Op::UnlinkUser { .. }
        | Op::SetToolOptIns { .. } => PhoneFramePolicy::Scope("settings:write"),
        Op::Configure { .. } | Op::SetSearchToken { .. } | Op::Disconnect { .. } => {
            PhoneFramePolicy::LocalUiOnly
        }
    }
}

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
