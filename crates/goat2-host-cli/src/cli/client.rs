//! Verified local WebSocket client for the `goat2` CLI.
//!
//! Host discovery matches `connect.rs` and adds credential-file hardening:
//! - refuses symlinks and non-regular `host.json` files
//! - on Unix, refuses `host.json` with group/other permission bits (`mode & 0o077 != 0`)
//! - verifies `/health` matches `instance`, `pid`, and canonical `dataDir`
//! - authenticates `/ws` via `Authorization: Bearer <token>` header (never in the URL)
//! - scrubs the host credential and secret patterns from every output and error

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    BotProfile, ChannelAttentionEvent, ClientFrame, CommandError, CommandValue, FleetSnapshot,
    HostFrame, HostSettings, MachineRef, ModelSelection, PhoneInvite, PhoneRow,
    ProviderConfigPatch, ProviderInstanceId, ServerProviderEntry, UsageLedgerSnapshot,
    UsageLedgerWindow,
};
use serde_json::{Map, Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

use super::CliOutcome;
use super::args::CliCommand;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const REFRESH_PROVIDERS_TIMEOUT: Duration = Duration::from_secs(60);

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Scrubs explicit secrets and known secret patterns from free-form text.
pub(crate) fn scrub_text(text: &str, extra_secrets: &[String]) -> String {
    let mut scrubbed = text.to_owned();
    for secret in extra_secrets {
        if !secret.is_empty() {
            scrubbed = scrubbed.replace(secret.as_str(), "[REDACTED]");
        }
    }
    let redacted = crate::secrets::redact::redact_text(&scrubbed);
    crate::auth::client_tokens::redact_client_tokens(&redacted)
}

/// Validates that `<data_dir>/host.json` is a regular file with safe permissions (0600 on Unix).
pub(crate) fn validate_credential_file(path: &Path) -> Result<(), CliOutcome> {
    let meta = std::fs::symlink_metadata(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            CliOutcome::error(
                "host_not_running",
                "no running goat2-host found for this data directory",
            )
        } else {
            CliOutcome::error(
                "host_not_running",
                format!(
                    "unable to inspect host.json: {}",
                    scrub_text(&err.to_string(), &[])
                ),
            )
        }
    })?;

    if !meta.file_type().is_file() {
        return Err(CliOutcome::error(
            "insecure_credential_file",
            "host.json must be a regular file (symlinks are refused)",
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(CliOutcome::error(
                "insecure_credential_file",
                "host.json permissions are too open (must be 0600)",
            ));
        }
    }

    Ok(())
}

