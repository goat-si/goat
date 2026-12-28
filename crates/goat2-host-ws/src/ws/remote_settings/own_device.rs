//! Settings that only the person's own device may change, and commands whose answer depends on it.

use goat2_contracts::{ClientFrame, HostFrame};

use crate::api::{Reason, command_error};
use crate::ws::WsHost;

/// The answer to a settings frame that this connection may not send.
pub(in crate::ws) fn own_device_refusal(
    frame: &ClientFrame,
    host: &dyn WsHost,
    own_device: bool,
) -> Option<HostFrame> {
    vault_fence_refusal(frame, host, own_device)
        .or_else(|| workspace_transfer_refusal(frame, host, own_device))
}

/// The answer to a frame that may not turn the Vault fence on or off from this connection. The fence protects the
/// person's secrets from agents, so only a sender that is certainly the person's may change it: the window of this
/// computer or a paired phone. A browser behind a proxy may be anyone who holds the token. A change for another machine
/// is refused before it is sent, because an older build there would ignore the field and answer ok.
fn vault_fence_refusal(
    frame: &ClientFrame,
    host: &dyn WsHost,
    own_device: bool,
) -> Option<HostFrame> {
    let ClientFrame::UpdateSettings {
        req_id,
        machine,
        vault_fence_enabled: Some(turns_on),
        ..
    } = frame
    else {
        return None;
    };
    let message = if crate::ws::remote_thread::is_remote(host, machine.as_ref()) {
        "the Vault fence can only be turned on or off in GOAT on that computer or on a phone paired with it"
    } else if !own_device {
        "the Vault fence can only be turned on or off in GOAT on this computer or on your own phone"
    } else if *turns_on && !goat2_host_projects::vault_fence::is_offered() {
        // Saved now, it would come on with an update that nobody connects with it.
        "this version of GOAT cannot put agents behind the Vault fence on this computer"
    } else {
        return None;
    };
    let error = command_error(Reason::NotAllowed, message);
    Some(HostFrame::command_err(req_id.clone(), error))
}

/// The answer to a frame that may not change from this connection whether full access checks Google Workspace data.
/// Only the window of this computer may: a paired phone is refused before (phone_policy.rs), a browser behind a proxy may
/// be anyone who holds the token, and an older build of another machine would ignore the field and answer ok.
fn workspace_transfer_refusal(
    frame: &ClientFrame,
    host: &dyn WsHost,
    own_device: bool,
) -> Option<HostFrame> {
    let ClientFrame::UpdateSettings {
        req_id,
        machine,
        enforce_workspace_transfer_in_full_access: Some(_),
        ..
    } = frame
    else {
        return None;
    };
    let message = if crate::ws::remote_thread::is_remote(host, machine.as_ref()) {
        "whether full access checks Google Workspace data can only be changed in GOAT on that computer"
    } else if !own_device {
        "whether full access checks Google Workspace data can only be changed in GOAT on this computer"
    } else {
        return None;
    };
    let error = command_error(Reason::NotAllowed, message);
    Some(HostFrame::command_err(req_id.clone(), error))
}

/// Whether a command from the person's own device carries the mark that says so. Only those do whose answer depends on it.
/// Others can run code that an agent wrote in the same task, such as the tool call of an app view, which must not have it.
pub(in crate::ws) fn needs_own_device(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::SetProviderInstance { .. }
            | ClientFrame::DeleteProviderInstance { .. }
            | ClientFrame::ProviderInstallStart { .. }
            | ClientFrame::UpdateProvider { .. }
            | ClientFrame::ImportFromDev { .. }
    )
}
