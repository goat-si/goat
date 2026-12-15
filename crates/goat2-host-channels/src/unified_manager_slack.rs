//! Real Slack `TestPing` probing (`auth.test` for OAuth Managed connections; `SlackChannelManager::test_ping`
//! delegation for BYOB Socket Mode connections).

use std::time::Instant;

use goat2_contracts::{
    ChannelConnectionConfig, ChannelConnectionStatus, ChannelPingView, SlackConnectionStatus,
};

use crate::slack::{map_slack_status, redact_slack_error};
use crate::slack_native::token::SecretToken;
use crate::slack_native::web_api::{SlackHttp, auth_test};

use super::{UnifiedBotChannelsManager, UnifiedChannelError, make_ping, map_slack_err, now_ms};

impl UnifiedBotChannelsManager {
    pub(super) async fn ping_slack(
        &self,
        cid: &str,
    ) -> Result<(ChannelPingView, ChannelConnectionConfig), UnifiedChannelError> {
        let started = Instant::now();
        let cfg = self
            .slack
            .get_connection(cid, now_ms())
            .map_err(|e| map_slack_err(&self.slack, cid, e))?
            .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;

        // BYOB Socket Mode connections have an app_token and verify through SlackChannelManager.
        if cfg.has_app_token {
            let (slack, id) = (self.slack.clone(), cid.to_owned());
            let report = tokio::task::spawn_blocking(move || slack.test_ping(&id, now_ms()))
                .await
                .map_err(|_| UnifiedChannelError::Internal("slack ping task failed".into()))?;
            let u = self
                .slack
                .get_connection(cid, now_ms())
                .map_err(|e| map_slack_err(&self.slack, cid, e))?
                .map(|c| self.slack_to_unified(c))
                .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
            let (ok, ready, status, msg) = match report {
                Ok(r) => (r.ready, r.ready, map_slack_status(r.status), r.message),
                Err(e) => (
                    false,
                    false,
                    ChannelConnectionStatus::Error,
                    self.slack.redact_error(cid, &e.to_string()),
                ),
            };
            return Ok((make_ping(&u, ok, ready, status, msg, started), u));
        }

        // OAuth Managed Slack connections: probe live Slack `auth.test` with the workspace's OAuth token.
        let mut u = self.slack_to_unified(cfg);
        let bundle = match self.slack_oauth.load(cid) {
            Ok(Some(b))
                if !b.bot_token.trim().is_empty()
                    && b.connection_id == cid
                    && u.external_scope_id.as_ref() == Some(&b.team_id) =>
            {
                b
            }
            Ok(_) => {
                let msg = "Missing or mismatched Slack OAuth grant. Re-authorize this workspace in Settings > Channels > Slack.".to_owned();
                let _ = self
                    .slack
                    .record_error_status(cid, SlackConnectionStatus::Error, &msg);
                u.status = ChannelConnectionStatus::Error;
                u.last_error = Some(msg.clone());
                return Ok((
                    make_ping(
                        &u,
                        false,
                        false,
                        ChannelConnectionStatus::Error,
                        msg,
                        started,
                    ),
                    u,
                ));
            }
            Err(err) => {
                let msg = self.slack.redact_error(cid, &err.to_string());
                u.status = ChannelConnectionStatus::Error;
                u.last_error = Some(msg.clone());
                return Ok((
                    make_ping(
                        &u,
                        false,
                        false,
                        ChannelConnectionStatus::Error,
                        msg,
                        started,
                    ),
                    u,
                ));
            }
        };

        let http = SlackHttp::new(&self.slack_api_base)
            .map_err(|e| UnifiedChannelError::Internal(e.to_string()))?;
        let token = SecretToken::new(bundle.bot_token.clone());
        match auth_test(&http, &token).await {
            Ok(info) if info.team_id != bundle.team_id => {
                let msg = "Slack returned a different workspace. Re-authorize the original workspace in Settings > Channels > Slack.".to_owned();
                u.status = ChannelConnectionStatus::Error;
                u.last_error = Some(msg.clone());
                Ok((make_ping(&u, false, false, u.status, msg, started), u))
            }
            Ok(info) => {
                let status = if u.enabled {
                    ChannelConnectionStatus::Connected
                } else {
                    ChannelConnectionStatus::Disabled
                };
                u.status = status;
                u.external_scope_id = Some(info.team_id.clone());
                if let Some(team) = info.team.clone() {
                    u.display_name = Some(team);
                }
                u.bot_handle = Some(info.bot_user_id.clone());
                u.last_error = None;
                let msg = format!(
                    "Verified Slack workspace {} (bot {})",
                    info.team_id, info.bot_user_id
                );
                Ok((make_ping(&u, true, u.enabled, status, msg, started), u))
            }
            Err(err) => {
                let redacted = redact_slack_error(&err.to_string(), &[&bundle.bot_token]);
                let _ =
                    self.slack
                        .record_error_status(cid, SlackConnectionStatus::Error, &redacted);
                u.status = ChannelConnectionStatus::Error;
                u.last_error = Some(redacted.clone());
                Ok((
                    make_ping(
                        &u,
                        false,
                        false,
                        ChannelConnectionStatus::Error,
                        redacted,
                        started,
                    ),
                    u,
                ))
            }
        }
    }
}
