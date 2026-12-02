//! WebSocket RPC handlers for Slack settings, credentials (write-only), diagnostics, and user links.
//!
//! Handled on raw WebSocket frames before `ClientFrame` deserialization so write-only Slack
//! credentials (`appToken`, `botToken`, `signingSecret`) never enter the command dedup cache.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use goat2_contracts::{
    CommandError, RuntimeMode, SlackAuthMode, SlackBotBinding, SlackChannelScope,
    SlackConnectionConfig, SlackConnectionStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{Reason, command_error};

use super::auth::LinkedSlackUser;
use super::runtime::{SlackRuntime, now_ms};
use super::{SlackConfigureRequest, SlackCredentialsUpdate, SlackManagerError, redact_slack_error};

const DEFAULT_CONNECTION_ID: &str = "default";
const DEFAULT_GOAT_ACCOUNT_ID: &str = "local-owner";
const DEFAULT_LINK_CODE_TTL_MS: u64 = 10 * 60 * 1_000;

/// Returns `true` if `frame_type` is one of the 7 Slack WS RPC frame types.
pub fn is_slack_rpc(frame_type: &str) -> bool {
    matches!(
        frame_type,
        "slack_get_settings"
            | "slack_save_settings"
            | "slack_test_ping"
            | "slack_reconnect"
            | "slack_disconnect"
            | "slack_generate_link_code"
            | "slack_unlink_user"
    )
}

/// Wire envelope matching `HostFrame::CommandResult { ok: true, value: Some(...) }` without
/// touching `goat2-contracts`.
pub fn command_ok_frame(req_id: String, value: Value) -> Value {
    json!({
        "type": "command_result",
        "reqId": req_id,
        "ok": true,
        "value": value,
    })
}

/// Public wire representation of a linked Slack user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackLinkedUserWire {
    pub slack_user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub goat_account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_at: Option<String>,
}

