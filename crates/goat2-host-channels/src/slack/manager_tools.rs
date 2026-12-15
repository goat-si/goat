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

/// A connection's tool settings read at call time ([SlackChannelManager::tool_connection]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackToolConnection {
    pub opt_ins: SlackToolOptIns,
    pub channel_scope: goat2_contracts::SlackChannelScope,
    pub allowed_channel_ids: Vec<String>,
}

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
    checked_user_token(token).map(|token| Some(token.to_owned()))
}

pub(super) fn checked_user_token(token: &str) -> Result<&str, SlackManagerError> {
    let token = token.trim();
    if !token.starts_with(SLACK_USER_TOKEN_PREFIX)
        || token.len() == SLACK_USER_TOKEN_PREFIX.len()
        || token.contains(char::is_whitespace)
    {
        return Err(SlackManagerError::InvalidToken(
            "the search user token must be a Slack user token (xoxp-)".into(),
        ));
    }
    Ok(token)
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

    /// What the tools read of a connection at call time; an unknown connection has every opt-in
    /// off and answers only listed channels with none listed.
    pub fn tool_connection(&self, connection_id: &str) -> SlackToolConnection {
        let map = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match map.get(connection_id) {
            Some(conn) => SlackToolConnection {
                opt_ins: conn.tool_opt_ins.clone(),
                channel_scope: conn.channel_scope,
                allowed_channel_ids: crate::channel_scope::normalized_scope_ids(
                    &conn.allowed_channel_ids,
                ),
            },
            None => SlackToolConnection {
                opt_ins: SlackToolOptIns::default(),
                channel_scope: goat2_contracts::SlackChannelScope::Listed,
                allowed_channel_ids: Vec::new(),
            },
        }
    }

    /// Keeps the scopes a running connection's status reports (`grantedScopes`), and forgets them
    /// when the connection starts again, so a report never outlives the token it describes.
    pub fn note_sidecar_status(&self, connection_id: &str, event: &serde_json::Value) {
        if event.get("type").and_then(serde_json::Value::as_str) != Some("status") {
            return;
        }
        let scopes = event
            .pointer("/status/grantedScopes")
            .and_then(serde_json::Value::as_array)
            .and_then(|values| {
                values
                    .iter()
                    .map(|v| v.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            });
        match scopes {
            Some(scopes) => self.record_granted_scopes(connection_id, scopes),
            None if event
                .pointer("/status/state")
                .and_then(serde_json::Value::as_str)
                == Some("connecting") =>
            {
                self.clear_granted_scopes(connection_id)
            }
            None => {}
        }
    }

    /// The workspace id of a connection, to tell connections apart in a message.
    pub fn tool_team(&self, connection_id: &str) -> Option<String> {
        let map = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.get(connection_id).and_then(|conn| conn.team_id.clone())
    }

    /// The display name from Slack's last successful Socket Mode identity check.
    pub fn tool_team_name(&self, connection_id: &str) -> Option<String> {
        self.connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(connection_id)
            .and_then(|conn| conn.team_name.clone())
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

    /// [Self::is_linked_user], or with `owner` [Self::is_owner_linked].
    pub fn is_linked(&self, [connection, team, user]: [&String; 3], owner: bool) -> bool {
        if owner {
            self.is_owner_linked(connection, team, user)
        } else {
            self.is_linked_user(connection, team, user)
        }
    }
}
