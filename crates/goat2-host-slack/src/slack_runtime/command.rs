//! The `slack_channel` settings command (the flow half is [super::flow], the bridge [super::bridge]).

// discipline-allow: suppression-reason split out of slack_runtime.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;
use goat2_host_channels::slack_oauth::resolve_legacy_slack_connection_id;
use goat2_host_channels::unified_manager::{SlackRuntimeBridge, UnifiedChannelError};

fn legacy_id(rt: &SlackRuntime, req: Option<&str>) -> String {
    resolve_legacy_slack_connection_id(req, &rt.manager.list_connection_ids())
}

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
        SlackChannelOp::GetSettings => settings(&rt, &legacy_id(&rt, None)).await?,
        op @ SlackChannelOp::Configure { .. } => {
            let def = legacy_id(&rt, None);
            let Some(req) = SlackConfigureRequest::from_op(op, &def) else {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "invalid configure op",
                ));
            };
            let (cid, enabled) = (req.connection_id.clone(), req.enabled);
            rt.manager
                .validate_configure_request(&req)
                .map_err(|e| manager_error(&rt, &cid, e))?;
            {
                let _ops = rt.bridge_ops.lock().await;
                rt.live.leave_connection(&cid).await;
                stop_bridge(&rt, &cid, "settings changed").await;
                let m = rt.manager.clone();
                blocking(move || m.configure_connection(req, now_ms()))
                    .await
                    .map_err(|e| manager_error(&rt, &cid, e))?;
            }
            if enabled {
                let _ = start_bridge(host, &rt, &cid, false).await;
            } else {
                let (m, h, id) = (rt.manager.clone(), rt.holder.clone(), cid.clone());
                let _ = blocking(move || m.stop_connection(&id, &h, now_ms())).await;
            }
            settings(&rt, &cid).await?
        }
        SlackChannelOp::SetToolOptIns {
            connection_id,
            team_id,
            expected_tool_opt_ins,
            tool_opt_ins,
        } => {
            if (team_id.is_some() || expected_tool_opt_ins.is_some())
                && connection_id
                    .as_deref()
                    .is_none_or(|id| id.trim().is_empty())
            {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "A Slack workspace card must specify its connection.",
                ));
            }
            let id = legacy_id(&rt, connection_id.as_deref());
            let (m, cid) = (rt.manager.clone(), id.clone());
            blocking(move || {
                m.save_team_tool_opt_ins(
                    &cid,
                    team_id.as_deref(),
                    expected_tool_opt_ins.as_ref(),
                    tool_opt_ins,
                    now_ms(),
                )
            })
            .await
            .map_err(|e| manager_error(&rt, &id, e))?
        }
        SlackChannelOp::SetSearchToken {
            connection_id: id,
            team_id,
            user_token,
        } => {
            let (m, cid) = (rt.manager.clone(), id.clone());
            blocking(move || {
                m.save_search_token(
                    &cid,
                    &team_id,
                    user_token.as_ref().map(|s| s.as_str()),
                    now_ms(),
                )
            })
            .await
            .map_err(|e| manager_error(&rt, &id, e))?
        }
        SlackChannelOp::TestPing { connection_id } => {
            let id = legacy_id(&rt, Some(&connection_id));
            let (m, cid) = (rt.manager.clone(), id.clone());
            blocking(move || m.ping_result(&cid, now_ms()))
                .await
                .map_err(|e| manager_error(&rt, &id, e))?
        }
        SlackChannelOp::Reconnect { connection_id } => {
            let id = legacy_id(&rt, Some(&connection_id));
            start_bridge(host, &rt, &id, true)
                .await
                .map_err(|m| command_error(Reason::NotAvailable, m))?;
            settings(&rt, &id).await?
        }
        SlackChannelOp::Disconnect { connection_id } => {
            let id = legacy_id(&rt, Some(&connection_id));
            let _ops = rt.bridge_ops.lock().await;
            rt.live.leave_connection(&id).await;
            stop_bridge(&rt, &id, "disconnected in settings").await;
            let (m, h, cid) = (rt.manager.clone(), rt.holder.clone(), id.clone());
            blocking(move || m.disconnect_result(&cid, &h, now_ms()))
                .await
                .map_err(|e| manager_error(&rt, &id, e))?
        }
        SlackChannelOp::IssueLinkCode { connection_id } => {
            let id = legacy_id(&rt, Some(&connection_id));
            let (m, cid) = (rt.manager.clone(), id.clone());
            blocking(move || {
                m.issue_link_code_result(&cid, OWNER_ACCOUNT_ID, now_ms(), LINK_CODE_TTL_MS)
            })
            .await
            .map_err(|e| manager_error(&rt, &id, e))?
        }
        SlackChannelOp::UnlinkUser {
            connection_id,
            slack_user_id,
        } => {
            let id = legacy_id(&rt, Some(&connection_id));
            let fence = host.pause_for_channel_unlink().await?;
            let (m, cid) = (rt.manager.clone(), id.clone());
            let res = blocking(move || m.unlink_user_result(&cid, &slack_user_id, now_ms()))
                .await
                .map_err(|e| manager_error(&rt, &id, e))?;
            host.withdraw_live_memory(None);
            drop(fence);
            res
        }
        SlackChannelOp::ListChannels { connection_id } => {
            let id = legacy_id(&rt, connection_id.as_deref());
            let channels = list_channels(&rt, &id).await?;
            let mut result = settings(&rt, &id).await?;
            result.channels = Some(channels);
            result
        }
    };
    Ok(CommandValue {
        slack_channel: Some(Box::new(result)),
        ..CommandValue::default()
    })
}

