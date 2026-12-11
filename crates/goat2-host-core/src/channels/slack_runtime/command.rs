//! The `slack_channel` settings command (the flow half is [super::flow], the bridge [super::bridge]).

// discipline-allow: suppression-reason split out of slack_runtime.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;
use goat2_host_channels::slack_bridge::{channel_summaries, rfc3339};

pub(crate) async fn handle_command(host: &Host, request: SlackChannelOp) -> CommandReply {
    let Some(rt) = runtime(host) else {
        return Err(command_error(
            Reason::NotAvailable,
            "Slack is not available on this host",
        ));
    };
    if !rt.serves() {
        return Err(command_error(
            Reason::NotAvailable,
            "Slack transport is not available on this host",
        ));
    }
    let result = match request {
        SlackChannelOp::GetSettings => settings(&rt, DEFAULT_CONNECTION_ID).await?,
        op @ SlackChannelOp::Configure { .. } => {
            let request =
                SlackConfigureRequest::from_op(op, DEFAULT_CONNECTION_ID).expect("a configure op");
            let (connection_id, enabled) = (request.connection_id.clone(), request.enabled);
            // A request refused by these checks leaves the running bridge alone.
            rt.manager
                .validate_configure_request(&request)
                .map_err(|err| manager_error(&rt, &connection_id, err))?;
            {
                // No bridge start (a scheduled restart) between stopping and saving.
                let _ops = rt.bridge_ops.lock().await;
                stop_bridge(&rt, &connection_id, "settings changed").await;
                let manager = rt.manager.clone();
                blocking(move || manager.configure_connection(request, now_ms()))
                    .await
                    .map_err(|err| manager_error(&rt, &connection_id, err))?;
            }
            if enabled {
                // A bridge that cannot start leaves its reason in the connection's lastError.
                let _ = start_bridge(host, &rt, &connection_id, false).await;
            } else {
                let manager = rt.manager.clone();
                let holder = rt.holder.clone();
                let id = connection_id.clone();
                let _ = blocking(move || manager.stop_connection(&id, &holder, now_ms())).await;
            }
            settings(&rt, &connection_id).await?
        }
        SlackChannelOp::SetToolOptIns {
            connection_id,
            tool_opt_ins,
        } => {
            let id = connection_id.unwrap_or_else(|| DEFAULT_CONNECTION_ID.to_owned());
            let (manager, cid) = (rt.manager.clone(), id.clone());
            blocking(move || manager.save_tool_opt_ins(&cid, tool_opt_ins, now_ms()))
                .await
                .map_err(|err| manager_error(&rt, &id, err))?
        }
        SlackChannelOp::TestPing { connection_id } => ping(&rt, &connection_id).await?,
        SlackChannelOp::Reconnect { connection_id } => {
            start_bridge(host, &rt, &connection_id, true)
                .await
                .map_err(|message| command_error(Reason::NotAvailable, message))?;
            settings(&rt, &connection_id).await?
        }
        SlackChannelOp::Disconnect { connection_id } => {
            let _ops = rt.bridge_ops.lock().await;
            stop_bridge(&rt, &connection_id, "disconnected in settings").await;
            let manager = rt.manager.clone();
            let holder = rt.holder.clone();
            let id = connection_id.clone();
            blocking(move || {
                manager.configure_connection(
                    SlackConfigureRequest {
                        connection_id: id.clone(),
                        ..SlackConfigureRequest::default()
                    },
                    now_ms(),
                )?;
                manager.stop_connection(&id, &holder, now_ms())
            })
            .await
            .map_err(|err| manager_error(&rt, &connection_id, err))?;
            settings(&rt, &connection_id).await?
        }
        SlackChannelOp::IssueLinkCode { connection_id } => {
            let manager = rt.manager.clone();
            let id = connection_id.clone();
            let issued = blocking(move || {
                manager.issue_link_code(&id, OWNER_ACCOUNT_ID, now_ms(), LINK_CODE_TTL_MS)
            })
            .await
            .map_err(|err| manager_error(&rt, &connection_id, err))?;
            let mut result = settings(&rt, &connection_id).await?;
            result.link_code = Some(SlackLinkCodeView {
                code: issued.code,
                expires_at: rfc3339(issued.expires_at_ms),
            });
            result
        }
        SlackChannelOp::UnlinkUser {
            connection_id,
            slack_user_id,
        } => {
            let capability_fence = host
                .inner
                .secrets
                .memory()
                .send_fence_pause()
                .await
                .ok_or_else(|| {
                    command_error(
                        Reason::NotAvailable,
                        "a policy-protected send is still in progress",
                    )
                })?;
            host.inner
                .secrets
                .memory()
                .invalidate_capability_policy()
                .map_err(|err| command_error(Reason::Internal, err))?;
            let manager = rt.manager.clone();
            let id = connection_id.clone();
            blocking(move || {
                let team = manager
                    .get_connection(&id, now_ms())?
                    .and_then(|c| c.team_id)
                    .unwrap_or_default();
                manager.unlink_user(&id, &team, &slack_user_id)
            })
            .await
            .map_err(|err| manager_error(&rt, &connection_id, err))?;
            host.withdraw_live_memory(None);
            drop(capability_fence);
            settings(&rt, &connection_id).await?
        }
        SlackChannelOp::ListChannels { connection_id } => {
            let connection_id = connection_id.unwrap_or_else(|| DEFAULT_CONNECTION_ID.to_owned());
            let channels = list_channels(&rt, &connection_id).await?;
            let mut result = settings(&rt, &connection_id).await?;
            result.channels = Some(channels);
            result
        }
    };
    Ok(CommandValue {
        slack_channel: Some(Box::new(result)),
        ..CommandValue::default()
    })
}