/// Maps a host `CommandError` into a [`CliOutcome`], preserving exit code 2 for approval flows.
pub(crate) fn map_command_error(error: Option<CommandError>, secrets: &[String]) -> CliOutcome {
    let Some(err) = error else {
        return CliOutcome::error("command_failed", "command failed without error details");
    };
    let message = scrub_text(&err.message, secrets);
    if is_approval_reason(&err.reason) {
        let mut details = err.details;
        if let Some(ref mut d) = details {
            crate::control::redact_value(d, secrets);
        }
        let handoff_id = details.as_ref().and_then(|d| {
            d.get("handoffId")
                .or_else(|| d.get("handoff_id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        return CliOutcome::NeedsApproval {
            handoff_id,
            message,
            details,
        };
    }
    let code = if err.reason.is_empty() {
        serde_json::to_value(err.code)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "command_failed".to_owned())
    } else {
        err.reason
    };
    CliOutcome::Error { code, message }
}

fn map_surface_error(err: crate::api::SurfaceError, secrets: &[String]) -> CliOutcome {
    let message = scrub_text(&err.message, secrets);
    if is_approval_reason(&err.reason) {
        let mut details = err.details;
        if let Some(ref mut d) = details {
            crate::control::redact_value(d, secrets);
        }
        let handoff_id = details.as_ref().and_then(|d| {
            d.get("handoffId")
                .or_else(|| d.get("handoff_id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        return CliOutcome::NeedsApproval {
            handoff_id,
            message,
            details,
        };
    }
    let code = if err.reason.is_empty() {
        serde_json::to_value(err.code)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "invalid_request".to_owned())
    } else {
        err.reason
    };
    CliOutcome::Error { code, message }
}

fn is_approval_reason(reason: &str) -> bool {
    matches!(
        reason,
        "approval_required" | "needs_human" | "needs_approval"
    )
}

/// Discovers and verifies the running local `goat2-host` for `data_dir`, returning
/// `(port, bearer_token)` after checking `host.json` permissions and `/health` identity.
pub(crate) async fn discover_verified_host(data_dir: &Path) -> Result<(u16, String), CliOutcome> {
    let host_json_path = data_dir.join("host.json");
    validate_credential_file(&host_json_path)?;

    let record = crate::server::read_host_json(&host_json_path)
        .ok_or_else(|| CliOutcome::error("host_not_running", "host.json could not be parsed"))?;
    if record.instance.is_empty() {
        return Err(CliOutcome::error(
            "host_not_running",
            "host.json is from an older goat2-host (missing instance)",
        ));
    }

    let wanted = std::fs::canonicalize(data_dir)
        .map_err(|_| CliOutcome::error("host_not_running", "data directory does not exist"))?;
    let same_dir =
        |dir: &str| !dir.is_empty() && std::fs::canonicalize(dir).is_ok_and(|d| d == wanted);
    if !same_dir(&record.data_dir) {
        return Err(CliOutcome::error(
            "host_not_running",
            "host.json names a different data directory",
        ));
    }

    let port = record.port;
    let health = tokio::task::spawn_blocking(move || crate::server::get_health(port))
        .await
        .map_err(|_| CliOutcome::error("host_not_running", "health check task failed"))?
        .ok_or_else(|| {
            CliOutcome::error("host_not_running", "goat2-host is not answering on /health")
        })?;

    let same_host = health["instance"].as_str() == Some(record.instance.as_str())
        && health["pid"].as_u64() == Some(u64::from(record.pid))
        && health["dataDir"].as_str().is_some_and(same_dir);
    if !same_host {
        return Err(CliOutcome::error(
            "host_mismatch",
            "another server is answering on the host port",
        ));
    }

    let token = record.token.filter(|t| !t.is_empty()).ok_or_else(|| {
        CliOutcome::error(
            "missing_host_credential",
            "host.json does not contain a host credential",
        )
    })?;
    Ok((port, token))
}

/// Verified WebSocket client connected to a single local `goat2-host`.
pub struct HostClient {
    ws: WsStream,
    secrets: Vec<String>,
    seq: u64,
}

impl HostClient {
    /// Discovers, verifies, and connects to the running `goat2-host` for `data_dir`.
    pub async fn connect(data_dir: &Path) -> Result<Self, CliOutcome> {
        let (port, token) = discover_verified_host(data_dir).await?;
        let secrets = vec![token.clone()];

        let ws_url = format!("ws://127.0.0.1:{port}/ws");
        let mut request = ws_url.into_client_request().map_err(|err| {
            CliOutcome::error(
                "connection_failed",
                scrub_text(&format!("invalid websocket request: {err}"), &secrets),
            )
        })?;
        let auth_header = format!("Bearer {token}").parse().map_err(|_| {
            CliOutcome::error(
                "missing_host_credential",
                "host credential cannot be encoded as an authorization header",
            )
        })?;
        request.headers_mut().insert("Authorization", auth_header);

        let (ws, _) =
            tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(request))
                .await
                .map_err(|_| {
                    CliOutcome::error("connection_timeout", "timed out connecting to goat2-host")
                })?
                .map_err(|err| {
                    CliOutcome::error(
                        "connection_failed",
                        scrub_text(&format!("failed to connect to goat2-host: {err}"), &secrets),
                    )
                })?;

        Ok(Self {
            ws,
            secrets,
            seq: 0,
        })
    }

    pub(crate) fn next_id(&mut self, prefix: &str) -> String {
        self.seq += 1;
        format!(
            "cli-{prefix}-{}-{}",
            self.seq,
            uuid::Uuid::new_v4().simple()
        )
    }

    pub(crate) fn secrets(&self) -> &[String] {
        &self.secrets
    }

    async fn send_frame(&mut self, frame: &ClientFrame) -> Result<(), CliOutcome> {
        let text = serde_json::to_string(frame).map_err(|err| {
            CliOutcome::error(
                "protocol_error",
                scrub_text(
                    &format!("failed to encode client frame: {err}"),
                    &self.secrets,
                ),
            )
        })?;
        self.ws.send(Message::text(text)).await.map_err(|err| {
            CliOutcome::error(
                "connection_error",
                scrub_text(&format!("failed to send frame: {err}"), &self.secrets),
            )
        })
    }

    async fn next_host_frame(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<HostFrame, CliOutcome> {
        loop {
            let next = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .map_err(|_| {
                    CliOutcome::error("timeout", "timed out waiting for response from goat2-host")
                })?;

            let Some(item) = next else {
                return Err(CliOutcome::error(
                    "connection_closed",
                    "connection to goat2-host closed unexpectedly",
                ));
            };

            let msg = item.map_err(|err| {
                CliOutcome::error(
                    "connection_error",
                    scrub_text(&format!("websocket error: {err}"), &self.secrets),
                )
            })?;

            match msg {
                Message::Text(text) => match serde_json::from_str::<HostFrame>(&text) {
                    Ok(HostFrame::Ping { at }) => {
                        self.send_frame(&ClientFrame::Pong { at }).await?;
                    }
                    Ok(frame) => return Ok(frame),
                    Err(_) => {
                        // Ignore additive unknown frame types from newer hosts.
                    }
                },
                Message::Ping(payload) => {
                    let _ = self.ws.send(Message::Pong(payload)).await;
                }
                Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {}
                Message::Close(_) => {
                    return Err(CliOutcome::error(
                        "connection_closed",
                        "connection to goat2-host closed unexpectedly",
                    ));
                }
            }
        }
    }

    /// Subscribes to settings, reads the initial snapshot, and unsubscribes.
    pub async fn get_settings(&mut self) -> Result<HostSettings, CliOutcome> {
        let sub_id = self.next_id("settings");
        self.send_frame(&ClientFrame::SubscribeSettings {
            sub_id: sub_id.clone(),
            machine: None,
        })
        .await?;

        let deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match self.next_host_frame(deadline).await? {
                HostFrame::Settings {
                    sub_id: sid,
                    settings,
                    ..
                } if sid == sub_id => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Ok(settings);
                }
                HostFrame::Error {
                    sub_id: Some(sid),
                    code,
                    message,
                    ..
                } if sid == sub_id => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                _ => {}
            }
        }
    }

    /// Subscribes to providers, reads the initial snapshot, and unsubscribes.
    pub async fn get_providers(&mut self) -> Result<Vec<ServerProviderEntry>, CliOutcome> {
        let sub_id = self.next_id("providers");
        self.send_frame(&ClientFrame::SubscribeProviders {
            sub_id: sub_id.clone(),
            machine: None,
        })
        .await?;

        let deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match self.next_host_frame(deadline).await? {
                HostFrame::Providers {
                    sub_id: sid,
                    providers,
                    ..
                } if sid == sub_id => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Ok(providers);
                }
                HostFrame::Error {
                    sub_id: Some(sid),
                    code,
                    message,
                    ..
                } if sid == sub_id => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                _ => {}
            }
        }
    }

    /// Subscribes to the live fleet snapshot, reads the initial snapshot, and unsubscribes.
    pub async fn get_fleet(&mut self) -> Result<FleetSnapshot, CliOutcome> {
        let sub_id = self.next_id("fleet");
        self.send_frame(&ClientFrame::SubscribeFleet {
            sub_id: sub_id.clone(),
        })
        .await?;

        let deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match self.next_host_frame(deadline).await? {
                HostFrame::Fleet {
                    sub_id: sid,
                    snapshot,
                } if sid == sub_id => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Ok(snapshot);
                }
                HostFrame::Error {
                    sub_id: Some(sid),
                    code,
                    message,
                    ..
                } if sid == sub_id => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                _ => {}
            }
        }
    }

    /// Subscribes to cards, collects bot profiles until `cards_caught_up`, and unsubscribes.
    pub(crate) async fn get_bots(&mut self) -> Result<Vec<BotProfile>, CliOutcome> {
        let sub_id = self.next_id("bots");
        self.send_frame(&ClientFrame::SubscribeCards {
            sub_id: sub_id.clone(),
            after: None,
            include_remote: None,
            options: None,
        })
        .await?;

        let mut bots: BTreeMap<String, BotProfile> = BTreeMap::new();
        let deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match self.next_host_frame(deadline).await? {
                HostFrame::BotChanged { sub_id: sid, bot } if sid == sub_id => {
                    bots.insert(bot.bot_id.as_str().to_owned(), *bot);
                }
                HostFrame::BotRemoved {
                    sub_id: sid,
                    bot_id,
                } if sid == sub_id => {
                    bots.remove(bot_id.as_str());
                }
                HostFrame::CardsCaughtUp { sub_id: sid, .. } if sid == sub_id => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Ok(bots.into_values().collect());
                }
                HostFrame::Error {
                    sub_id: Some(sid),
                    code,
                    message,
                    ..
                } if sid == sub_id => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                _ => {}
            }
        }
    }

    /// Subscribes to paired phones, reads the initial snapshot, and unsubscribes.
    pub(crate) async fn get_phones(&mut self) -> Result<Vec<PhoneRow>, CliOutcome> {
        let sub_id = self.next_id("phones");
        self.send_frame(&ClientFrame::SubscribePhones {
            sub_id: sub_id.clone(),
        })
        .await?;

        let deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match self.next_host_frame(deadline).await? {
                HostFrame::Phones {
                    sub_id: sid,
                    phones,
                } if sid == sub_id => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Ok(phones);
                }
                HostFrame::Error {
                    sub_id: Some(sid),
                    code,
                    message,
                    ..
                } if sid == sub_id => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                _ => {}
            }
        }
    }

    /// Subscribes to host status, reads the initial snapshot, and unsubscribes.
    pub(crate) async fn get_host_status(&mut self) -> Result<Value, CliOutcome> {
        let sub_id = self.next_id("host-status");
        self.send_frame(&ClientFrame::SubscribeHostStatus {
            sub_id: sub_id.clone(),
        })
        .await?;

        let deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match self.next_host_frame(deadline).await? {
                HostFrame::HostStatus {
                    sub_id: sid,
                    pressure,
                    disk,
                    admission,
                    phones,
                    keep_awake_while_agents_work,
                    computer_use_apps,
                    ..
                } if sid == sub_id => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Ok(json!({
                        "pressure": pressure,
                        "disk": disk,
                        "admission": admission,
                        "phones": phones,
                        "keepAwakeWhileAgentsWork": keep_awake_while_agents_work,
                        "computerUseApps": computer_use_apps,
                    }));
                }
                HostFrame::Error {
                    sub_id: Some(sid),
                    code,
                    message,
                    ..
                } if sid == sub_id => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                _ => {}
            }
        }
    }

    /// Subscribes to attention events, drains any currently buffered events, and unsubscribes.
    ///
    /// Note: `subscribe_attention` is an event-only stream that emits no initial frame when zero
    /// events exist, so we wait briefly for an initial page and then drain until idle.
    pub(crate) async fn get_attention(&mut self) -> Result<Vec<ChannelAttentionEvent>, CliOutcome> {
        const INITIAL_WAIT: Duration = Duration::from_millis(400);
        const PAGE_DRAIN: Duration = Duration::from_millis(150);

        let sub_id = self.next_id("attention");
        self.send_frame(&ClientFrame::SubscribeAttention {
            sub_id: sub_id.clone(),
            after_sequence: None,
        })
        .await?;

        let mut collected = Vec::new();
        let overall_deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
        let mut idle_deadline = tokio::time::Instant::now() + INITIAL_WAIT;

        loop {
            let step_deadline = overall_deadline.min(idle_deadline);
            match self.next_host_frame(step_deadline).await {
                Ok(HostFrame::Attention {
                    sub_id: sid,
                    events,
                    ..
                }) if sid == sub_id => {
                    collected.extend(events);
                    idle_deadline = tokio::time::Instant::now() + PAGE_DRAIN;
                }
                Ok(HostFrame::Error {
                    sub_id: Some(sid),
                    code,
                    message,
                    ..
                }) if sid == sub_id => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                Ok(_) => {}
                Err(CliOutcome::Error { ref code, .. }) if code == "timeout" => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Ok(collected);
                }
                Err(err) => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Err(err);
                }
            }
        }
    }

    /// Sends one command frame and waits for its matching `command_result` (handling `ping`).
    pub async fn send_command(
        &mut self,
        req_id: &str,
        frame: &ClientFrame,
        timeout: Duration,
    ) -> Result<Option<CommandValue>, CliOutcome> {
        self.send_frame(frame).await?;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.next_host_frame(deadline).await? {
                HostFrame::CommandResult {
                    req_id: rid,
                    ok,
                    value,
                    error,
                } if rid == req_id => {
                    if ok {
                        return Ok(value);
                    }
                    return Err(map_command_error(error, &self.secrets));
                }
                HostFrame::Error {
                    req_id: Some(rid),
                    code,
                    message,
                    ..
                } if rid == req_id => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                HostFrame::Error {
                    req_id: None,
                    sub_id: None,
                    code,
                    message,
                } => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                _ => {}
            }
        }
    }

    /// Queries the multi-window Usage Ledger snapshot via `query_usage`.
    pub async fn query_usage(&mut self, refresh: bool) -> Result<UsageLedgerSnapshot, CliOutcome> {
        let req_id = self.next_id("usage");
        let frame = ClientFrame::QueryUsage {
            req_id: req_id.clone(),
            refresh: refresh.then_some(true),
        };
        let value = self.send_command(&req_id, &frame, COMMAND_TIMEOUT).await?;
        value
            .and_then(|v| v.usage_ledger)
            .map(|b| *b)
            .ok_or_else(|| {
                CliOutcome::error(
                    "protocol_error",
                    "goat2-host returned an empty usage ledger response",
                )
            })
    }

    /// Creates a new Pen phone-pairing invite via `create_phone_invite` on the local host socket.
    pub async fn create_phone_invite(&mut self) -> Result<PhoneInvite, CliOutcome> {
        let req_id = self.next_id("phone-invite");
        let client_request_id = self.next_id("req");
        let frame = ClientFrame::CreatePhoneInvite {
            req_id: req_id.clone(),
            client_request_id,
        };
        let value = self.send_command(&req_id, &frame, COMMAND_TIMEOUT).await?;
        value.and_then(|v| v.phone_invite).ok_or_else(|| {
            CliOutcome::error(
                "protocol_error",
                "goat2-host returned an empty phone invite response",
            )
        })
    }

    /// Gracefully closes the WebSocket connection.
    pub async fn close(mut self) {
        let _ = self.ws.close(None).await;
    }
}

