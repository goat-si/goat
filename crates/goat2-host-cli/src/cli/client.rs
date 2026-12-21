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

mod providers;
mod settings;

use providers::*;
use settings::*;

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
        let ws_url = format!("ws://127.0.0.1:{port}/ws");
        Self::connect_ws_url(&ws_url, &token).await
    }

    /// Connects to a verified WebSocket endpoint with Bearer token authentication.
    pub(crate) async fn connect_ws_url(ws_url: &str, token: &str) -> Result<Self, CliOutcome> {
        let secrets = vec![token.to_owned()];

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

    pub(crate) async fn send_close(&mut self) {
        let _ = self.ws.close(None).await;
    }

    pub(crate) async fn send_frame(&mut self, frame: &ClientFrame) -> Result<(), CliOutcome> {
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
        self.next_host_frame_opt(Some(deadline)).await
    }

    pub(crate) async fn next_host_frame_opt(
        &mut self,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<HostFrame, CliOutcome> {
        loop {
            let next = match deadline {
                Some(dl) => tokio::time::timeout_at(dl, self.ws.next())
                    .await
                    .map_err(|_| {
                        CliOutcome::error(
                            "timeout",
                            "timed out waiting for response from goat2-host",
                        )
                    })?,
                None => self.ws.next().await,
            };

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
            project_page: None,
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
        let (sub_id, phones) = self.subscribe_phones().await?;
        let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
        Ok(phones)
    }

    /// Subscribes to paired phones and pending phone-pairing events, returning `(sub_id, phones)`.
    pub(crate) async fn subscribe_phones(&mut self) -> Result<(String, Vec<PhoneRow>), CliOutcome> {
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
                    return Ok((sub_id, phones));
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

    /// Subscribes to `subscribe_phones`, drains waiting `phone_pairing` frames, and unsubscribes.
    pub(crate) async fn get_pending_phone_pairings(
        &mut self,
    ) -> Result<Vec<crate::connect::phone::PendingQrPairing>, CliOutcome> {
        const INITIAL_DRAIN: Duration = Duration::from_millis(150);
        const EVENT_DRAIN: Duration = Duration::from_millis(50);

        let (sub_id, _) = self.subscribe_phones().await?;
        let mut pending = BTreeMap::new();
        let overall_deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
        let mut idle_deadline = tokio::time::Instant::now() + INITIAL_DRAIN;

        loop {
            let step_deadline = overall_deadline.min(idle_deadline);
            match self.next_host_frame(step_deadline).await {
                Ok(HostFrame::PhonePairing {
                    sub_id: sid,
                    pairing_id,
                    invite_id,
                    code,
                    name,
                    platform,
                    expires_at,
                }) if sid == sub_id => {
                    pending.insert(
                        pairing_id.clone(),
                        crate::connect::phone::PendingQrPairing {
                            pairing_id,
                            invite_id,
                            code,
                            name,
                            platform,
                            expires_at,
                        },
                    );
                    idle_deadline = tokio::time::Instant::now() + EVENT_DRAIN;
                }
                Ok(HostFrame::PhonePairingEnded {
                    sub_id: sid,
                    pairing_id,
                    ..
                }) if sid == sub_id => {
                    pending.remove(&pairing_id);
                    idle_deadline = tokio::time::Instant::now() + EVENT_DRAIN;
                }
                Ok(HostFrame::Error {
                    sub_id: Some(sid),
                    code,
                    message,
                    ..
                }) if sid == sub_id => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                Ok(_) => {}
                Err(CliOutcome::Error { ref code, .. }) if code == "timeout" => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Ok(pending.into_values().collect());
                }
                Err(err) => {
                    let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                    return Err(err);
                }
            }
        }
    }

    /// Sends `answer_phone_pairing` for one waiting QR phone pairing.
    pub(crate) async fn answer_phone_pairing(
        &mut self,
        pairing_id: &str,
        accept: bool,
    ) -> Result<(), CliOutcome> {
        let req_id = self.next_id("answer-phone-pairing");
        let client_request_id = self.next_id("req");
        let frame = ClientFrame::AnswerPhonePairing {
            req_id: req_id.clone(),
            client_request_id,
            pairing_id: pairing_id.to_owned(),
            accept,
        };
        self.send_command(&req_id, &frame, COMMAND_TIMEOUT).await?;
        Ok(())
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
            machine: None,
            fleet: None,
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
        value
            .and_then(|v| v.phone_invite)
            .map(|invite| *invite)
            .ok_or_else(|| {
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
        CliCommand::MachinesVoters(cmd) => super::domains::voters_cmd::execute(data_dir, cmd).await,
        CliCommand::ComputerUse { enabled } => execute_computer_use(data_dir, *enabled).await,
        CliCommand::ComputerUseInstallDriver => {
            super::computer_use_cmd::execute_install_driver(data_dir).await
        }
        CliCommand::ComputerUseSnapshot {
            pid,
            window_id,
            app,
            since,
            compact,
            read_only,
        } => {
            super::computer_use_cmd::execute_snapshot(
                data_dir,
                *pid,
                *window_id,
                app.as_deref(),
                since.as_deref(),
                *compact,
                *read_only,
            )
            .await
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
        CliCommand::Doctor(cmd) => super::domains::history_cmd::execute_doctor(data_dir, cmd).await,
        CliCommand::Storage(cmd) => super::domains::storage_cmd::execute(data_dir, cmd).await,
        CliCommand::Import(cmd) => super::domains::history_cmd::execute_import(data_dir, cmd).await,
        CliCommand::Auth(_) => CliOutcome::error(
            "unsupported_dispatch",
            "auth commands must be executed via cli::domains::auth_cmd::execute_output",
        ),
        CliCommand::Repl(_) => CliOutcome::error(
            "unsupported_dispatch",
            "repl commands must be executed via cli::domains::repl_cmd::execute_output",
        ),
        CliCommand::ThreadWait(_) => CliOutcome::error(
            "unsupported_dispatch",
            "wait commands must be executed via cli::domains::wait_cmd::execute_output",
        ),
        CliCommand::Board(_) => CliOutcome::error(
            "unsupported_dispatch",
            "board commands must be executed via cli::domains::board_cmd::execute_output",
        ),
    }
}

async fn execute_connect(data_dir: &Path, command: &crate::connect::ConnectCommand) -> CliOutcome {
    let outcome = crate::connect::execute(data_dir, command).await;
    match (command, outcome) {
        (
            crate::connect::ConnectCommand::Invite { wait: false, .. },
            CliOutcome::Applied(invite),
        ) => CliOutcome::Applied(json!({ "invite": invite })),
        (_, other) => other,
    }
}
