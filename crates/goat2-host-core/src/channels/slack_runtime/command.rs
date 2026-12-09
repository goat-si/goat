//! The `slack_channel` settings command (the flow half is [super::flow], the bridge [super::bridge]).

#[allow(clippy::wildcard_imports)]
use super::*;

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
            "Slack needs the engine helper, which this host does not have",
        ));
    }
    let result = match request {
        SlackChannelOp::GetSettings => settings(&rt, DEFAULT_CONNECTION_ID).await?,
        SlackChannelOp::Configure {
            connection_id,
            enabled,
            auth_mode,
            unlinked_runtime_mode_ceiling,
            channel_scope,
            allowed_channel_ids,
            bot_bindings,
            credentials,
        } => {
            let connection_id = connection_id.unwrap_or_else(|| DEFAULT_CONNECTION_ID.to_owned());
            let request = SlackConfigureRequest {
                connection_id: connection_id.clone(),
                enabled,
                credentials: credentials.map(|c| SlackCredentialsUpdate {
                    app_token: c.app_token.map(|s| s.as_str().to_owned()),
                    bot_token: c.bot_token.map(|s| s.as_str().to_owned()),
                    signing_secret: c.signing_secret.map(|s| s.as_str().to_owned()),
                    clear_credentials: c.clear_credentials,
                }),
                team_id: None,
                bot_user_id: None,
                auth_mode: Some(auth_mode),
                unlinked_runtime_mode_ceiling: Some(unlinked_runtime_mode_ceiling),
                channel_scope: Some(channel_scope),
                allowed_channel_ids: Some(allowed_channel_ids),
                bot_bindings: Some(bot_bindings),
            };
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
                        enabled: false,
                        credentials: None,
                        team_id: None,
                        bot_user_id: None,
                        auth_mode: None,
                        unlinked_runtime_mode_ceiling: None,
                        channel_scope: None,
                        allowed_channel_ids: None,
                        bot_bindings: None,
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

/// The channels the bot can see, through the running bridge (its bot token stays in the helper).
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
    let channels = answer
        .get("channels")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(channels
        .iter()
        .filter_map(|channel| {
            let id = channel.get("id").and_then(Value::as_str)?.to_owned();
            Some(goat2_contracts::SlackChannelSummary {
                name: channel
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_owned(),
                is_private: channel.get("isPrivate").and_then(Value::as_bool) == Some(true),
                is_member: channel.get("isMember").and_then(Value::as_bool) == Some(true),
                id,
            })
        })
        .collect())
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
    let config = result.config.clone();
    result.ping = Some(match report {
        Ok(report) => SlackPingView {
            ok: report.ready,
            ready: report.ready,
            status: report.status,
            message: report.message,
            team_id: config.as_ref().and_then(|c| c.team_id.clone()),
            team_name: None,
            bot_user_id: config.as_ref().and_then(|c| c.bot_user_id.clone()),
            lease_seq: report.lease_seq,
            latency_ms: Some(started.elapsed().as_millis() as u64),
        },
        Err(err) => SlackPingView {
            ok: false,
            ready: false,
            status: config
                .as_ref()
                .map_or(SlackConnectionStatus::Error, |c| c.status),
            message: rt.manager.redact_error(connection_id, &err.to_string()),
            team_id: None,
            team_name: None,
            bot_user_id: None,
            lease_seq: None,
            latency_ms: None,
        },
    });
    Ok(result)
}

pub(super) async fn settings(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
) -> Result<SlackChannelResult, CommandError> {
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let (config, linked) = blocking(move || {
        let config = manager.get_connection(&id, now_ms())?;
        let linked = match &config {
            Some(_) => manager.list_linked_users(&id)?,
            None => Vec::new(),
        };
        Ok((config, linked))
    })
    .await
    .map_err(|err| manager_error(rt, connection_id, err))?;
    Ok(SlackChannelResult {
        config,
        linked_users: linked
            .into_iter()
            .map(|u| SlackLinkedUserView {
                slack_user_id: u.slack_user_id,
                team_id: u.team_id,
                goat_account_id: u.goat_account_id,
                linked_at: rfc3339(u.linked_at_ms),
            })
            .collect(),
        ping: None,
        link_code: None,
        channels: None,
    })
}

pub(super) fn manager_error(
    rt: &SlackRuntime,
    connection_id: &str,
    err: SlackManagerError,
) -> CommandError {
    let message = rt.manager.redact_error(connection_id, &err.to_string());
    let reason = match &err {
        SlackManagerError::InvalidConnectionId(_)
        | SlackManagerError::MissingCredentials { .. }
        | SlackManagerError::InvalidToken(_)
        | SlackManagerError::WorkspaceMismatch { .. }
        | SlackManagerError::BotBinding(_) => Reason::InvalidRequest,
        SlackManagerError::ConnectionNotFound(_) | SlackManagerError::ConnectionDisabled(_) => {
            Reason::NotAvailable
        }
        SlackManagerError::Lease(_) => Reason::NotAllowed,
        _ => Reason::Internal,
    };
    command_error(reason, message)
}

pub(super) fn rfc3339(ms: u64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms as i64)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}