/// Executes one parsed CLI command against the verified host at `data_dir`.
pub async fn execute(data_dir: &Path, command: &CliCommand) -> CliOutcome {
    match command {
        CliCommand::Help | CliCommand::Version => CliOutcome::Applied(json!({})),
        CliCommand::SettingsGet { key } => execute_settings_get(data_dir, key.as_deref()).await,
        CliCommand::SettingsSet { key, value } => execute_settings_set(data_dir, key, value).await,
        CliCommand::ProviderList => execute_provider_list(data_dir).await,
        CliCommand::ProviderEnable { instance_id } => {
            execute_provider_toggle(data_dir, instance_id, true).await
        }
        CliCommand::ProviderDisable { instance_id } => {
            execute_provider_toggle(data_dir, instance_id, false).await
        }
        CliCommand::ProviderUpdate {
            instance_id,
            enabled,
            code_mode,
        } => execute_provider_update(data_dir, instance_id, *enabled, *code_mode).await,
        CliCommand::ProviderDefault { instance_id, model } => {
            execute_provider_default(data_dir, instance_id, model.as_deref()).await
        }
        CliCommand::ProviderCheck {
            instance_id,
            refresh_models,
        } => execute_provider_check(data_dir, instance_id.as_deref(), *refresh_models).await,
        CliCommand::MachinesStatus { node_id } => {
            execute_machines_status(data_dir, node_id.as_deref()).await
        }
        CliCommand::MachinesConnect {
            node_id,
            name,
            interest,
        } => execute_machines_connect(data_dir, node_id, name.as_deref(), interest.as_ref()).await,
        CliCommand::MachinesTrust {
            pen_node_id,
            device_id,
        } => execute_machines_trust(data_dir, pen_node_id, device_id).await,
        CliCommand::MachinesForget { node_id } => execute_machines_forget(data_dir, node_id).await,
        CliCommand::MachinesDecommission(cmd) => {
            super::domains::decommission_cmd::execute(data_dir, cmd).await
        }
        CliCommand::MachinesDecommissions { node_id } => {
            super::domains::decommission_cmd::execute_status(data_dir, node_id.as_deref()).await
        }
        CliCommand::ComputerUse { enabled } => execute_computer_use(data_dir, *enabled).await,
        CliCommand::ComputerUseInstallDriver => {
            super::computer_use_cmd::execute_install_driver(data_dir).await
        }
        CliCommand::Usage { window, refresh } => execute_usage(data_dir, *window, *refresh).await,
        CliCommand::ServiceInstall { .. }
        | CliCommand::ServiceUninstall { .. }
        | CliCommand::ServiceStatus { .. } => super::service_cmd::execute(data_dir, command).await,
        CliCommand::UpdateCheck { .. } | CliCommand::UpdateApply { .. } => {
            super::update_cmd::execute(data_dir, command).await
        }
        CliCommand::SlotRun(slot_args) => super::slot::execute(data_dir, slot_args).await,
        CliCommand::Connect(connect_cmd) => execute_connect(data_dir, connect_cmd).await,
        CliCommand::Mcp(cmd) => super::domains::mcp_cmd::execute(data_dir, cmd).await,
        CliCommand::Bot(cmd) => super::domains::bot_cmd::execute(data_dir, cmd).await,
        CliCommand::Secret(cmd) => super::domains::secret_cmd::execute(data_dir, cmd).await,
        CliCommand::Config(cmd) => super::domains::config_cmd::execute(data_dir, cmd).await,
        CliCommand::Schedule(cmd) => super::domains::schedule_cmd::execute(data_dir, cmd).await,
        CliCommand::Ssh(cmd) => super::domains::ssh_cmd::execute(data_dir, cmd).await,
        CliCommand::Channel(cmd) => super::domains::channel_cmd::execute(data_dir, cmd).await,
        CliCommand::Auth(_) => CliOutcome::error(
            "unsupported_dispatch",
            "auth commands must be executed via cli::domains::auth_cmd::execute_output",
        ),
        CliCommand::Repl(_) => CliOutcome::error(
            "unsupported_dispatch",
            "repl commands must be executed via cli::domains::repl_cmd::execute_output",
        ),
    }
}

