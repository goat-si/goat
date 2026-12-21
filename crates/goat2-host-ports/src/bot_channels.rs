//! Pure bot-channel adapters shared between `goat2-host-core` and the channel runtime.

use std::sync::Arc;

use goat2_contracts::{ThreadCard, ThreadId};
use goat2_host_api::{CardUpdate, CommandError, Reason, command_error};
use goat2_host_channels::{
    unified_manager::{
        ChannelOpContext, LoopbackOAuthCallback, UnifiedBotChannelsManager, UnifiedChannelError,
    },
    unified_runtime::unified_wake_ids,
};
use tokio::sync::{broadcast, mpsc};

/// Strips trailing slashes and any `/mcp` suffix from the local MCP URL to form the host base URL.
pub fn mcp_base_url(mcp_url: Option<&str>) -> Option<String> {
    mcp_url.map(|u| {
        let s = u.trim().trim_end_matches('/');
        s.strip_suffix("/mcp").unwrap_or(s).to_owned()
    })
}

/// Maps a unified bot-channel runtime error to a host [`CommandError`].
pub fn map_unified_channel_error(err: UnifiedChannelError) -> CommandError {
    use UnifiedChannelError as E;
    let reason = match err {
        E::InvalidRequest(_) | E::InvalidState => Reason::InvalidRequest,
        E::NotAllowed(_) => Reason::NotAllowed,
        E::Internal(_) => Reason::Internal,
        _ => Reason::NotAvailable,
    };
    command_error(reason, err.to_string())
}

/// Redeems a loopback channel OAuth callback through the unified channels manager.
pub async fn complete_channel_oauth_callback(
    enabled: bool,
    mgr: Option<Arc<UnifiedBotChannelsManager>>,
    q: crate::api::ChannelOAuthCallbackQuery,
    ctx: ChannelOpContext,
) -> Result<String, crate::api::ChannelOAuthCallbackError> {
    use crate::api::ChannelOAuthCallbackError as Out;
    use UnifiedChannelError as E;
    if !enabled {
        return Err(Out::Disabled);
    }
    let mgr = mgr.ok_or_else(|| Out::Upstream("bot channels runtime unavailable".into()))?;
    let cb = LoopbackOAuthCallback {
        state: q.state.as_deref(),
        state_ref: q.state_ref.as_deref(),
        handoff: q.handoff.as_deref(),
        platform: q.platform.as_deref(),
        error: q.error.as_deref(),
    };
    mgr.complete_loopback_callback(cb, ctx)
        .await
        .map_err(|e| match e {
            E::InvalidState => Out::InvalidState,
            E::OAuthDenied => Out::Denied,
            E::InvalidRequest(m) => Out::InvalidRequest(m),
            o => Out::Upstream(o.to_string()),
        })
}

/// Bridges host `CardUpdate` broadcasts into unified-channel thread wake notifications.
pub fn spawn_thread_updates_bridge(
    mut cards: broadcast::Receiver<CardUpdate>,
    all_cards: impl Fn() -> Vec<ThreadCard> + Send + 'static,
) -> mpsc::UnboundedReceiver<ThreadId> {
    let (tx, rx) = mpsc::unbounded_channel();
    let all = move || unified_wake_ids(&all_cards());
    tokio::spawn(async move {
        let mut ids = all();
        loop {
            if ids.into_iter().any(|id| tx.send(id).is_err()) {
                break;
            }
            ids = tokio::select! {
                biased;
                () = tx.closed() => break,
                r = cards.recv() => match r {
                    Ok(CardUpdate::Changed(c)) => unified_wake_ids([&*c]),
                    Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => all(),
                    Ok(_) => Vec::new(),
                    Err(_) => break,
                }
            };
        }
    });
    rx
}
