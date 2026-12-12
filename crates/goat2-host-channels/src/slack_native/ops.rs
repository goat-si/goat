//! The `slack/*` methods (`SlackIpc.dispatch` of `apps/engine-helper/src/slack/ipc.ts`):
//! connection lifecycle (`auth_test`, `start`, `stop`, `lease`, `track`, `status`,
//! `inbound_result`), `post`, `list_channels`, `download_file`, `manifest`, and the tool
//! methods. The agent-surface methods are in [super::ops_agent].

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use super::error::{IpcCode, IpcError, SlackError, classify_post_failure};
use super::manifest::{
    ManifestOptions, ManifestProfile, build_slack_app_manifest, encode_slack_manifest_deep_link,
    render_slack_manifest_yaml,
};
use super::messages::{OutboundMessage, deliver_outbound, list_channels};
use super::params::{
    Params, customize, opt_ms, opt_records, opt_str, reply_address, req_str, seq, strings,
    take_token,
};
use super::rate_limit::RateLimiter;
use super::routing::RoutingConfig;
use super::sidecar::{Sidecar, SidecarOptions};
use super::streams::StreamRegistry;
use super::tools::{SLACK_TOOL_METHODS, dispatch as dispatch_tool};
use super::transport::{Connection, Runtime};
use super::web_api::{ApiCtx, auth_test, connections_open};

const AUTH_TEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound for a one-shot `slack/list_channels` with a token from the settings page.
const LIST_CHANNELS_TIMEOUT: Duration = Duration::from_secs(30);

impl Runtime {
    pub(super) async fn dispatch(
        self: &Arc<Self>,
        method: &str,
        mut params: Params,
    ) -> Result<Value, IpcError> {
        if self.is_closed() {
            return Err(IpcError::new(
                IpcCode::Unavailable,
                "Slack helper is closing",
            ));
        }
        match method {
            "slack/auth_test" => self.auth_test(&mut params).await,
            "slack/start" => self.start(&mut params).await,
            "slack/stop" => self.stop(&params),
            "slack/lease" => self.lease(&params),
            "slack/track" => self.track(&params),
            "slack/post" => self.post(&params).await,
            "slack/status" => Ok(self
                .entry(&req_str(&params, "connectionId")?)?
                .sidecar
                .status()),
            "slack/inbound_result" => {
                let id = req_str(&params, "handoffId")?;
                let ok = params.get("ok") == Some(&Value::Bool(true));
                let settled = self.settle_handoff(&id, ok, opt_str(&params, "reason"));
                Ok(json!({ "settled": settled }))
            }
            "slack/set_status" => self.set_status(&params).await,
            "slack/set_suggested_prompts" => self.set_suggested_prompts(&params).await,
            "slack/rename_session" => self.rename_session(&params).await,
            "slack/react" => self.react(&params).await,
            "slack/stream_start" => self.stream_start(&params).await,
            "slack/stream_append" => self.stream_append(&params).await,
            "slack/stream_stop" => self.stream_stop(&params).await,
            "slack/update_message" => self.update_message(&params).await,
            "slack/list_channels" => self.list_channels(&mut params).await,
            "slack/download_file" => self.download_file(&params).await,
            "slack/manifest" => manifest(&params),
            tool if SLACK_TOOL_METHODS.contains(&tool) => {
                let (ctx, _) = self.leased(&params)?;
                Ok(dispatch_tool(&ctx, tool, params).await?)
            }
            other => Err(IpcError::bad_request(format!(
                "unknown Slack method {other}"
            ))),
        }
    }

    pub(super) fn entry(&self, connection_id: &str) -> Result<Arc<Connection>, IpcError> {
        self.connections()
            .get(connection_id)
            .cloned()
            .ok_or_else(|| {
                IpcError::new(
                    IpcCode::Unavailable,
                    format!("Slack connection {connection_id} is not running"),
                )
            })
    }

    /// `withLease`: the connection's lease-fenced, rate-limited Web API context for `leaseSeq`.
    pub(super) fn leased(&self, params: &Params) -> Result<(ApiCtx, Arc<Connection>), IpcError> {
        let entry = self.entry(&req_str(params, "connectionId")?)?;
        let lease_seq = seq(params, "leaseSeq")?;
        entry.sidecar.assert_active_lease(lease_seq)?;
        Ok((entry.sidecar.api_ctx(lease_seq), entry))
    }

