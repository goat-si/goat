//! What the `slack_channel` command answers, built from the manager: the settings result (the
//! connection and its linked people), the ping view, and the token-free opt-in save a paired
//! phone may make. Moved out of goat2-host-core's `slack_runtime::command`.

use std::time::Instant;

use goat2_contracts::{
    ChannelAttachmentCapability, ChannelAuthMode, ChannelBotBinding, ChannelConnectionConfig,
    ChannelConnectionMode, ChannelConnectionStatus, ChannelScope, SlackAuthMode, SlackBotBinding,
    SlackChannelResult, SlackChannelScope, SlackConnectionConfig, SlackConnectionStatus,
    SlackLinkCodeView, SlackLinkedUserView, SlackPingView, SlackToolOptIns,
};

use super::{SlackChannelManager, SlackConfigureRequest, SlackManagerError, SlackPingReport};
use crate::slack_bridge::rfc3339;
use crate::slack_oauth::SlackOAuthTokenBundle;

impl SlackChannelManager {
    /// The saved connection (none before the first save) and its linked Slack users.
    pub fn settings_result(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<SlackChannelResult, SlackManagerError> {
        let config = self.get_connection(connection_id, now_ms)?;
        let linked = match &config {
            Some(_) => self.list_linked_users(connection_id)?,
            None => Vec::new(),
        };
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
            ..SlackChannelResult::default()
        })
    }

    /// A `test_ping` answer for the settings page; an error is redacted and never names a token.
    pub fn ping_view(
        &self,
        connection_id: &str,
        report: Result<SlackPingReport, SlackManagerError>,
        config: Option<&SlackConnectionConfig>,
        latency_ms: u64,
    ) -> SlackPingView {
        match report {
            Ok(report) => SlackPingView {
                ok: report.ready,
                ready: report.ready,
                status: report.status,
                message: report.message,
                team_id: config.and_then(|c| c.team_id.clone()),
                team_name: self.tool_team_name(connection_id),
                bot_user_id: config.and_then(|c| c.bot_user_id.clone()),
                lease_seq: report.lease_seq,
                latency_ms: Some(latency_ms),
            },
            Err(err) => SlackPingView {
                ok: false,
                ready: false,
                status: config.map_or(SlackConnectionStatus::Error, |c| c.status),
                message: self.redact_error(connection_id, &err.to_string()),
                team_id: None,
                team_name: None,
                bot_user_id: None,
                lease_seq: None,
                latency_ms: None,
            },
        }
    }

    /// Saves only the Slack tool opt-ins (`set_tool_opt_ins`): no token, no bridge restart, so
    /// a paired phone may send it. The connection must exist.
    pub fn save_tool_opt_ins(
        &self,
        connection_id: &str,
        opt_ins: SlackToolOptIns,
        now_ms: u64,
    ) -> Result<SlackChannelResult, SlackManagerError> {
        self.save_team_tool_opt_ins(connection_id, None, None, opt_ins, now_ms)
    }

    /// Check the displayed workspace and commit under the same lock as identity changes.
    pub fn save_team_tool_opt_ins(
        &self,
        connection_id: &str,
        team_id: Option<&str>,
        expected: Option<&SlackToolOptIns>,
        opt_ins: SlackToolOptIns,
        now_ms: u64,
    ) -> Result<SlackChannelResult, SlackManagerError> {
        let opt_ins = super::manager_tools::normalized_opt_ins(opt_ins)?;
        {
            let mut map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let conn = map
                .get_mut(connection_id)
                .ok_or_else(|| SlackManagerError::ConnectionNotFound(connection_id.to_owned()))?;
            match (team_id,expected) {
                (None,None) => {} // Legacy token-free settings operation.
                (Some(team),Some(prior)) if prior == &conn.tool_opt_ins => conn.check_team(team)?,
                _ => return Err(SlackManagerError::InvalidToolOptIns(
                    "Slack tool settings changed or the workspace check is incomplete. Reload the workspace before saving.".into()
                )),
            }
            if let Some(store) = &self.config_store {
                store.set_tool_opt_ins(connection_id, &opt_ins)?;
            }
            if !opt_ins.members {
                self.names
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .forget_senders(connection_id);
            }
            conn.tool_opt_ins = opt_ins;
        }
        self.settings_result(connection_id, now_ms)
    }

    /// Save or remove the search credential without changing routing, opt-ins or bridge state.
    pub fn save_search_token(
        &self,
        connection_id: &str,
        team_id: &str,
        user_token: Option<&str>,
        now_ms: u64,
    ) -> Result<SlackChannelResult, SlackManagerError> {
        let token = user_token
            .map(super::manager_tools::checked_user_token)
            .transpose()?;
        {
            let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            let conn = map
                .get_mut(connection_id)
                .ok_or_else(|| SlackManagerError::ConnectionNotFound(connection_id.to_owned()))?;
            conn.check_team(team_id)?;
            let name = super::user_token_secret_name(connection_id);
            let consume_lock = self.secret_store.consume_lock();
            let _guard = consume_lock.lock().unwrap_or_else(|p| p.into_inner());
            match token {
                Some(value) => self.secret_store.set(&name, value.as_bytes())?,
                None => self.secret_store.remove(&name)?,
            }
            conn.has_user_token = token.is_some();
        }
        self.settings_result(connection_id, now_ms)
    }

    /// Disables the connection (preserving saved credentials), stops its lease, and returns the
    /// refreshed settings snapshot.
    pub fn disconnect_result(
        &self,
        connection_id: &str,
        holder: &str,
        now_ms: u64,
    ) -> Result<SlackChannelResult, SlackManagerError> {
        self.configure_connection(
            SlackConfigureRequest {
                connection_id: connection_id.to_owned(),
                ..SlackConfigureRequest::default()
            },
            now_ms,
        )?;
        self.stop_connection(connection_id, holder, now_ms)?;
        self.settings_result(connection_id, now_ms)
    }

    /// Issues a one-time DM link code and returns the refreshed settings snapshot carrying it.
    pub fn issue_link_code_result(
        &self,
        connection_id: &str,
        owner_account_id: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<SlackChannelResult, SlackManagerError> {
        let issued = self.issue_link_code(connection_id, owner_account_id, now_ms, ttl_ms)?;
        let mut result = self.settings_result(connection_id, now_ms)?;
        result.link_code = Some(SlackLinkCodeView {
            code: issued.code,
            expires_at: rfc3339(issued.expires_at_ms),
        });
        Ok(result)
    }

    /// Unlinks `slack_user_id` for `connection_id`'s workspace and returns refreshed settings.
    pub fn unlink_user_result(
        &self,
        connection_id: &str,
        slack_user_id: &str,
        now_ms: u64,
    ) -> Result<SlackChannelResult, SlackManagerError> {
        let team = self
            .get_connection(connection_id, now_ms)?
            .and_then(|c| c.team_id)
            .unwrap_or_default();
        self.unlink_user(connection_id, &team, slack_user_id)?;
        self.settings_result(connection_id, now_ms)
    }

    /// Runs `test_ping` and merges the latency-timed `SlackPingView` into the settings snapshot.
    pub fn ping_result(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<SlackChannelResult, SlackManagerError> {
        let started = Instant::now();
        let report = self.test_ping(connection_id, now_ms);
        let mut result = self.settings_result(connection_id, now_ms)?;
        let latency = started.elapsed().as_millis() as u64;
        result.ping = Some(self.ping_view(connection_id, report, result.config.as_ref(), latency));
        Ok(result)
    }

    /// Queries the live channel list over `slot` under `lease_seq`, redacting any transport error.
    pub async fn list_channels_over_slot(
        &self,
        slot: &crate::slack_bridge::TransportSlot,
        connection_id: &str,
        lease_seq: Option<u64>,
    ) -> Result<Vec<goat2_contracts::SlackChannelSummary>, String> {
        let Some(lease_seq) = lease_seq else {
            return Err(
                "Slack is not connected on this host; connect it to list its channels".into(),
            );
        };
        let answer = slot
            .request(
                "slack/list_channels",
                serde_json::json!({ "connectionId": connection_id, "leaseSeq": lease_seq }),
                crate::slack_bridge::POST_TIMEOUT,
            )
            .await
            .map_err(|err| self.redact_error(connection_id, &err.to_string()))?;
        Ok(crate::slack_bridge::channel_summaries(&answer))
    }
}

pub fn map_slack_status(s: SlackConnectionStatus) -> ChannelConnectionStatus {
    match s {
        SlackConnectionStatus::Disabled => ChannelConnectionStatus::Disabled,
        SlackConnectionStatus::Connecting => ChannelConnectionStatus::Connecting,
        SlackConnectionStatus::Connected => ChannelConnectionStatus::Connected,
        SlackConnectionStatus::Reconnecting => ChannelConnectionStatus::Reconnecting,
        SlackConnectionStatus::Error => ChannelConnectionStatus::Error,
    }
}

pub fn to_slack_auth_mode(m: ChannelAuthMode) -> SlackAuthMode {
    match m {
        ChannelAuthMode::Linked => SlackAuthMode::Linked,
        ChannelAuthMode::Workspace => SlackAuthMode::Workspace,
    }
}

pub fn to_slack_scope(s: ChannelScope) -> SlackChannelScope {
    match s {
        ChannelScope::All => SlackChannelScope::All,
        ChannelScope::Listed => SlackChannelScope::Listed,
    }
}

pub fn to_slack_bindings(bs: Vec<ChannelBotBinding>) -> Vec<SlackBotBinding> {
    bs.into_iter()
        .map(|b| SlackBotBinding {
            channel_id: b.scope_id,
            bot_id: b.bot_id,
        })
        .collect()
}

/// Projects a [`SlackConnectionConfig`] + optional OAuth bundle into the unified wire contract.
pub fn slack_to_unified_config(
    cfg: SlackConnectionConfig,
    oauth: Option<&SlackOAuthTokenBundle>,
) -> ChannelConnectionConfig {
    let mode = if oauth.is_some() && !cfg.has_app_token {
        ChannelConnectionMode::OAuthManaged
    } else {
        ChannelConnectionMode::Byob
    };
    let scope_report = cfg.scope_report.clone();
    ChannelConnectionConfig {
        connection_id: cfg.connection_id,
        platform: goat2_contracts::ChannelPlatform::Slack,
        mode,
        enabled: cfg.enabled,
        status: map_slack_status(cfg.status),
        reconnect_attempts: None,
        display_name: oauth
            .and_then(|b| b.team_name.clone())
            .or_else(|| cfg.team_id.clone()),
        external_scope_id: cfg.team_id.or_else(|| oauth.map(|b| b.team_id.clone())),
        bot_handle: cfg
            .bot_user_id
            .or_else(|| oauth.and_then(|b| b.bot_user_id.clone())),
        has_app_token: cfg.has_app_token,
        has_bot_token: cfg.has_bot_token || oauth.is_some(),
        has_user_token: cfg.has_user_token,
        has_signing_secret: cfg.has_signing_secret,
        has_public_key: false,
        auth_mode: match cfg.auth_mode {
            SlackAuthMode::Linked => ChannelAuthMode::Linked,
            SlackAuthMode::Workspace => ChannelAuthMode::Workspace,
        },
        unlinked_runtime_mode_ceiling: cfg.unlinked_runtime_mode_ceiling,
        channel_scope: match cfg.channel_scope {
            SlackChannelScope::All => ChannelScope::All,
            SlackChannelScope::Listed => ChannelScope::Listed,
        },
        allowed_scope_ids: cfg.allowed_channel_ids,
        bot_bindings: cfg
            .bot_bindings
            .into_iter()
            .map(|b| ChannelBotBinding {
                scope_id: b.channel_id,
                bot_id: b.bot_id,
                label: None,
            })
            .collect(),
        attachment_capability: ChannelAttachmentCapability {
            inbound_direct: true,
            outbound_direct: true,
            note: None,
        },
        last_error: cfg.last_error,
        remote_revoke_warning: None,
        slack_tool_opt_ins: Some(cfg.tool_opt_ins),
        scope_report,
    }
}
