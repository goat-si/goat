//! The owner side of a remote `decision.*`: what a peer's thread reads and answers of its own launches here.

use super::*;

/// The threads `caller_thread_id` on `peer` launched here, each with the mode its decisions may
/// be answered up to: the launch's ceiling and the caller's mode now, the stricter (a local
/// parent's limit is its own mode, [crate::bot::decisions] `caller_limit`).
pub(super) fn launched_here(
    host: &Host,
    peer: &Peer,
    caller_thread_id: &ThreadId,
    caller_mode: &RuntimeMode,
) -> Vec<crate::bot::decisions::Launched> {
    let bindings: Vec<RemoteOriginBinding> = {
        let guard = host
            .mesh_state()
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard
            .persisted
            .origin_bindings
            .values()
            .filter(|b| {
                b.origin_peer_node_id == peer.node_id && &b.origin_thread_id == caller_thread_id
            })
            .cloned()
            .collect()
    };
    bindings
        .into_iter()
        .filter_map(|b| {
            let card = host.store().card(&b.thread_id)?;
            Some(crate::bot::decisions::Launched {
                card,
                limit: strictest_runtime_mode(b.runtime_mode_ceiling, Some(caller_mode.clone())),
                launcher_title: b.origin_thread_title,
            })
        })
        .collect()
}

/// Peer side of a remote `decision.list`: only the launcher's own launches here.
pub(super) async fn handle_remote_decision_list(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    status: Option<goat2_contracts::DecisionStatus>,
    cursor: Option<String>,
    limit: Option<u32>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let launched = launched_here(host, peer, &caller_thread_id, &caller_runtime_mode);
    let host2 = host.clone();
    let read = tokio::task::spawn_blocking(move || {
        crate::bot::decisions::launched_items(
            &host2,
            &launched,
            &caller_thread_id,
            status,
            cursor.as_deref(),
            limit,
        )
    })
    .await;
    match read {
        Ok(Ok((read, truncated))) => SurfaceResult::ok(json!({
            "items": read.items,
            "truncated": truncated,
            "unreadable": read.unreadable,
        })),
        Ok(Err(e)) => *e,
        Err(e) => SurfaceResult::err(ErrorCode::Internal, "internal", e.to_string(), false),
    }
}

/// Peer side of a remote `decision.read`.
pub(super) fn handle_remote_decision_read(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    id: String,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let launched = launched_here(host, peer, &caller_thread_id, &caller_runtime_mode);
    match crate::bot::decisions::find_launched(host, &launched, &id) {
        Ok(item) => SurfaceResult::ok(json!({
            "item": crate::bot::decisions::wire_item(item),
        })),
        Err(e) => *e,
    }
}

/// Peer side of a remote `decision.answer`: the launcher answers as a local parent would (never
/// an approval or sign-in, never a question above its mode), recorded with its title and machine.
pub(super) async fn handle_remote_decision_answer(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: RuntimeMode,
    caller_thread_title: Option<String>,
    input: goat2_contracts::DecisionAnswerInput,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let launched = launched_here(host, peer, &caller_thread_id, &caller_runtime_mode);
    let item = match crate::bot::decisions::find_launched(host, &launched, &input.id) {
        Ok(item) => item,
        Err(e) => return *e,
    };
    let title = launched
        .iter()
        .find_map(|l| l.launcher_title.clone())
        .or(caller_thread_title)
        .map(|t| clamp_chars(&t, CARD_TITLE_MAX_CHARS))
        .unwrap_or_else(|| caller_thread_id.to_string());
    let answerer = format!("{title} on {}", peer.name);
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    crate::bot::decisions::answer_item(host, item, &input, answerer).await
}