    /// Verifies both tokens: `auth.test` for the bot token, `apps.connections.open` for the
    /// app token.
    async fn auth_test(&self, params: &mut Params) -> Result<Value, IpcError> {
        let app_token = take_token(params, "appToken")?;
        let bot_token = take_token(params, "botToken")?;
        let checks = async {
            let info = auth_test(&self.http, &bot_token).await?;
            connections_open(&self.http, &app_token).await?;
            Ok::<_, SlackError>(info)
        };
        let info = match tokio::time::timeout(AUTH_TEST_TIMEOUT, checks).await {
            Ok(Ok(info)) => info,
            Ok(Err(error @ (SlackError::Auth { .. } | SlackError::Api { .. }))) => {
                return Err(IpcError::new(IpcCode::Refused, error.redacted()));
            }
            Ok(Err(error)) => return Err(IpcError::new(IpcCode::Transport, error.redacted())),
            Err(_) => {
                return Err(IpcError::new(
                    IpcCode::Refused,
                    "Slack did not answer the token check in time",
                ));
            }
        };
        let mut answer = json!({ "teamId": info.team_id, "botUserId": info.bot_user_id });
        if let Some(scopes) = info.granted_scopes {
            answer["grantedScopes"] = json!(scopes);
        }
        if let Some(team) = info.team {
            answer["teamName"] = json!(team);
        }
        if let Some(bot_id) = info.bot_id {
            answer["botId"] = json!(bot_id);
        }
        Ok(answer)
    }

    async fn start(self: &Arc<Self>, params: &mut Params) -> Result<Value, IpcError> {
        let connection_id = req_str(params, "connectionId")?;
        let app_token = take_token(params, "appToken")?;
        let bot_token = take_token(params, "botToken")?;
        let bot_user_id = req_str(params, "botUserId")?;
        let team_id = req_str(params, "teamId")?;
        let lease_seq = seq(params, "leaseSeq")?;
        let lease_expires_at_ms = opt_ms(params, "leaseExpiresAtMs");
        let listed = params.get("channelScope").and_then(Value::as_str) == Some("listed");
        let allowed: HashSet<String> = strings(params, "allowedChannelIds")?.into_iter().collect();
        let tracked: HashSet<String> = strings(params, "trackedThreadKeys")?.into_iter().collect();
        let previous = self.connections().remove(&connection_id);
        if let Some(previous) = previous {
            previous.sidecar.shutdown("restarted by the host");
        }
        let options = SidecarOptions {
            connection_id: connection_id.clone(),
            app_token: Arc::new(app_token),
            bot_token: Arc::new(bot_token),
            routing: RoutingConfig {
                bot_user_id,
                team_id,
                channel_scope_listed: listed,
                allowed_channel_ids: allowed,
                ..RoutingConfig::default()
            },
            tracked,
            lease_seq,
            lease_expires_at_ms,
            // Off until the host handles agent stop / surface / button events.
            emit_agent_events: params.get("agentEvents") == Some(&Value::Bool(true)),
            ack_timeout: self.handoff_timeout,
            reconnect: self.reconnect.clone(),
        };
        let sidecar = Sidecar::new(options, self.http.clone(), self.hooks(&connection_id));
        let entry = Arc::new(Connection {
            sidecar: sidecar.clone(),
            streams: std::sync::Mutex::new(StreamRegistry::default()),
            post_lock: tokio::sync::Mutex::new(()),
        });
        self.connections()
            .insert(connection_id.clone(), entry.clone());
        if let Err(error) = sidecar.start().await {
            sidecar.shutdown("start failed");
            let mut connections = self.connections();
            if connections
                .get(&connection_id)
                .is_some_and(|current| Arc::ptr_eq(current, &entry))
            {
                connections.remove(&connection_id);
            }
            return Err(IpcError::new(IpcCode::Refused, error.redacted()));
        }
        Ok(sidecar.status())
    }

    fn stop(&self, params: &Params) -> Result<Value, IpcError> {
        let connection_id = req_str(params, "connectionId")?;
        let removed = self.connections().remove(&connection_id);
        if let Some(entry) = &removed {
            let reason = opt_str(params, "reason").unwrap_or_else(|| "stopped by the host".into());
            entry.sidecar.shutdown(&reason);
        }
        Ok(json!({ "stopped": removed.is_some() }))
    }

    fn lease(&self, params: &Params) -> Result<Value, IpcError> {
        let entry = self.entry(&req_str(params, "connectionId")?)?;
        let lease_seq = seq(params, "leaseSeq")?;
        let accepted = entry
            .sidecar
            .update_lease(lease_seq, opt_ms(params, "expiresAtMs"));
        Ok(json!({ "accepted": accepted }))
    }

    fn track(&self, params: &Params) -> Result<Value, IpcError> {
        let entry = self.entry(&req_str(params, "connectionId")?)?;
        let tracked = entry.sidecar.track(strings(params, "conversationKeys")?);
        Ok(json!({ "tracked": tracked }))
    }

