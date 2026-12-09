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

/// A person the Slack auth guard allows in a channel (the same rules as their messages:
/// workspace, channel scope, `linked` policy).
pub(crate) struct Actor {
    pub linked: bool,
    pub ceiling: goat2_contracts::RuntimeMode,
}

pub(super) async fn authorize(
    rt: &SlackRuntime,
    connection_id: &str,
    team_id: &str,
    channel_id: &str,
    user_id: &str,
) -> Option<Actor> {
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let (team, channel, user) = (
        team_id.to_owned(),
        channel_id.to_owned(),
        user_id.to_owned(),
    );
    let decision = blocking(move || {
        let config = manager
            .get_connection(&id, now_ms())?
            .ok_or_else(|| SlackManagerError::ConnectionNotFound(id.clone()))?;
        Ok(manager.auth().authorize(
            &config,
            &SlackAuthRequest {
                team_id: &team,
                channel_id: &channel,
                slack_user_id: &user,
                is_direct_message: channel.starts_with('D'),
                // Request FullAccess so `effective_runtime_mode` reports the actor's true
                // configured ceiling (`linked_ceiling` or `unlinked_runtime_mode_ceiling`).
                requested_runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
            },
        )?)
    })
    .await;
    match decision {
        Ok(SlackAuthDecision::Allowed {
            linked,
            effective_runtime_mode,
            ..
        }) => Some(Actor {
            linked,
            ceiling: effective_runtime_mode,
        }),
        Ok(SlackAuthDecision::Denied { reason }) => {
            tracing::debug!(connection = %connection_id, ?reason, "Slack action refused");
            None
        }
        Err(err) => {
            let err = rt.manager.redact_error(connection_id, &err.to_string());
            tracing::debug!(connection = %connection_id, %err, "Slack action not checked");
            None
        }
    }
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
    let Some(actor) = authorize(rt, connection_id, team, channel, user).await else {
        return;
    };
    // Match `resolve_click`: enforce the actor's ceiling atomically inside the target thread actor
    // and never let an unlinked Workspace user interrupt an elevated `full-access` session.
    let stop_ceiling = if !actor.linked && actor.ceiling == goat2_contracts::RuntimeMode::FullAccess
    {
        goat2_contracts::RuntimeMode::Auto
    } else {
        actor.ceiling
    };
    let stopped = host
        .interrupt_thread_with_ceiling(
            crate::api::InterruptArgs {
                thread_id: ThreadId::new(conversation.thread_id.clone()),
                run_id: None,
                reason: Some("Stopped in Slack".into()),
                stopped_by: Some(StoppedBy::Person),
                stop_cascade: false,
                client_request_id: None,
            },
            false,
            stop_ceiling,
        )
        .await;
    if let Err(refusal) = stopped {
        tracing::debug!(thread = %conversation.thread_id, message = %refusal.message, "Slack Stop interrupted nothing");
        if refusal.code == Reason::RuntimeModeEscalationDenied || refusal.code == Reason::NotAllowed
        {
            return;
        }
    }
    rt.agent
        .lock()
        .threads
        .entry(conversation.thread_id.clone())
        .or_default()
        .want_busy = false;
    reconcile_status(rt, &conversation.thread_id).await;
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
    let prompts: Vec<Value> = SUGGESTED_PROMPTS
        .iter()
        .map(|(title, message)| json!({ "title": title, "message": message }))
        .collect();
    let mut params = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "channelId": channel,
        "title": "Try asking",
        "prompts": prompts,
    });
    if text_of(event, "surface") == Some("assistant_thread")
        && let Some(ts) = text_of(event, "threadTs")
    {
        params["threadTs"] = json!(ts);
    }
    if let Err(err) = call(rt, "slack/set_suggested_prompts", params).await {
        debug_failure("suggested prompts", rt, connection_id, &err);
    }
}
