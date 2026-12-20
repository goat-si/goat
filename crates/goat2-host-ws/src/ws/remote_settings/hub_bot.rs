//! A desktop edits the Hub's chats or resets bot memory through the settings RPC. The expected owner
//! travels with the request, but each end trusts only its own applied view.
use super::{AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, MachineRef, WsHost};
use crate::ws::phone::roster::{local_owner, remote_owner, same_owner};
use goat2_contracts::PoolOwner;
use goat2_host_core::mcp::remote_dispatch::FleetHubGrant;
use goat2_host_mesh::caller_authority::{self, CallerAuthority};
use std::sync::Arc;

pub(in crate::ws) fn denied() -> CommandError {
    CommandError {
        code: AgentSurfaceErrorCode::PermissionDenied,
        reason: "not_authorized".into(),
        message: "Hub access or the bot list changed. Reopen the bot.".into(),
        retryable: false,
        details: None,
    }
}

fn mapped(frame: &ClientFrame, owner: &PoolOwner) -> bool {
    matches!(frame, ClientFrame::BotChatTab { bot_id, expected_pool_owner: Some(expected), .. }
        | ClientFrame::ResetBotMemory { bot_id, expected_pool_owner: Some(expected), .. }
        if same_owner(owner, expected) && owner.roster.values().any(|id| id == bot_id.as_str()))
}

pub(in crate::ws) async fn relay(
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
    let outer = caller_authority::current();
    let current = move || {
        outer.as_ref().is_none_or(CallerAuthority::is_allowed)
            && live.current(check.as_ref())
            && remote_owner(check.as_ref(), &view.0.node_id).as_ref() == Some(&view)
    };
    if !current() {
        return Err(denied());
    }
    let (bot, reset) = match &frame {
        ClientFrame::BotChatTab { bot_id, .. } => (bot_id.clone(), false),
        ClientFrame::ResetBotMemory { bot_id, .. } => (bot_id.clone(), true),
        _ => return Err(denied()),
    };
    CallerAuthority::new(current)
        .scope(async {
            let (reply, peer) = host.remote_settings_rpc(&machine, frame).await?;
            let value: CommandValue = serde_json::from_value(reply)
                .map_err(|_| super::invalid_settings_reply_error(&machine))?;
            let matches_bot = if reset {
                value
                    .bot_memory_reset
                    .as_ref()
                    .is_some_and(|r| r.bot_id == bot)
            } else {
                value.bot.as_ref().is_some_and(|b| b.bot_id == bot) && value.thread_id.is_some()
            };
            if peer.node_id != machine.node_id
                || value.bot_id.as_ref() != Some(&bot)
                || !matches_bot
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
    let applied = owner.clone();
    let authority = CallerAuthority::new(move || {
        live.current(&check) && local_owner(&check).as_ref() == Some(&applied)
    });
    let reply = authority.scope(apply(frame)).await;
    if !grant.verified(host).await || local_owner(host).as_ref() != Some(&owner) {
        return Err(denied());
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[tokio::test]
    async fn chained_caller_authority_observes_outer_revocation_mid_rpc() {
        let outer_live = Arc::new(AtomicBool::new(true));
        let inner_live = Arc::new(AtomicBool::new(true));
        let outer_flag = outer_live.clone();
        let outer_auth = CallerAuthority::new(move || outer_flag.load(Ordering::Acquire));

        let (mid_before, mid_after) = outer_auth
            .scope(async move {
                let outer = caller_authority::current();
                let inner_flag = inner_live.clone();
                let chained = CallerAuthority::new(move || {
                    outer.as_ref().is_none_or(CallerAuthority::is_allowed)
                        && inner_flag.load(Ordering::Acquire)
                });
                chained
                    .scope(async move {
                        let before = caller_authority::still_allowed();
                        // Simulate phone revocation or scope loss while peer RPC is in flight.
                        outer_live.store(false, Ordering::Release);
                        let after = caller_authority::still_allowed();
                        (before, after)
                    })
                    .await
            })
            .await;

        assert!(mid_before);
        assert!(
            !mid_after,
            "inner CallerAuthority must observe outer revocation without shadowing it"
        );
    }
}
