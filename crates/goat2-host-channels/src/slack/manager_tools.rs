//! The Slack tool settings of a connection: the opt-ins and the write-only user token saved by
//! `configure`, the tool gate agents see ([goat2_contracts::SlackToolGate]), and the conversion
//! of a `slack_channel` configure op into a [SlackConfigureRequest].

use goat2_contracts::{
    SLACK_HISTORY_CHANNEL_LIMIT, SlackChannelOp, SlackToolGate, SlackToolOptIns,
};

use super::{
    SlackChannelManager, SlackConfigureRequest, SlackCredentialsUpdate, SlackManagerError,
    user_token_secret_name,
};

/// The GOAT account a link code links to: the owner of this host.
pub const SLACK_OWNER_ACCOUNT_ID: &str = "owner";

/// Prefix of a Slack user token, the only token the search opt-in takes.
pub const SLACK_USER_TOKEN_PREFIX: &str = "xoxp-";

impl SlackManagerError {
    /// The request itself was wrong (bad id, token, binding or opt-in), so the settings page shows
    /// the message next to the form.
    pub fn is_invalid_request(&self) -> bool {
        matches!(
            self,
            Self::InvalidConnectionId(_)
                | Self::MissingCredentials { .. }
                | Self::InvalidToken(_)
                | Self::InvalidToolOptIns(_)
                | Self::WorkspaceMismatch { .. }
                | Self::BotBinding(_)
        )
    }
}

impl SlackConfigureRequest {
    /// The request a `configure` op makes (absent connection id: `default_connection_id`);
    /// None for every other op. Write-only secrets move from the wire type straight in.
    pub fn from_op(op: SlackChannelOp, default_connection_id: &str) -> Option<Self> {
        let SlackChannelOp::Configure {
            connection_id,
            enabled,
            auth_mode,
            unlinked_runtime_mode_ceiling,
            channel_scope,
            allowed_channel_ids,
            bot_bindings,
            credentials,
            tool_opt_ins,
        } = op
        else {
            return None;
        };
        let secret = |s: Option<goat2_contracts::SecretPlaintext>| s.map(|s| s.as_str().to_owned());
        Some(Self {
            connection_id: connection_id.unwrap_or_else(|| default_connection_id.to_owned()),
            enabled,
            credentials: credentials.map(|c| SlackCredentialsUpdate {
                app_token: secret(c.app_token),
                bot_token: secret(c.bot_token),
                signing_secret: secret(c.signing_secret),
                user_token: secret(c.user_token),
                clear_user_token: c.clear_user_token,
                clear_credentials: c.clear_credentials,
            }),
            auth_mode: Some(auth_mode),
            unlinked_runtime_mode_ceiling: Some(unlinked_runtime_mode_ceiling),
            channel_scope: Some(channel_scope),
            allowed_channel_ids: Some(allowed_channel_ids),
            bot_bindings: Some(bot_bindings),
            tool_opt_ins,
            ..Self::default()
        })
    }
}

/// The user token a configure request saves, checked: only an `xoxp-` token is taken.
pub(super) fn requested_user_token(
    creds: Option<&SlackCredentialsUpdate>,
) -> Result<Option<String>, SlackManagerError> {
    let Some(token) = creds
        .and_then(|c| c.user_token.as_deref())
        .map(str::trim)
        .filter(|t| !t.is_empty())
    else {
        return Ok(None);
    };
    if !token.starts_with(SLACK_USER_TOKEN_PREFIX) {
        return Err(SlackManagerError::InvalidToken(
            "the search user token must be a Slack user token (xoxp-)".into(),
        ));
    }
    Ok(Some(token.to_owned()))
}

/// Opt-ins as saved: history channel ids trimmed, deduplicated and checked (public or private
/// channel ids, at most [SLACK_HISTORY_CHANNEL_LIMIT]).
pub(super) fn normalized_opt_ins(
    mut opt_ins: SlackToolOptIns,
) -> Result<SlackToolOptIns, SlackManagerError> {
    let mut ids: Vec<String> = Vec::new();
    for raw in &opt_ins.history_channel_ids {
        let id = raw.trim();
        if id.is_empty() || ids.iter().any(|known| known == id) {
            continue;
        }
        let valid = id.len() <= 32
            && matches!(id.as_bytes()[0], b'C' | b'G')
            && id.len() >= 9
            && id
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        if !valid {
            return Err(SlackManagerError::InvalidToolOptIns(format!(
                "{id} is not a Slack channel id"
            )));
        }
        ids.push(id.to_owned());
    }
    if ids.len() > SLACK_HISTORY_CHANNEL_LIMIT {
        return Err(SlackManagerError::InvalidToolOptIns(format!(
            "at most {SLACK_HISTORY_CHANNEL_LIMIT} history channels"
        )));
    }
    opt_ins.history_channel_ids = ids;
    Ok(opt_ins)
}

impl SlackChannelManager {
    /// What `connection_id` turns on for agents. `running`: its bridge holds the lease now. Reads
    /// only memory, so every tool listing can ask.
    pub fn tool_gate(&self, connection_id: &str, running: bool) -> SlackToolGate {
        let map = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match map.get(connection_id) {
            Some(conn) => SlackToolGate::new(
                running && conn.enabled,
                &conn.tool_opt_ins,
                conn.has_user_token,
            ),
            None => SlackToolGate::default(),
        }
    }

    /// The saved opt-ins (all off for an unknown connection).
    pub fn tool_opt_ins(&self, connection_id: &str) -> SlackToolOptIns {
        let map = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.get(connection_id)
            .map(|conn| conn.tool_opt_ins.clone())
            .unwrap_or_default()
    }

    /// The saved user token, read for one search call only.
    pub fn user_token(&self, connection_id: &str) -> Result<Option<String>, SlackManagerError> {
        self.get_secret_string(&user_token_secret_name(connection_id))
    }

    /// Whether the Slack user is linked to the owner's GOAT account on this connection (search
    /// runs with the owner's user token, so any other linked account is refused).
    pub fn is_owner_linked(&self, connection_id: &str, team_id: &str, slack_user_id: &str) -> bool {
        self.auth
            .lookup_linked_account(connection_id, team_id, slack_user_id)
            .ok()
            .flatten()
            .is_some_and(|account| account == SLACK_OWNER_ACCOUNT_ID)
    }

    /// Whether the Slack user is linked to a GOAT account on this connection.
    pub fn is_linked_user(&self, connection_id: &str, team_id: &str, slack_user_id: &str) -> bool {
        self.auth
            .lookup_linked_account(connection_id, team_id, slack_user_id)
            .ok()
            .flatten()
            .is_some()
    }
}