async fn execute_connect(data_dir: &Path, command: &crate::connect::ConnectCommand) -> CliOutcome {
    let outcome = crate::connect::execute(data_dir, command).await;
    match (command, outcome) {
        (crate::connect::ConnectCommand::Invite { .. }, CliOutcome::Applied(invite)) => {
            CliOutcome::Applied(json!({ "invite": invite }))
        }
        (_, other) => other,
    }
}

async fn execute_settings_get(data_dir: &Path, key: Option<&str>) -> CliOutcome {
    if let Some(k) = key
        && !crate::control::settings::is_known_key(k)
    {
        return CliOutcome::error(
            "unknown_setting",
            format!(
                "unknown setting key: {}",
                crate::secrets::redact::redact_text(k)
            ),
        );
    }

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_settings().await;
    let secrets = client.secrets.clone();
    client.close().await;

    let settings = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let mut settings_val = match serde_json::to_value(&settings) {
        Ok(v) => v,
        Err(err) => {
            return CliOutcome::error(
                "protocol_error",
                scrub_text(&format!("failed to encode settings: {err}"), &secrets),
            );
        }
    };
    crate::control::redact_value(&mut settings_val, &secrets);

    if let Some(k) = key {
        let Some(val) = settings_val.get(k).cloned() else {
            return CliOutcome::error("unknown_setting", format!("unknown setting key: {k}"));
        };
        CliOutcome::Applied(json!({ "key": k, "value": val }))
    } else {
        CliOutcome::Applied(json!({ "settings": settings_val }))
    }
}

