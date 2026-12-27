//! What a temporary web session may send.

use goat2_contracts::ClientFrame;

use super::phone_frame_allowed_for_grant;

/// Checks whether `frame` is authorized for an ephemeral QR-approved temporary web session
/// (`PhoneTrustLevel::TemporaryWeb`).
///
/// Enforces BOTH the strict read-only scope ceiling (`TEMPORARY_WEB_SESSION_SCOPES`: zero
/// `orchestration:operate`, zero `settings:write`, zero `terminal:*`, zero `filesystem:write`,
/// zero `source-control:write`, zero `memory:write`) AND an explicit deny-list for sensitive
/// host-inspection read frames (`SubscribePreviewFrames`, `ComputerUsePermissions`,
/// `ListComputerUseApps`, `ListDesktopApps`).
pub fn temporary_web_frame_allowed(frame: &ClientFrame) -> bool {
    if matches!(
        frame,
        ClientFrame::SubscribePreviewFrames { .. }
            | ClientFrame::ComputerUsePermissions { .. }
            | ClientFrame::ListComputerUseApps { .. }
            | ClientFrame::ListDesktopApps { .. }
    ) {
        return false;
    }
    phone_frame_allowed_for_grant(
        frame,
        goat2_contracts::PhoneTrustLevel::TemporaryWeb,
        goat2_contracts::TEMPORARY_WEB_SESSION_SCOPES,
    )
}