/// The channels the bot can see, through the running bridge (its bot token stays in the transport).
pub(super) async fn list_channels(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
) -> Result<Vec<goat2_contracts::SlackChannelSummary>, CommandError> {
    let Some(lease_seq) = rt.running_lease(connection_id) else {
        return Err(command_error(
            Reason::NotAvailable,
            "Slack is not connected on this host; connect it to list its channels",
        ));
    };
    let answer = rt
        .slot
        .request(
            "slack/list_channels",
            json!({ "connectionId": connection_id, "leaseSeq": lease_seq }),
            POST_TIMEOUT,
        )
        .await
        .map_err(|err| {
            command_error(
                Reason::NotAvailable,
                rt.manager.redact_error(connection_id, &err.to_string()),
            )
        })?;
    Ok(channel_summaries(&answer))
}

pub(super) async fn ping(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
) -> Result<SlackChannelResult, CommandError> {
    let started = Instant::now();
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let report = blocking(move || manager.test_ping(&id, now_ms())).await;
    let mut result = settings(rt, connection_id).await?;
    let latency = started.elapsed().as_millis() as u64;
    let config = result.config.as_ref();
    result.ping = Some(rt.manager.ping_view(connection_id, report, config, latency));
    Ok(result)
}

pub(super) async fn settings(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
) -> Result<SlackChannelResult, CommandError> {
    let (manager, id) = (rt.manager.clone(), connection_id.to_owned());
    blocking(move || manager.settings_result(&id, now_ms()))
        .await
        .map_err(|err| manager_error(rt, connection_id, err))
}

pub(super) fn manager_error(
    rt: &SlackRuntime,
    connection_id: &str,
    err: SlackManagerError,
) -> CommandError {
    let message = rt.manager.redact_error(connection_id, &err.to_string());
    let reason = match &err {
        _ if err.is_invalid_request() => Reason::InvalidRequest,
        SlackManagerError::ConnectionNotFound(_) | SlackManagerError::ConnectionDisabled(_) => {
            Reason::NotAvailable
        }
        SlackManagerError::Lease(_) => Reason::NotAllowed,
        _ => Reason::Internal,
    };
    command_error(reason, message)
}