impl From<LinkedSlackUser> for SlackLinkedUserWire {
    fn from(user: LinkedSlackUser) -> Self {
        Self {
            slack_user_id: user.slack_user_id,
            display_name: None,
            goat_account_id: user.goat_account_id,
            linked_at: format_rfc3339_ms(user.linked_at_ms),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectionIdArg {
    #[serde(default)]
    connection_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CredentialsArg {
    #[serde(default)]
    app_token: Option<String>,
    #[serde(default)]
    bot_token: Option<String>,
    #[serde(default)]
    signing_secret: Option<String>,
    #[serde(default)]
    clear_credentials: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveSettingsArg {
    #[serde(default)]
    connection_id: Option<String>,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    auth_mode: Option<SlackAuthMode>,
    #[serde(default)]
    unlinked_runtime_mode_ceiling: Option<RuntimeMode>,
    #[serde(default)]
    channel_scope: Option<SlackChannelScope>,
    #[serde(default)]
    allowed_channel_ids: Option<Vec<String>>,
    #[serde(default)]
    bot_bindings: Option<Vec<SlackBotBinding>>,
    #[serde(default)]
    credentials: Option<CredentialsArg>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GenerateLinkCodeArg {
    #[serde(default)]
    connection_id: Option<String>,
    #[serde(default)]
    goat_account_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnlinkUserArg {
    #[serde(default)]
    connection_id: Option<String>,
    slack_user_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GetSettingsResp {
    connection: Option<SlackConnectionConfig>,
    connections: Vec<SlackConnectionConfig>,
    linked_users: Vec<SlackLinkedUserWire>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveSettingsResp {
    connection: SlackConnectionConfig,
    linked_users: Vec<SlackLinkedUserWire>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TestPingResp {
    ok: bool,
    connection_id: String,
    status: SlackConnectionStatus,
    ready: bool,
    has_app_token: bool,
    has_bot_token: bool,
    has_signing_secret: bool,
    lease_active: bool,
    lease_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    team_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bot_user_id: Option<String>,
    message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConnectionOnlyResp {
    connection: SlackConnectionConfig,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GenerateLinkCodeResp {
    code: String,
    expires_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct UnlinkUserResp {
    unlinked: bool,
    linked_users: Vec<SlackLinkedUserWire>,
}

/// Dispatches one Slack WS RPC frame against `runtime`.
#[allow(clippy::result_large_err)]
pub async fn handle_rpc(
    runtime: &Arc<SlackRuntime>,
    frame_type: &str,
    payload: Value,
) -> Result<Value, CommandError> {
    match frame_type {
        "slack_get_settings" => handle_get_settings(runtime, payload).await,
        "slack_save_settings" => handle_save_settings(runtime, payload).await,
        "slack_test_ping" => handle_test_ping(runtime, payload).await,
        "slack_reconnect" => handle_reconnect(runtime, payload).await,
        "slack_disconnect" => handle_disconnect(runtime, payload).await,
        "slack_generate_link_code" => handle_generate_link_code(runtime, payload).await,
        "slack_unlink_user" => handle_unlink_user(runtime, payload).await,
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unknown Slack RPC type",
        )),
    }
}

async fn handle_get_settings(
    runtime: &Arc<SlackRuntime>,
    payload: Value,
) -> Result<Value, CommandError> {
    let args: ConnectionIdArg = parse_args(payload)?;
    let requested_id = normalize_opt_id(args.connection_id);
    let mgr = Arc::clone(runtime.manager());
    let ts = now_ms();
    let resp =
        tokio::task::spawn_blocking(move || -> Result<GetSettingsResp, SlackManagerError> {
            let connections = mgr.list_connections(ts)?;
            let selected = if let Some(ref cid) = requested_id {
                mgr.get_connection(cid, ts)?
            } else {
                connections
                    .iter()
                    .find(|c| c.connection_id == DEFAULT_CONNECTION_ID)
                    .cloned()
                    .or_else(|| connections.first().cloned())
            };
            let linked_users = match &selected {
                Some(conn) => mgr
                    .list_linked_users(&conn.connection_id)?
                    .into_iter()
                    .map(SlackLinkedUserWire::from)
                    .collect(),
                None => Vec::new(),
            };
            Ok(GetSettingsResp {
                connection: selected,
                connections,
                linked_users,
            })
        })
        .await
        .map_err(|err| command_error(Reason::Internal, err.to_string()))?
        .map_err(map_manager_error)?;

    to_json(resp)
}

async fn handle_save_settings(
    runtime: &Arc<SlackRuntime>,
    payload: Value,
) -> Result<Value, CommandError> {
    let args: SaveSettingsArg = parse_args(payload)?;
    let connection_id =
        normalize_opt_id(args.connection_id).unwrap_or_else(|| DEFAULT_CONNECTION_ID.to_owned());

    let credentials = args.credentials.map(|c| SlackCredentialsUpdate {
        app_token: c.app_token,
        bot_token: c.bot_token,
        signing_secret: c.signing_secret,
        clear_credentials: c.clear_credentials,
    });
    let req = SlackConfigureRequest {
        connection_id: connection_id.clone(),
        enabled: args.enabled,
        credentials,
        team_id: None,
        bot_user_id: None,
        auth_mode: args.auth_mode,
        unlinked_runtime_mode_ceiling: args.unlinked_runtime_mode_ceiling,
        channel_scope: args.channel_scope,
        allowed_channel_ids: args.allowed_channel_ids,
        bot_bindings: args.bot_bindings,
    };

    let connection = runtime
        .save_settings(req)
        .await
        .map_err(map_manager_error)?;

    let mgr = Arc::clone(runtime.manager());
    let cid = connection.connection_id.clone();
    let linked_users = tokio::task::spawn_blocking(move || mgr.list_linked_users(&cid))
        .await
        .map_err(|err| command_error(Reason::Internal, err.to_string()))?
        .map_err(map_manager_error)?
        .into_iter()
        .map(SlackLinkedUserWire::from)
        .collect();

    to_json(SaveSettingsResp {
        connection,
        linked_users,
    })
}

async fn handle_test_ping(
    runtime: &Arc<SlackRuntime>,
    payload: Value,
) -> Result<Value, CommandError> {
    let args: ConnectionIdArg = parse_args(payload)?;
    let connection_id = resolve_connection_id(runtime, args.connection_id).await?;
    let ping = runtime
        .test_ping(&connection_id)
        .await
        .map_err(map_manager_error)?;
    to_json(TestPingResp {
        ok: ping.ok,
        connection_id: ping.connection_id,
        status: ping.status,
        ready: ping.ready,
        has_app_token: ping.has_app_token,
        has_bot_token: ping.has_bot_token,
        has_signing_secret: ping.has_signing_secret,
        lease_active: ping.lease_active,
        lease_seq: ping.lease_seq,
        latency_ms: Some(ping.latency_ms),
        team_name: ping.team_name,
        bot_user_id: ping.bot_user_id,
        message: ping.message,
    })
}

async fn handle_reconnect(
    runtime: &Arc<SlackRuntime>,
    payload: Value,
) -> Result<Value, CommandError> {
    let args: ConnectionIdArg = parse_args(payload)?;
    let connection_id = resolve_connection_id(runtime, args.connection_id).await?;
    let connection = runtime
        .reconnect(&connection_id)
        .await
        .map_err(map_manager_error)?;
    to_json(ConnectionOnlyResp { connection })
}

async fn handle_disconnect(
    runtime: &Arc<SlackRuntime>,
    payload: Value,
) -> Result<Value, CommandError> {
    let args: ConnectionIdArg = parse_args(payload)?;
    let connection_id = resolve_connection_id(runtime, args.connection_id).await?;
    let connection = runtime
        .disconnect(&connection_id)
        .await
        .map_err(map_manager_error)?;
    to_json(ConnectionOnlyResp { connection })
}

async fn handle_generate_link_code(
    runtime: &Arc<SlackRuntime>,
    payload: Value,
) -> Result<Value, CommandError> {
    let args: GenerateLinkCodeArg = parse_args(payload)?;
    let connection_id = resolve_connection_id(runtime, args.connection_id).await?;
    let goat_account_id = normalize_opt_id(args.goat_account_id)
        .unwrap_or_else(|| DEFAULT_GOAT_ACCOUNT_ID.to_owned());

    let mgr = Arc::clone(runtime.manager());
    let ts = now_ms();
    let issued = tokio::task::spawn_blocking(move || {
        mgr.issue_link_code(
            &connection_id,
            &goat_account_id,
            ts,
            DEFAULT_LINK_CODE_TTL_MS,
        )
    })
    .await
    .map_err(|err| command_error(Reason::Internal, err.to_string()))?
    .map_err(map_manager_error)?;

    let expires_at = format_rfc3339_ms(issued.expires_at_ms)
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_owned());
    to_json(GenerateLinkCodeResp {
        code: issued.code,
        expires_at,
    })
}

async fn handle_unlink_user(
    runtime: &Arc<SlackRuntime>,
    payload: Value,
) -> Result<Value, CommandError> {
    let args: UnlinkUserArg = parse_args(payload)?;
    let slack_user_id = args.slack_user_id.trim().to_owned();
    if slack_user_id.is_empty() {
        return Err(command_error(
            Reason::InvalidRequest,
            "slackUserId must be non-empty",
        ));
    }
    let connection_id = resolve_connection_id(runtime, args.connection_id).await?;

    let mgr = Arc::clone(runtime.manager());
    let (unlinked, linked_users) = tokio::task::spawn_blocking(move || {
        let unlinked = mgr.unlink_user_by_slack_id(&connection_id, &slack_user_id)?;
        let linked = mgr
            .list_linked_users(&connection_id)?
            .into_iter()
            .map(SlackLinkedUserWire::from)
            .collect();
        Ok::<_, SlackManagerError>((unlinked, linked))
    })
    .await
    .map_err(|err| command_error(Reason::Internal, err.to_string()))?
    .map_err(map_manager_error)?;

    to_json(UnlinkUserResp {
        unlinked,
        linked_users,
    })
}

async fn resolve_connection_id(
    runtime: &Arc<SlackRuntime>,
    explicit: Option<String>,
) -> Result<String, CommandError> {
    if let Some(cid) = normalize_opt_id(explicit) {
        return Ok(cid);
    }
    let mgr = Arc::clone(runtime.manager());
    let ts = now_ms();
    let list = tokio::task::spawn_blocking(move || mgr.list_connections(ts))
        .await
        .map_err(|err| command_error(Reason::Internal, err.to_string()))?
        .map_err(map_manager_error)?;
    if list
        .iter()
        .any(|c| c.connection_id == DEFAULT_CONNECTION_ID)
    {
        Ok(DEFAULT_CONNECTION_ID.to_owned())
    } else if let Some(first) = list.first() {
        Ok(first.connection_id.clone())
    } else {
        Ok(DEFAULT_CONNECTION_ID.to_owned())
    }
}

fn normalize_opt_id(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}

fn format_rfc3339_ms(ms: u64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(ms.min(i64::MAX as u64) as i64).map(|dt| dt.to_rfc3339())
}

#[allow(clippy::result_large_err)]
fn parse_args<T: serde::de::DeserializeOwned>(payload: Value) -> Result<T, CommandError> {
    serde_json::from_value(payload).map_err(|err| {
        command_error(
            Reason::InvalidRequest,
            redact_slack_error(&format!("invalid Slack RPC payload: {err}"), &[]),
        )
    })
}

#[allow(clippy::result_large_err)]
fn to_json<T: Serialize>(value: T) -> Result<Value, CommandError> {
    serde_json::to_value(value).map_err(|err| command_error(Reason::Internal, err.to_string()))
}

fn map_manager_error(err: SlackManagerError) -> CommandError {
    let safe_msg = redact_slack_error(&err.to_string(), &[]);
    match err {
        SlackManagerError::ConnectionNotFound(_) => CommandError {
            code: goat2_contracts::AgentSurfaceErrorCode::NotFound,
            reason: "not_found".into(),
            message: safe_msg,
            retryable: false,
            details: None,
        },
        SlackManagerError::InvalidConnectionId(_)
        | SlackManagerError::MissingCredentials { .. }
        | SlackManagerError::InvalidToken(_)
        | SlackManagerError::WorkspaceMismatch { .. }
        | SlackManagerError::BotBinding(_)
        | SlackManagerError::ConnectionDisabled(_) => {
            command_error(Reason::InvalidRequest, safe_msg)
        }
        SlackManagerError::Lease(_) => command_error(Reason::NotAvailable, safe_msg),
        SlackManagerError::Dedup(_)
        | SlackManagerError::Outbox(_)
        | SlackManagerError::AuthStore(_)
        | SlackManagerError::ConfigStore(_)
        | SlackManagerError::SecretStore(_) => command_error(Reason::Internal, safe_msg),
    }
}