    /// `slack/post`: one outbox row; the answer is always an outcome the outbox records.
    async fn post(&self, params: &Params) -> Result<Value, IpcError> {
        let entry = self.entry(&req_str(params, "connectionId")?)?;
        let blocks = opt_records(params, "blocks")?;
        let lease_seq = seq(params, "leaseSeq")?;
        let request = OutboundMessage {
            reply_address: reply_address(params)?,
            text: params
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            blocks,
            use_markdown_block: params.get("useMarkdownBlock") == Some(&Value::Bool(true)),
            customize: customize(params)?,
        };
        if super::validate::js_trim(&request.text).is_empty() {
            return Err(IpcError::bad_request("text must be non-empty"));
        }
        let _turn = entry.post_lock.lock().await;
        let started = Arc::new(AtomicBool::new(false));
        let mut ctx = entry.sidecar.api_ctx(lease_seq);
        ctx.post_started = Some(started.clone());
        Ok(match deliver_outbound(&ctx, &request).await {
            Ok(result) => result.to_outcome(),
            Err(error) => classify_post_failure(&error, started.load(Ordering::SeqCst)),
        })
    }

    /// Channels for the picker: through a running connection, or one-shot with a `botToken`
    /// from the settings page.
    async fn list_channels(&self, params: &mut Params) -> Result<Value, IpcError> {
        if !params.contains_key("botToken") {
            let (ctx, _) = self.leased(params)?;
            return Ok(list_channels(&ctx).await?);
        }
        let token = take_token(params, "botToken")?;
        let limiter = Arc::new(RateLimiter::default());
        let mut ctx = ApiCtx::new(self.http.clone(), Arc::new(token));
        ctx.limiter = Some(limiter.clone());
        let listed = tokio::time::timeout(LIST_CHANNELS_TIMEOUT, list_channels(&ctx)).await;
        limiter.abort_all("list_channels finished");
        match listed {
            Ok(answer) => Ok(answer?),
            Err(_) => Err(IpcError::new(
                IpcCode::Transport,
                "conversations.list did not answer in time",
            )),
        }
    }

    /// Downloads a Slack file to the host-chosen absolute `destPath` (temp file, then rename).
    async fn download_file(&self, params: &Params) -> Result<Value, IpcError> {
        let url = req_str(params, "url")?;
        let dest = req_str(params, "destPath")?;
        if !Path::new(&dest).is_absolute() {
            return Err(IpcError::bad_request("destPath must be absolute"));
        }
        let max_bytes = opt_ms(params, "maxBytes");
        let lease_seq = seq(params, "leaseSeq")?;
        let (ctx, entry) = self.leased(params)?;
        let file = super::download::download_file(&ctx, &url, max_bytes).await?;
        let partial = format!("{dest}.part-{}", uuid::Uuid::new_v4());
        let written = write_private(&partial, &file.bytes).await;
        let published = match written {
            Ok(()) => match entry.sidecar.assert_active_lease(lease_seq) {
                // The lease may have been lost while the body streamed: publish nothing then.
                Err(error) => Err(IpcError::from(error)),
                Ok(()) => tokio::fs::rename(&partial, &dest)
                    .await
                    .map_err(|e| write_error(&e)),
            },
            Err(error) => Err(write_error(&error)),
        };
        if let Err(error) = published {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(error);
        }
        Ok(json!({
            "path": dest,
            "sizeBytes": file.bytes.len(),
            "contentType": file.content_type,
        }))
    }
}

fn write_error(error: &std::io::Error) -> IpcError {
    IpcError::new(
        IpcCode::Transport,
        format!("could not write the file: {error}"),
    )
}

/// Writes `bytes` to a new file readable only by its owner.
async fn write_private(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await?;
    file.write_all(bytes).await?;
    file.flush().await
}

/// The app manifest for the setup screen: JSON, YAML and the create-app deep link.
fn manifest(params: &Params) -> Result<Value, IpcError> {
    let profile = if params.get("profile").and_then(Value::as_str) == Some("minimal") {
        ManifestProfile::Minimal
    } else {
        ManifestProfile::Recommended
    };
    let options = ManifestOptions {
        app_name: req_str(params, "appName")?,
        description: opt_str(params, "description"),
        bot_display_name: opt_str(params, "botDisplayName"),
        agent_description: opt_str(params, "agentDescription"),
        background_color: None,
        profile,
    };
    let manifest = build_slack_app_manifest(&options).map_err(IpcError::bad_request)?;
    Ok(json!({
        "manifest": serde_json::to_value(&manifest).map_err(|e| IpcError::bad_request(e.to_string()))?,
        "yaml": render_slack_manifest_yaml(&manifest),
        "deepLink": encode_slack_manifest_deep_link(&manifest),
    }))
}