fn settings_frame_req_id(frame: &ClientFrame) -> Option<&str> {
    match frame {
        ClientFrame::UpdateSettings { req_id, .. }
        | ClientFrame::UpsertMcpServer { req_id, .. }
        | ClientFrame::RemoveMcpServer { req_id, .. } => Some(req_id.as_str()),
        _ => None,
    }
}

async fn execute_settings_set(data_dir: &Path, key: &str, raw_value: &str) -> CliOutcome {
    let raw_secret = [raw_value.to_owned()];
    let mut parsed_value = match crate::control::settings::parse_human_cli_value(key, raw_value) {
        Ok(val) => val,
        Err(err) => return map_surface_error(*err, &raw_secret),
    };

    let mut patch = Map::new();
    patch.insert(key.to_owned(), parsed_value.clone());

    if key == "mcpServers" {
        let mut client = match HostClient::connect(data_dir).await {
            Ok(c) => c,
            Err(err) => return err,
        };

        let current_settings = match client.get_settings().await {
            Ok(s) => s,
            Err(err) => {
                client.close().await;
                return err;
            }
        };

        let req_prefix = client.next_id("settings-set");
        let client_req_prefix = client.next_id("req");
        let frames = match crate::control::settings::build_human_update_frames(
            &req_prefix,
            &client_req_prefix,
            &patch,
            Some(&current_settings.mcp_servers),
        ) {
            Ok(frames) => frames,
            Err(err) => {
                let mut secrets = client.secrets.clone();
                secrets.push(raw_value.to_owned());
                client.close().await;
                return map_surface_error(*err, &secrets);
            }
        };

        let total_frames = frames.len();
        let mut applied_ops: Vec<String> = Vec::with_capacity(total_frames);
        for frame in &frames {
            let Some(req_id) = settings_frame_req_id(frame) else {
                client.close().await;
                return CliOutcome::error(
                    "protocol_error",
                    "unexpected frame type generated for settings update",
                );
            };
            let op_label = match frame {
                ClientFrame::UpsertMcpServer { name, .. } => format!("upsert:{name}"),
                ClientFrame::RemoveMcpServer { name, .. } => format!("remove:{name}"),
                _ => "update_settings".to_owned(),
            };
            if let Err(err) = client.send_command(req_id, frame, COMMAND_TIMEOUT).await {
                let secrets = client.secrets.clone();
                client.close().await;
                if applied_ops.is_empty() {
                    return err;
                }
                return match err {
                    CliOutcome::Error { code, message } => CliOutcome::Error {
                        code,
                        message: scrub_text(
                            &format!(
                                "{message} (partial apply: {}/{total_frames} completed before '{op_label}': {})",
                                applied_ops.len(),
                                applied_ops.join(", ")
                            ),
                            &secrets,
                        ),
                    },
                    other => other,
                };
            }
            applied_ops.push(op_label);
        }

        // Re-fetch host settings so output contains only redacted McpSecretSlot metadata.
        let updated_res = client.get_settings().await;
        let mut secrets = client.secrets.clone();
        secrets.push(raw_value.to_owned());
        client.close().await;

        let updated_settings = match updated_res {
            Ok(s) => s,
            Err(err) => return err,
        };

        let mut mcp_val = match serde_json::to_value(&updated_settings.mcp_servers) {
            Ok(v) => v,
            Err(err) => {
                return CliOutcome::error(
                    "protocol_error",
                    scrub_text(&format!("failed to encode mcpServers: {err}"), &secrets),
                );
            }
        };
        crate::control::redact_value(&mut mcp_val, &secrets);
        return CliOutcome::Applied(json!({
            "key": key,
            "value": mcp_val,
        }));
    }

    let req_id = format!("cli-settings-set-{}", uuid::Uuid::new_v4().simple());
    let client_request_id = format!("cli-req-{}", uuid::Uuid::new_v4().simple());
    let frame = match crate::control::settings::build_human_update_frame(
        req_id.clone(),
        client_request_id,
        &patch,
    ) {
        Ok(frame) => frame,
        Err(err) => return map_surface_error(*err, &raw_secret),
    };

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    let secrets = client.secrets.clone();
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    crate::control::redact_value(&mut parsed_value, &secrets);
    CliOutcome::Applied(json!({
        "key": key,
        "value": parsed_value,
    }))
}

