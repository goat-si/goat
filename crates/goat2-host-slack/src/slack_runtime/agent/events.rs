//! Slack events: Stop pressed on an agent session, surfaces opened, and the auth check they share
//! with button clicks.

// discipline-allow: suppression-reason split out of agent.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;

/// The event came from the bridge this host runs now (an older lease's event acts on nothing).
pub(super) fn current_lease(rt: &SlackRuntime, connection_id: &str, event: &Value) -> Option<u64> {
    let running = rt.running_lease(connection_id)?;
    (event.get("leaseSeq").and_then(Value::as_u64) == Some(running)).then_some(running)
}

pub(super) async fn conversation_by_key(
    rt: &SlackRuntime,
    connection_id: &str,
    key: String,
) -> Option<SlackConversation> {
    let store = rt.conversations.clone();
    let id = connection_id.to_owned();
    tokio::task::spawn_blocking(move || store.by_key(&id, &key))
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
}

pub(crate) use slack_ops::Actor;

pub(super) async fn authorize(
    rt: &SlackRuntime,
    connection_id: &str,
    team_id: &str,
    channel_id: &str,
    user_id: &str,
) -> Option<Actor> {
    slack_ops::authorize_actor(
        &rt.manager,
        connection_id,
        team_id,
        channel_id,
        user_id,
        now_ms(),
    )
    .await
}

/// The person pressed Stop on the agent session: the conversation's run is interrupted (its queue
/// goes on) and the status settles. Only a person the auth guard allows in that channel stops
/// anything; Slack ending a session on its own stops nothing here.
pub(crate) async fn agent_session_stopped(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    event: &Value,
) {
    if current_lease(rt, connection_id, event).is_none() {
        return;
    }
    let (Some(team), Some(channel), Some(user)) = (
        text_of(event, "teamId"),
        text_of(event, "channelId"),
        text_of(event, "userId"),
    ) else {
        return;
    };
    let Some(key) = event_conversation_key(team, channel, text_of(event, "threadTs")) else {
        return;
    };
    let Some(conversation) = conversation_by_key(rt, connection_id, key).await else {
        return;
    };
    // The person's ceiling holds inside the target thread, as in `resolve_click`.
    let live = live(host, rt);
    let Some(ceiling) = live.ceiling(connection_id, team, channel, user).await else {
        return;
    };
    let thread = ThreadId::new(conversation.thread_id);
    live.stop_thread(&thread, ceiling).await;
}

/// The agent's Messages tab opened, or an Assistant thread started: four starter prompts (in the
/// thread for an Assistant thread, on the tab otherwise), for a person the auth guard allows.
pub(crate) async fn surface_opened(rt: &Arc<SlackRuntime>, connection_id: &str, event: &Value) {
    let Some(lease_seq) = current_lease(rt, connection_id, event) else {
        return;
    };
    let (Some(team), Some(channel), Some(user)) = (
        text_of(event, "teamId"),
        text_of(event, "channelId"),
        text_of(event, "userId"),
    ) else {
        return;
    };
    if authorize(rt, connection_id, team, channel, user)
        .await
        .is_none()
    {
        return;
    }
    let params =
        slack_ops::build_suggested_prompts_params(connection_id, lease_seq, channel, event);
    if let Err(err) = call(rt, "slack/set_suggested_prompts", params).await {
        debug_failure("suggested prompts", rt, connection_id, &err);
    }
}
