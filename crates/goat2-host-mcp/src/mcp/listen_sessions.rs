//! `subscriptions/listen` session limits and the replies resource helpers; moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// Replies resource subscriptions one `subscriptions/listen` may hold.
pub(super) const MAX_REPLY_SUBSCRIPTIONS: usize = 32;
/// Maximum concurrent `subscriptions/listen` sessions per caller identity (outside client token
/// or thread caller).
pub(super) const MAX_LISTEN_SESSIONS_PER_CALLER: usize = 4;
/// Maximum concurrent `subscriptions/listen` sessions host-wide.
pub(super) const MAX_LISTEN_SESSIONS_HOST: usize = 64;
/// Re-check interval for active `subscriptions/listen` streams to detect revoked/expired tokens
/// or host shutdown promptly (in addition to re-checking immediately before every emitted update).
pub(super) const LISTEN_AUTH_RECHECK_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(250);

#[derive(Default)]
pub(super) struct ListenSessionCounts {
    pub(super) total: usize,
    pub(super) per_caller: HashMap<String, usize>,
}

pub(crate) struct ListenSessionTracker {
    pub(super) max_per_caller: usize,
    pub(super) max_host: usize,
    pub(super) counts: std::sync::Mutex<ListenSessionCounts>,
}

impl Default for ListenSessionTracker {
    fn default() -> Self {
        Self::new(MAX_LISTEN_SESSIONS_PER_CALLER, MAX_LISTEN_SESSIONS_HOST)
    }
}

impl ListenSessionTracker {
    pub(super) fn new(max_per_caller: usize, max_host: usize) -> Self {
        Self {
            max_per_caller,
            max_host,
            counts: std::sync::Mutex::new(ListenSessionCounts::default()),
        }
    }

    pub(super) fn try_acquire(
        self: &Arc<Self>,
        caller_key: String,
    ) -> Result<ListenSessionGuard, ErrorData> {
        let mut counts = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        if counts.total >= self.max_host {
            return Err(ErrorData::invalid_request(
                format!(
                    "too many concurrent subscriptions/listen sessions on this host (limit: {})",
                    self.max_host
                ),
                None,
            ));
        }
        let current = counts.per_caller.get(&caller_key).copied().unwrap_or(0);
        if current >= self.max_per_caller {
            return Err(ErrorData::invalid_request(
                format!(
                    "too many concurrent subscriptions/listen sessions for this client (limit: {})",
                    self.max_per_caller
                ),
                None,
            ));
        }
        counts.total += 1;
        counts.per_caller.insert(caller_key.clone(), current + 1);
        Ok(ListenSessionGuard {
            tracker: Arc::clone(self),
            caller_key,
        })
    }
}

pub(super) struct ListenSessionGuard {
    tracker: Arc<ListenSessionTracker>,
    caller_key: String,
}

impl Drop for ListenSessionGuard {
    fn drop(&mut self) {
        let mut counts = self
            .tracker
            .counts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        counts.total = counts.total.saturating_sub(1);
        if let Some(slot) = counts.per_caller.get_mut(&self.caller_key) {
            if *slot <= 1 {
                counts.per_caller.remove(&self.caller_key);
            } else {
                *slot -= 1;
            }
        }
    }
}

/// Polls all active thread-reply watch receivers in a single fan-in future without spawning
/// per-URI forwarder tasks. Dropping the future (or `watches`) drops every `mpsc::Receiver`,
/// immediately closing upstream watch tasks with zero leaked tasks.
pub(super) async fn recv_any_watch(
    watches: &mut Vec<(String, tokio::sync::mpsc::Receiver<()>)>,
) -> Option<String> {
    std::future::poll_fn(|cx| {
        let mut i = 0;
        while i < watches.len() {
            match watches[i].1.poll_recv(cx) {
                std::task::Poll::Ready(Some(())) => {
                    let item = watches.remove(i);
                    let uri = item.0.clone();
                    watches.push(item);
                    return std::task::Poll::Ready(Some(uri));
                }
                std::task::Poll::Ready(None) => {
                    watches.swap_remove(i);
                }
                std::task::Poll::Pending => {
                    i += 1;
                }
            }
        }
        if watches.is_empty() {
            std::task::Poll::Ready(None)
        } else {
            std::task::Poll::Pending
        }
    })
    .await
}

pub(super) const REPLIES_RESOURCE_DESCRIPTION: &str = "Where a GOAT thread's replies stand: the latest run end with its final answer (replyText), whether a run is going, and an open request that needs an answer. Subscribe with subscriptions/listen {resourceSubscriptions:[uri]} to get notifications/resources/updated once when the listen starts and whenever a run starts or ends or a request opens or is answered; thread.wait with afterSeq and inputId waits for the reply to one message.";

/// The thread of a replies resource uri, or the MCP error for any other uri.
pub(super) fn replies_thread(uri: &str) -> Result<goat2_contracts::ThreadId, ErrorData> {
    goat2_contracts::parse_thread_replies_uri(uri).ok_or_else(|| {
        ErrorData::resource_not_found(
            "unknown resource: expected goat://threads/<threadId>/replies",
            None,
        )
    })
}

/// The request's grant, with a client token's `orchestration:read` scope checked (the scope
/// `thread.read` needs).
pub(super) fn replies_grant(ctx: &RequestContext<RoleServer>) -> Result<McpGrant, ErrorData> {
    let grant = ctx
        .extensions
        .get::<axum::http::request::Parts>()
        .and_then(|p| p.extensions.get::<McpGrant>())
        .cloned()
        .ok_or_else(|| ErrorData::invalid_request("no MCP credential on this request", None))?;
    if let Some(client) = &grant.client
        && !client.has_scope(crate::auth::SCOPE_ORCHESTRATION_READ)
    {
        return Err(ErrorData::invalid_request(
            format!(
                "This MCP client token does not have the required '{}' scope for thread replies.",
                crate::auth::SCOPE_ORCHESTRATION_READ
            ),
            None,
        ));
    }
    Ok(grant)
}

pub(super) fn surface_to_mcp(error: api::SurfaceError) -> ErrorData {
    let message = crate::auth::redact_client_tokens(&error.message);
    match error.code {
        ErrorCode::NotFound => ErrorData::resource_not_found(message, None),
        ErrorCode::InvalidRequest => ErrorData::invalid_params(message, None),
        ErrorCode::Internal => ErrorData::internal_error(message, None),
        _ => ErrorData::invalid_request(message, None),
    }
}