fn summarize_provider(entry: &ServerProviderEntry) -> Value {
    let mut out = json!({
        "instanceId": entry.instance_id.as_str(),
        "driver": entry.driver,
        "enabled": entry.enabled,
        "displayName": entry.display_name,
        "state": entry.probe.status,
        "authStatus": entry.probe.auth.status,
        "modelCount": entry.probe.models.len(),
    });
    if let Some(code_mode) = entry.code_mode {
        out["codeMode"] = json!(code_mode);
    }
    if let Some(note) = &entry.code_mode_note {
        out["codeModeNote"] = json!(note);
    }
    out
}

async fn execute_provider_list(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_providers().await;
    let secrets = client.secrets.clone();
    client.close().await;

    let providers = match res {
        Ok(p) => p,
        Err(err) => return err,
    };

    let summaries: Vec<Value> = providers.iter().map(summarize_provider).collect();
    let mut payload = json!({ "providers": summaries });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_provider_toggle(data_dir: &Path, instance_id: &str, enabled: bool) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let providers = match client.get_providers().await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let Some(entry) = providers
        .into_iter()
        .find(|p| p.instance_id.as_str() == instance_id)
    else {
        let secrets = client.secrets.clone();
        client.close().await;
        return CliOutcome::error(
            "provider_not_found",
            scrub_text(
                &format!("provider instance not found: {instance_id}"),
                &secrets,
            ),
        );
    };

    let req_id = client.next_id("provider-set");
    let client_request_id = client.next_id("req");
    let frame = ClientFrame::SetProviderInstance {
        req_id: req_id.clone(),
        client_request_id,
        instance_id: entry.instance_id,
        driver: entry.driver,
        acp_agent_id: entry.acp_agent_id,
        enabled,
        display_name: entry.display_name,
        config: ProviderConfigPatch::default(),
        environment: Vec::new(),
        machine: None,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "instanceId": instance_id,
        "enabled": enabled,
    }))
}

