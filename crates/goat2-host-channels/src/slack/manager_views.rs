//! What the `slack_channel` command answers, built from the manager: the settings result (the
//! connection and its linked people), the ping view, and the token-free opt-in save a paired
//! phone may make. Moved out of goat2-host-core's `slack_runtime::command`.

use goat2_contracts::{
    SlackChannelResult, SlackConnectionConfig, SlackConnectionStatus, SlackLinkedUserView,
    SlackPingView, SlackToolOptIns,
};

use super::{SlackChannelManager, SlackManagerError, SlackPingReport};
use crate::slack_bridge::rfc3339;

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
                team_name: None,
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
        let opt_ins = super::manager_tools::normalized_opt_ins(opt_ins)?;
        let stored = {
            let mut map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let conn = map
                .get_mut(connection_id)
                .ok_or_else(|| SlackManagerError::ConnectionNotFound(connection_id.to_owned()))?;
            conn.tool_opt_ins = opt_ins;
            conn.clone()
        };
        self.persist_connection(&stored)?;
        self.settings_result(connection_id, now_ms)
    }
}
