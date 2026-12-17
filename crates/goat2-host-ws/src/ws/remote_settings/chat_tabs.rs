//! A desktop edits the Hub's chats through the settings RPC. The expected owner
//! travels with the request, but each end trusts only its own applied view.
use super::{AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, MachineRef, WsHost};
use crate::ws::phone::roster::{local_owner, remote_owner, same_owner};
use goat2_contracts::PoolOwner;
use goat2_host_core::mcp::remote_dispatch::FleetHubGrant;
use goat2_host_mesh::caller_authority::{self, CallerAuthority};
use std::sync::Arc;

fn denied() -> CommandError {
    CommandError {
        code: AgentSurfaceErrorCode::PermissionDenied,
        reason: "not_authorized".into(),
        message: "Hub access or the bot list changed. Reopen the chat.".into(),
        retryable: false,
        details: None,
    }
}

fn mapped(frame: &ClientFrame, owner: &PoolOwner) -> bool {
    matches!(frame, ClientFrame::BotChatTab { bot_id, expected_pool_owner: Some(expected), .. }
        if same_owner(owner, expected) && owner.roster.values().any(|id| id == bot_id.as_str()))
}

pub(super) async fn relay(
    host: Arc<dyn WsHost>,
    machine: MachineRef,
    frame: ClientFrame,
) -> Result<CommandValue, CommandError> {
    let view = remote_owner(host.as_ref(), &machine.node_id)
        .filter(|(owner, _)| mapped(&frame, owner))
        .ok_or_else(denied)?;
    let grant = FleetHubGrant::for_device(host.as_ref(), &machine.node_id)
        .await
        .ok_or_else(denied)?;
    let check = host.clone();
    let live = grant.clone();
    let current = move || {
        live.current(check.as_ref())
            && remote_owner(check.as_ref(), &view.0.node_id).as_ref() == Some(&view)
    };
    if !current() || !caller_authority::still_allowed() {
        return Err(denied());
    }
    let ClientFrame::BotChatTab { ref bot_id, .. } = frame else {
        return Err(denied());
    };
    let bot = bot_id.clone();
    CallerAuthority::new(current)
        .scope(async {
            let (reply, peer) = host.remote_settings_rpc(&machine, frame).await?;
            let value: CommandValue = serde_json::from_value(reply)
                .map_err(|_| super::invalid_settings_reply_error(&machine))?;
            if peer.node_id != machine.node_id
                || value.bot_id.as_ref() != Some(&bot)
                || value.bot.as_ref().is_none_or(|b| b.bot_id != bot)
                || value.thread_id.is_none()
                || !grant.verified(host.as_ref()).await
                || !caller_authority::still_allowed()
            {
                return Err(denied());
            }
            Ok(value)
        })
        .await
}

/// Keep the authenticated grant live across the command and any waits for the
/// bot lock or Hub writer. Even a cached reply must pass the final check.
pub(crate) async fn serve<F, Fut>(
    host: &goat2_host_core::core::Host,
    peer: &str,
    frame: ClientFrame,
    apply: F,
) -> Result<serde_json::Value, CommandError>
where
    F: FnOnce(ClientFrame) -> Fut,
    Fut: std::future::Future<Output = Result<serde_json::Value, CommandError>>,
{
    let device = host.peer_device_id(peer).ok_or_else(denied)?;
    let grant = FleetHubGrant::for_device(host, &device)
        .await
        .ok_or_else(denied)?;
    let owner = local_owner(host)
        .filter(|owner| mapped(&frame, owner))
        .ok_or_else(denied)?;
    if host
        .pen_links()
        .and_then(|l| l.resolve_bound_device(&device))
        .as_deref()
        != Some(peer)
    {
        return Err(denied());
    }
    let check = host.clone();
    let live = grant.clone();
    let authority = CallerAuthority::new(move || live.current(&check));
    let reply = authority.scope(apply(frame)).await;
    if !grant.verified(host).await || local_owner(host).as_ref() != Some(&owner) {
        return Err(denied());
    }
    reply
}