async fn execute_provider_update(
    data_dir: &Path,
    instance_id: &str,
    enabled: Option<bool>,
    code_mode: Option<goat2_contracts::ProviderCodeMode>,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let providers = match client.get_providers().await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let Some(entry) = providers
        .into_iter()
        .find(|p| p.instance_id.as_str() == instance_id)
    else {
        let secrets = client.secrets.clone();
        client.close().await;
        return CliOutcome::error(
            "provider_not_found",
            scrub_text(
                &format!("provider instance not found: {instance_id}"),
                &secrets,
            ),
        );
    };

    let next_enabled = enabled.unwrap_or(entry.enabled);
    let mut config = ProviderConfigPatch::default();
    if let Some(mode) = code_mode {
        let val = match mode {
            goat2_contracts::ProviderCodeMode::Auto => "auto",
            goat2_contracts::ProviderCodeMode::Off => "off",
        };
        config.0.insert(
            crate::providers::settings::CODE_MODE.to_owned(),
            Some(val.to_owned()),
        );
    }

    let req_id = client.next_id("provider-update");
    let client_request_id = client.next_id("req");
    let frame = ClientFrame::SetProviderInstance {
        req_id: req_id.clone(),
        client_request_id,
        instance_id: entry.instance_id,
        driver: entry.driver,
        acp_agent_id: entry.acp_agent_id,
        enabled: next_enabled,
        display_name: entry.display_name,
        config,
        environment: Vec::new(),
        machine: None,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    let effective_code_mode = code_mode
        .or(entry.code_mode)
        .unwrap_or(goat2_contracts::ProviderCodeMode::Auto);
    CliOutcome::Applied(json!({
        "instanceId": instance_id,
        "enabled": next_enabled,
        "codeMode": effective_code_mode,
    }))
}

async fn execute_provider_default(
    data_dir: &Path,
    instance_id: &str,
    explicit_model: Option<&str>,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let providers = match client.get_providers().await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let Some(entry) = providers
        .into_iter()
        .find(|p| p.instance_id.as_str() == instance_id)
    else {
        let secrets = client.secrets.clone();
        client.close().await;
        return CliOutcome::error(
            "provider_not_found",
            scrub_text(
                &format!("provider instance not found: {instance_id}"),
                &secrets,
            ),
        );
    };

    let enable_req_id = client.next_id("provider-enable");
    let enable_frame = ClientFrame::SetProviderInstance {
        req_id: enable_req_id.clone(),
        client_request_id: client.next_id("req"),
        instance_id: entry.instance_id.clone(),
        driver: entry.driver,
        acp_agent_id: entry.acp_agent_id,
        enabled: true,
        display_name: entry.display_name,
        config: ProviderConfigPatch::default(),
        environment: Vec::new(),
        machine: None,
    };

    if let Err(err) = client
        .send_command(&enable_req_id, &enable_frame, COMMAND_TIMEOUT)
        .await
    {
        client.close().await;
        return err;
    }

    let resolved_model = match explicit_model {
        Some(m) => m.to_owned(),
        None => {
            let pick = |models: &[goat2_contracts::ServerProviderModel]| {
                models
                    .iter()
                    .find(|m| m.is_default == Some(true) && m.is_legacy != Some(true))
                    .or_else(|| models.iter().find(|m| m.is_legacy != Some(true)))
                    .or_else(|| models.first())
                    .map(|m| m.slug.clone())
            };
            let mut candidate = pick(&entry.probe.models);
            if candidate.is_none() {
                let refresh_req_id = client.next_id("provider-refresh");
                let refresh_frame = ClientFrame::RefreshProviders {
                    cwd: None,
                    req_id: refresh_req_id.clone(),
                    client_request_id: client.next_id("req"),
                    instance_id: Some(entry.instance_id.clone()),
                    refresh_models: Some(false),
                    machine: None,
                };
                if let Err(err) = client
                    .send_command(&refresh_req_id, &refresh_frame, REFRESH_PROVIDERS_TIMEOUT)
                    .await
                {
                    client.close().await;
                    return err;
                }
                match client.get_providers().await {
                    Ok(refreshed) => {
                        if let Some(updated) = refreshed
                            .into_iter()
                            .find(|p| p.instance_id.as_str() == instance_id)
                        {
                            candidate = pick(&updated.probe.models);
                        }
                    }
                    Err(err) => {
                        client.close().await;
                        return err;
                    }
                }
            }
            match candidate {
                Some(slug) => slug,
                None => {
                    client.close().await;
                    return CliOutcome::error(
                        "model_required",
                        format!(
                            "provider '{instance_id}' reports no models; specify a model explicitly"
                        ),
                    );
                }
            }
        }
    };

    let settings_req_id = client.next_id("settings-default-model");
    let settings_frame = update_settings_frame(
        settings_req_id.clone(),
        client.next_id("req"),
        None,
        Some(ModelSelection {
            instance_id: entry.instance_id,
            model: resolved_model.clone(),
            options: None,
        }),
    );

    let res = client
        .send_command(&settings_req_id, &settings_frame, COMMAND_TIMEOUT)
        .await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "instanceId": instance_id,
        "model": resolved_model,
        "enabled": true,
    }))
}