pub(super) async fn list_channels(
    rt: &Arc<SlackRuntime>,
    cid: &str,
) -> Result<Vec<goat2_contracts::SlackChannelSummary>, CommandError> {
    rt.manager
        .list_channels_over_slot(&rt.slot, cid, rt.running_lease(cid))
        .await
        .map_err(|m| command_error(Reason::NotAvailable, m))
}
pub(super) async fn settings(
    rt: &Arc<SlackRuntime>,
    cid: &str,
) -> Result<SlackChannelResult, CommandError> {
    let (m, id) = (rt.manager.clone(), cid.to_owned());
    blocking(move || m.settings_result(&id, now_ms()))
        .await
        .map_err(|e| manager_error(rt, cid, e))
}
pub(super) fn manager_error(rt: &SlackRuntime, cid: &str, err: SlackManagerError) -> CommandError {
    let reason = match &err {
        _ if err.is_invalid_request() => Reason::InvalidRequest,
        SlackManagerError::ConnectionNotFound(_) | SlackManagerError::ConnectionDisabled(_) => {
            Reason::NotAvailable
        }
        SlackManagerError::Lease(_) => Reason::NotAllowed,
        _ => Reason::Internal,
    };
    command_error(reason, rt.manager.redact_error(cid, &err.to_string()))
}

pub(crate) struct HostSlackBridge(pub(crate) Host);

#[async_trait::async_trait]
impl SlackRuntimeBridge for HostSlackBridge {
    async fn start_bridge(&self, cid: &str, reconnect: bool) -> Result<(), String> {
        let Some(rt) = runtime(&self.0) else {
            return Err("Slack runtime unavailable".into());
        };
        start_bridge(&self.0, &rt, cid, reconnect).await.map(|_| ())
    }
    async fn stop_bridge(&self, cid: &str, reason: &str) {
        if let Some(rt) = runtime(&self.0) {
            rt.live.leave_connection(cid).await;
            stop_bridge(&rt, cid, reason).await;
        }
    }
    async fn list_channels(
        &self,
        cid: &str,
    ) -> Result<Vec<goat2_contracts::ChannelScopeOption>, UnifiedChannelError> {
        let Some(rt) = runtime(&self.0) else {
            return Err(UnifiedChannelError::NotAvailable(
                "Slack runtime unavailable".into(),
            ));
        };
        let chs = list_channels(&rt, cid)
            .await
            .map_err(|e| UnifiedChannelError::NotAvailable(e.message))?;
        Ok(chs
            .into_iter()
            .map(|c| goat2_contracts::ChannelScopeOption {
                id: c.id,
                name: c.name,
                is_private: c.is_private,
                is_member: c.is_member,
                kind: Some("channel".into()),
            })
            .collect())
    }
}