async fn execute_provider_check(
    data_dir: &Path,
    instance_id: Option<&str>,
    refresh_models: bool,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let req_id = client.next_id("provider-check");
    let frame = ClientFrame::RefreshProviders {
        cwd: None,
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        instance_id: instance_id.map(ProviderInstanceId::from),
        refresh_models: refresh_models.then_some(true),
        machine: None,
    };

    if let Err(err) = client
        .send_command(&req_id, &frame, REFRESH_PROVIDERS_TIMEOUT)
        .await
    {
        client.close().await;
        return err;
    }

    let providers = match client.get_providers().await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };
    let secrets = client.secrets.clone();
    client.close().await;

    let filtered: Vec<Value> = providers
        .iter()
        .filter(|p| instance_id.is_none_or(|id| p.instance_id.as_str() == id))
        .map(summarize_provider)
        .collect();

    if let Some(id) = instance_id
        && filtered.is_empty()
    {
        return CliOutcome::error(
            "provider_not_found",
            format!("provider instance not found: {id}"),
        );
    }

    let mut payload = json!({ "providers": filtered });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_machines_status(data_dir: &Path, node_id: Option<&str>) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_fleet().await;
    let secrets = client.secrets.clone();
    client.close().await;

    let snapshot = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let (machines, alerts) = if let Some(target) = node_id {
        let matched_machines: Vec<_> = snapshot
            .machines
            .into_iter()
            .filter(|m| m.status.machine.node_id == target)
            .collect();
        if matched_machines.is_empty() {
            return CliOutcome::error(
                "machine_not_found",
                scrub_text(&format!("machine not found: {target}"), &secrets),
            );
        }
        let matched_alerts: Vec<_> = snapshot
            .alerts
            .into_iter()
            .filter(|a| {
                a.machine.node_id == target
                    || a.holder.as_ref().is_some_and(|h| h.node_id == target)
            })
            .collect();
        (matched_machines, matched_alerts)
    } else {
        (snapshot.machines, snapshot.alerts)
    };

    let mut payload = json!({
        "machines": machines,
        "alerts": alerts,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_machines_connect(
    data_dir: &Path,
    node_id: &str,
    explicit_name: Option<&str>,
    interest: Option<&goat2_contracts::MachineInterest>,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let display_name = match explicit_name {
        Some(name) => name.to_owned(),
        None => client
            .get_fleet()
            .await
            .ok()
            .and_then(|snap| {
                snap.machines
                    .into_iter()
                    .find(|m| m.status.machine.node_id == node_id)
                    .map(|m| m.status.machine.name)
            })
            .unwrap_or_else(|| node_id.to_owned()),
    };

    let machine = MachineRef {
        node_id: node_id.to_owned(),
        name: display_name.clone(),
    };

    let open_req_id = client.next_id("machine-open");
    let open_frame = ClientFrame::OpenMachine {
        req_id: open_req_id.clone(),
        client_request_id: client.next_id("req"),
        machine: machine.clone(),
    };

    if let Err(err) = client
        .send_command(&open_req_id, &open_frame, COMMAND_TIMEOUT)
        .await
    {
        client.close().await;
        return err;
    }

    if let Some(level) = interest {
        let interest_req_id = client.next_id("machine-interest");
        let interest_frame = ClientFrame::SetMachineInterest {
            req_id: interest_req_id.clone(),
            client_request_id: client.next_id("req"),
            machine,
            level: level.clone(),
        };
        if let Err(err) = client
            .send_command(&interest_req_id, &interest_frame, COMMAND_TIMEOUT)
            .await
        {
            client.close().await;
            return err;
        }
    }

    let secrets = client.secrets.clone();
    client.close().await;

    let mut payload = match interest {
        Some(level) => json!({
            "nodeId": node_id,
            "name": display_name,
            "interest": level.as_str(),
        }),
        None => json!({
            "nodeId": node_id,
            "name": display_name,
        }),
    };
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_machines_trust(data_dir: &Path, pen_node_id: &str, device_id: &str) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let req_id = client.next_id("machine-trust");
    let frame = ClientFrame::TrustMachine {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        pen_node_id: pen_node_id.to_owned(),
        device_id: device_id.to_owned(),
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "penNodeId": pen_node_id,
        "deviceId": device_id,
    }))
}

async fn execute_machines_forget(data_dir: &Path, node_id: &str) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let req_id = client.next_id("machine-forget");
    let frame = ClientFrame::ForgetMachine {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        node_id: node_id.to_owned(),
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "nodeId": node_id,
    }))
}

async fn execute_computer_use(data_dir: &Path, enabled: bool) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let req_id = client.next_id("computer-use");
    let frame = update_settings_frame(req_id.clone(), client.next_id("req"), Some(enabled), None);

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "computerUseEnabled": enabled,
    }))
}

async fn execute_usage(data_dir: &Path, window: UsageLedgerWindow, refresh: bool) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.query_usage(refresh).await;
    let secrets = client.secrets.clone();
    client.close().await;

    let snapshot = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let bucket = match window {
        UsageLedgerWindow::Today => snapshot.today.clone(),
        UsageLedgerWindow::Week7d => snapshot.week_7d.clone(),
        UsageLedgerWindow::Month30d => snapshot.month_30d.clone(),
        UsageLedgerWindow::Quarter90d => snapshot.quarter_90d.clone().unwrap_or_else(|| {
            crate::providers::usage_ledger::empty_wire_bucket(UsageLedgerWindow::Quarter90d)
        }),
        UsageLedgerWindow::All => snapshot.all.clone(),
    };

    let mut payload = json!({
        "generatedAt": snapshot.generated_at,
        "window": window,
        "bucket": bucket,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

fn update_settings_frame(
    req_id: String,
    client_request_id: String,
    computer_use_enabled: Option<bool>,
    text_generation_model_selection: Option<ModelSelection>,
) -> ClientFrame {
    ClientFrame::UpdateSettings {
        req_id,
        client_request_id,
        goat_bot_alerts: None,
        storage_cleanup: None,
        worktree_cleanup: None,
        snooze_presets: None,
        snooze_limited_threads: None,
        auto_resume_limited_threads: None,
        sidebar_auto_settle_on_merge: None,
        sidebar_auto_settle_keep_pull_requests: None,
        keep_awake_while_agents_work: None,
        lan_connections: None,
        direct_mode: None,
        automatic_runtime_updates: None,
        automatic_server_updates: None,
        computer_use_enabled,
        cua_strict_input_guards: None,
        enable_agent_browser_access: None,
        blocked_browser_hosts: None,
        show_agent_cursor: None,
        cursor_name_label: None,
        cursor_window_border: None,
        new_worktrees_start_from_origin: None,
        text_generation_model_selection,
        source_control_writing_style: None,
        github_account_choices: None,
        github_account_choice_patch: None,
        pull_request_watch_policy: None,
        source_control_custom_instructions: None,
        follow_change_request_templates: None,
        thread_title_instructions: None,
        disabled_global_skills: None,
        agent_tool_listing: None,
        enable_agent_theme_writes: None,
        mcp_lazy_start_servers: None,
        disabled_built_in_skills: None,
        memory_enabled: None,
        memory_sync_enabled: None,
        memory_episodic_retention: None,
        memory_dream_enabled: None,
        memory_dream_require_l1_approval: None,
        memory_semantic_enabled: None,
        automatic_git_fetch_interval: None,
        provider_order: None,
        remote_live_access: None,
        notifications: None,
        machine: None,
    }
}
