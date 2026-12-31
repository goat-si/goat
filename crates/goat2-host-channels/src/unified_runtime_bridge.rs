//! Managed bridge glue for the unified channel runtime: the bridge JWT provider and WebSocket worker,
//! inbound bridge frames, and managed connection id resolution.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{ChannelConnectionMode, ChannelPlatform, RuntimeMode};
use goat2_host_kit::push::{credentials as push_creds, sign::PushSigner, sign::node_id};
use serde_json::Value;
use tokio::sync::watch;

use crate::attachments::ChannelAttachmentRef;
use crate::bridge_client::{
    BridgeInboundFrame, BridgeInboundHandler, BridgeJwtProvider, BridgeWsExit, BridgeWsRunner,
    BridgeWsState,
};
use crate::discord::DiscordInboundEvent;
use crate::slack::SLACK_OWNER_ACCOUNT_ID;
use crate::telegram::format::parse_chat_id;
use crate::telegram::{
    TelegramCompleteDeeplinkRequest, TelegramInboundAttachmentMeta, TelegramInboundEvent,
};
use zeroize::Zeroizing;

use super::unified_discord_interactions::{DISCORD_INTERACTION_TTL_MS, PendingDiscordInteraction};

use super::{
    RuntimeDeps, SupervisedTask, UnifiedChannelInboundSink, UnifiedChannelSupervisor,
    activate_telegram_byob_worker, ensure_discord_lease, ensure_telegram_lease, id_str, jstr,
    managed_slack, now_ms, process_discord_inbound, process_managed_slack_frame,
    process_telegram_inbound, send_direct_discord_interaction_notice, short_id,
};

pub(super) struct RuntimeJwtProvider {
    sink: Arc<dyn UnifiedChannelInboundSink>,
    data_dir: PathBuf,
}
#[async_trait]
impl BridgeJwtProvider for RuntimeJwtProvider {
    async fn current_jwt(&self) -> Option<String> {
        self.sink
            .entitlement_credentials()
            .map(|(j, _)| j)
            .or_else(|| {
                push_creds::load(&self.data_dir.join("pen"), None)
                    .ok()
                    .map(|c| c.token)
            })
    }
}
#[async_trait]
impl crate::channel_tools::ManagedTools for UnifiedChannelSupervisor {
    async fn call(
        &self,
        connection: &goat2_contracts::ChannelConnectionConfig,
        operation: &str,
        args: Value,
    ) -> Result<Value, crate::bridge_client::BridgeError> {
        let sink = self.state.lock().ok().and_then(|state| state.sink.clone());
        let (jwt, node) = sink
            .as_deref()
            .and_then(|s| resolve_runtime_creds(&self.deps, s))
            .ok_or_else(|| {
                crate::bridge_client::BridgeError::InvalidRequest(
                    "Channel bridge unavailable".into(),
                )
            })?;
        self.deps
            .bridge_http
            .managed_tool(&jwt, &node, connection, operation, args)
            .await
    }
}

pub(super) fn resolve_runtime_creds(
    deps: &RuntimeDeps,
    sink: &dyn UnifiedChannelInboundSink,
) -> Option<(String, String)> {
    if let Some(pair) = sink.entitlement_credentials() {
        return Some(pair);
    }
    let creds = push_creds::load(&deps.data_dir.join("pen"), None).ok()?;
    Some((creds.token, node_id(&creds.signer.public_key())))
}
pub(super) struct RuntimeBridgeHandler {
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
}
#[async_trait]
impl BridgeInboundHandler for RuntimeBridgeHandler {
    async fn handle_frame(&self, frame: BridgeInboundFrame) -> Result<(), String> {
        handle_bridge_frame(&self.deps, &self.sink, frame).await
    }
}
pub(super) fn sync_managed_slack_status(deps: &RuntimeDeps, state: BridgeWsState) {
    let connected = matches!(state, BridgeWsState::Connected);
    let Ok(connections) = deps.slack.list_connections(now_ms()) else {
        return;
    };
    for cfg in connections {
        if !cfg.enabled || cfg.has_app_token {
            continue;
        }
        let has_oauth = deps
            .slack_oauth
            .load(&cfg.connection_id)
            .ok()
            .flatten()
            .is_some();
        if has_oauth {
            deps.slack
                .set_managed_transport_status(&cfg.connection_id, connected);
        }
    }
}

pub(super) fn spawn_bridge_ws_worker(
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    node_id: String,
) -> SupervisedTask {
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let jwt: Arc<dyn BridgeJwtProvider> = Arc::new(RuntimeJwtProvider {
        sink: sink.clone(),
        data_dir: deps.data_dir.clone(),
    });
    let handler: Arc<dyn BridgeInboundHandler> = Arc::new(RuntimeBridgeHandler {
        deps: deps.clone(),
        sink,
    });
    let (runner, mut state_rx) =
        BridgeWsRunner::new(deps.bridge_http.config().clone(), node_id, jwt, handler);
    let deps_state = deps.clone();
    let mut shutdown_state = shutdown_tx.subscribe();
    let h_state = tokio::spawn(async move {
        let initial = *state_rx.borrow_and_update();
        sync_managed_slack_status(&deps_state, initial);
        loop {
            tokio::select! {
                changed = state_rx.changed() => {
                    if changed.is_err() {
                        sync_managed_slack_status(&deps_state, BridgeWsState::Disconnected);
                        break;
                    }
                    let next = *state_rx.borrow_and_update();
                    sync_managed_slack_status(&deps_state, next);
                }
                _ = shutdown_state.changed() => {
                    if *shutdown_state.borrow() {
                        break;
                    }
                }
            }
        }
    });
    let h_ws = tokio::spawn(async move {
        if runner.run(shutdown_rx).await == BridgeWsExit::Revoked {
            tracing::warn!("channels bridge ws exited: revoked");
        }
    });
    SupervisedTask {
        shutdown_tx,
        handles: vec![h_ws, h_state],
    }
}

pub(super) fn extract_discord_frame_attachments(v: &Value) -> Vec<ChannelAttachmentRef> {
    let mut out = Vec::new();
    let push_obj = |out: &mut Vec<ChannelAttachmentRef>, item: &Value| {
        let Some(url) = jstr(item, "directUrl")
            .or_else(|| jstr(item, "url"))
            .or_else(|| jstr(item, "downloadUrl"))
        else {
            return;
        };
        let external_id = jstr(item, "id").unwrap_or_else(|| format!("att-{}", out.len()));
        out.push(ChannelAttachmentRef {
            channel_kind: "discord".into(),
            external_id,
            download_url: url,
            filename: jstr(item, "fileName").or_else(|| jstr(item, "filename")),
            declared_mime_type: jstr(item, "mimeType").or_else(|| jstr(item, "content_type")),
            declared_size_bytes: item
                .get("sizeBytes")
                .or_else(|| item.get("size"))
                .and_then(Value::as_u64),
        });
    };
    if let Some(arr) = v.get("attachments").and_then(Value::as_array) {
        for item in arr {
            push_obj(&mut out, item);
        }
    }
    if out.is_empty()
        && let Some(map) = v
            .get("data")
            .and_then(|d| d.get("resolved"))
            .and_then(|r| r.get("attachments"))
            .and_then(Value::as_object)
    {
        for item in map.values() {
            push_obj(&mut out, item);
        }
    }
    out
}

pub(super) async fn handle_bridge_frame(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    frame: BridgeInboundFrame,
) -> Result<(), String> {
    match frame {
        BridgeInboundFrame::TelegramDeeplinkBound {
            connection_id,
            chat_id,
            bot_id,
            raw,
        } => {
            let Some(key) = jstr(&raw, "hostState")
                .or_else(|| jstr(&raw, "state"))
                .or_else(|| jstr(&raw, "nonce"))
            else {
                return Ok(());
            };
            let Ok(pending) = deps
                .pending_oauth
                .peek_by_state_or_nonce(&key, ChannelPlatform::Telegram)
            else {
                return Ok(());
            };
            let cid = if !pending.connection_id.is_empty() {
                pending.connection_id.clone()
            } else if !connection_id.is_empty() && connection_id != "telegram-managed" {
                connection_id
            } else {
                format!("telegram-{chat_id}")
            };
            let tg_user = id_str(&raw, "telegramUserId")
                .or_else(|| id_str(&raw, "senderId"))
                .or_else(|| id_str(&raw, "userId"));
            let numeric_bot_id = bot_id
                .or_else(|| id_str(&raw, "botId"))
                .filter(|id| id.trim().parse::<i64>().is_ok_and(|n| n > 0));
            deps.telegram
                .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
                    connection_id: Some(cid),
                    chat_id,
                    chat_title: jstr(&raw, "chatTitle"),
                    bot_id: numeric_bot_id,
                    bot_username: jstr(&raw, "botUsername"),
                    target_bot_id: pending.target_bot_id,
                    linked_external_user_id: tg_user.clone(),
                    linked_goat_account_id: tg_user.map(|_| SLACK_OWNER_ACCOUNT_ID.to_owned()),
                    now_ms: now_ms(),
                })
                .map_err(|e| e.to_string())?;
            deps.pending_oauth
                .remove_by_state(&pending.state)
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        BridgeInboundFrame::DiscordInteraction(v) => {
            if [
                "/authorIsBot",
                "/senderIsBot",
                "/userIsBot",
                "/isBot",
                "/author_is_bot",
                "/author/bot",
                "/user/bot",
                "/member/user/bot",
            ]
            .iter()
            .any(|key| v.pointer(key).is_some_and(|bot| bot != false))
                || v.get("webhookId").is_some()
                || v.get("webhook_id").is_some()
            {
                return Ok(());
            }
            let raw_scope = jstr(&v, "externalScopeId");
            let explicit_dm = v.get("isDirectMessage").and_then(Value::as_bool);
            let is_dm = explicit_dm.unwrap_or_else(|| {
                raw_scope.as_deref().is_some_and(|s| s.starts_with("user:"))
                    || (jstr(&v, "guildId").is_none() && raw_scope.is_none())
            });
            let guild_id = if is_dm {
                None
            } else {
                jstr(&v, "guildId")
                    .or_else(|| raw_scope.clone().filter(|s| !s.starts_with("user:")))
            };
            let sender_id = id_str(&v, "senderId")
                .or_else(|| id_str(&v, "userId"))
                .unwrap_or_default();
            let text = jstr(&v, "text").unwrap_or_default();
            let is_link = crate::discord::extract_discord_link_code(&text).is_some()
                || text
                    .split_whitespace()
                    .next()
                    .is_some_and(|c| c.eq_ignore_ascii_case("/link"));
            let scope_for_reply = raw_scope
                .clone()
                .or_else(|| guild_id.clone())
                .unwrap_or_else(|| format!("user:{sender_id}"));
            let pending_inter = jstr(&v, "interactionToken").map(|tok| PendingDiscordInteraction {
                application_id: jstr(&v, "applicationId").unwrap_or_default(),
                interaction_token: Zeroizing::new(tok),
                external_scope_id: scope_for_reply,
                is_direct_message: is_dm,
                ephemeral: is_link,
                original: Arc::default(),
                expires_at_ms: now_ms().saturating_add(DISCORD_INTERACTION_TTL_MS),
            });
            // For a press, the reply to write in is the message with the button: a notice would replace it.
            let notice_reply = pending_inter
                .as_ref()
                .filter(|_| !crate::telegram::is_stop_callback_data(&text));
            let Some((cid, enabled)) = resolve_managed_discord_cid(
                deps,
                jstr(&v, "connectionId"),
                guild_id.as_deref(),
                is_dm,
                &sender_id,
                &text,
            ) else {
                if let Some(pi) = notice_reply {
                    send_direct_discord_interaction_notice(
                        deps,
                        sink,
                        pi,
                        true,
                        "GOAT could not find a connected Discord integration on this host. Reconnect Discord in GOAT Settings > Channels.",
                    )
                    .await;
                }
                return Ok(());
            };
            if !enabled {
                if let Some(pi) = notice_reply {
                    send_direct_discord_interaction_notice(
                        deps,
                        sink,
                        pi,
                        true,
                        "This Discord connection is currently disabled in GOAT Settings > Channels > Discord.",
                    )
                    .await;
                }
                return Ok(());
            }
            let Some(lease_seq) = ensure_discord_lease(deps, &cid) else {
                return Err("failed to acquire discord lease".into());
            };
            let attachments = extract_discord_frame_attachments(&v);
            let has_attachments = !attachments.is_empty();
            let channel_id = jstr(&v, "channelId")
                .or_else(|| guild_id.clone())
                .unwrap_or_default();
            let ev = DiscordInboundEvent {
                connection_id: cid,
                holder_machine_id: deps.holder_id.clone(),
                lease_seq,
                message_id: jstr(&v, "messageId"),
                interaction_id: jstr(&v, "interactionId").or_else(|| jstr(&v, "dedupKey")),
                is_direct_message: is_dm,
                channel_id,
                channel_name: jstr(&v, "channelName").or_else(|| jstr(&v, "channel_name")),
                guild_id,
                guild_name: jstr(&v, "guildName").or_else(|| jstr(&v, "guild_name")),
                discord_thread_id: jstr(&v, "threadId"),
                user_id: sender_id,
                username: jstr(&v, "senderName").or_else(|| jstr(&v, "username")),
                author_is_bot: false,
                text,
                has_attachments,
                requested_runtime_mode: None,
            };
            process_discord_inbound(
                deps,
                sink,
                lease_seq,
                ev,
                attachments,
                pending_inter,
                super::runtime_discord::DiscordOrigin::Managed,
            )
            .await
        }
        BridgeInboundFrame::TelegramUpdate(v) => {
            let chat_id = id_str(&v, "externalScopeId")
                .or_else(|| id_str(&v, "chatId"))
                .or_else(|| id_str(&v, "channelId"))
                .unwrap_or_default();
            if parse_chat_id(&chat_id).is_err()
                || ["chatId", "channelId"].iter().any(|field| {
                    v.get(field).is_some() && id_str(&v, field).as_ref() != Some(&chat_id)
                })
            {
                return Ok(());
            }
            if v.get("kind").and_then(Value::as_str) == Some("managed_bot_created") {
                let Some(parent_cid) =
                    resolve_managed_telegram_cid(deps, jstr(&v, "connectionId"), &chat_id)
                else {
                    return Ok(());
                };
                let parent_enabled = deps
                    .telegram
                    .get_connection(&parent_cid)
                    .ok()
                    .flatten()
                    .is_some_and(|(cfg, _)| {
                        cfg.enabled
                            && cfg.mode == ChannelConnectionMode::OAuthManaged
                            && cfg.external_scope_id.as_deref() == Some(&chat_id)
                    });
                let Some(owner_uid) = id_str(&v, "senderId").or_else(|| id_str(&v, "userId"))
                else {
                    return Ok(());
                };
                let Some(link) = (if parent_enabled {
                    deps.telegram
                        .store()
                        .lookup_linked_user(&parent_cid, &owner_uid)
                        .ok()
                        .flatten()
                        .filter(|l| l.runtime_mode_ceiling == RuntimeMode::FullAccess)
                } else {
                    None
                }) else {
                    return Ok(());
                };
                if let Some(managed_bot_id) = id_str(&v, "managedBotId")
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|id| *id > 0)
                {
                    let new_cid = format!("telegram-managed-bot-{managed_bot_id}");
                    if deps
                        .telegram
                        .get_connection(&new_cid)
                        .ok()
                        .flatten()
                        .is_some()
                    {
                        return Ok(());
                    }
                    if let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref())
                        && let Ok(resp) = deps
                            .bridge_http
                            .send_managed_outbound(
                                &jwt,
                                &nid,
                                ChannelPlatform::Telegram,
                                serde_json::json!({
                                    "chatId": chat_id,
                                    "method": "getManagedBotToken",
                                    "payload": { "user_id": managed_bot_id },
                                }),
                            )
                            .await
                        && let Some(bot_token) = jstr(&resp, "botToken")
                        && let Ok(cfg) = deps
                            .telegram
                            .configure_byob(crate::telegram::TelegramConfigureByobRequest {
                                connection_id: Some(new_cid),
                                enabled: true,
                                auth_mode: None,
                                unlinked_runtime_mode_ceiling: None,
                                channel_scope: None,
                                allowed_scope_ids: None,
                                bot_bindings: None,
                                credentials: Some(goat2_contracts::ChannelCredentialsInput {
                                    app_token: None,
                                    bot_token: Some(goat2_contracts::SecretPlaintext::new(
                                        bot_token,
                                    )),
                                    signing_secret: None,
                                    user_token: None,
                                    public_key: None,
                                    clear_credentials: false,
                                }),
                            })
                            .await
                    {
                        let _ = deps.telegram.auto_link_verified_user(
                            &cfg.connection_id,
                            &owner_uid,
                            &link.account_id,
                            link.runtime_mode_ceiling,
                            now_ms(),
                        );
                        activate_telegram_byob_worker(deps, sink, &cfg.connection_id);
                        let handle = cfg
                            .bot_handle
                            .as_deref()
                            .map(|h| format!("@{}", h.trim_start_matches('@')))
                            .unwrap_or_else(|| cfg.connection_id.clone());
                        let _ = deps
                            .bridge_http
                            .send_managed_outbound(
                                &jwt,
                                &nid,
                                ChannelPlatform::Telegram,
                                serde_json::json!({
                                    "chatId": chat_id,
                                    "method": "sendMessage",
                                    "payload": {
                                        "text": format!("Your dedicated GOAT bot {handle} is ready! Open it in Telegram to start chatting."),
                                    },
                                }),
                            )
                            .await;
                    }
                }
                return Ok(());
            }
            let Some(cid) = resolve_managed_telegram_cid(deps, jstr(&v, "connectionId"), &chat_id)
            else {
                return Ok(());
            };
            let Some(lease_seq) = ensure_telegram_lease(deps, &cid) else {
                return Err("failed to acquire telegram lease".into());
            };
            let update_id = v.get("updateId").and_then(Value::as_i64).or_else(|| {
                jstr(&v, "dedupKey")?
                    .strip_prefix("telegram:update:")?
                    .parse::<i64>()
                    .ok()
            });
            let message_thread_id = v
                .get("threadId")
                .and_then(|x| x.as_i64().or_else(|| x.as_str()?.parse().ok()));
            let attachments = v
                .get("attachments")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|i| {
                            Some(TelegramInboundAttachmentMeta {
                                file_id: jstr(i, "fileId")?,
                                file_name: jstr(i, "fileName"),
                                mime_type: jstr(i, "mimeType"),
                                file_size: i.get("sizeBytes").and_then(Value::as_u64),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let ev = TelegramInboundEvent {
                connection_id: cid,
                holder_machine_id: deps.holder_id.clone(),
                lease_seq,
                update_id,
                album_update_ids: Vec::new(),
                callback_query_id: jstr(&v, "callbackQueryId"),
                is_direct_message: parse_chat_id(&chat_id).is_ok_and(|id| id > 0),
                chat_id,
                chat_title: jstr(&v, "chatTitle"),
                message_thread_id,
                user_id: id_str(&v, "senderId")
                    .or_else(|| id_str(&v, "userId"))
                    .unwrap_or_default(),
                user_display_name: jstr(&v, "senderName").or_else(|| jstr(&v, "username")),
                is_bot: false,
                message_id: id_str(&v, "messageId")
                    .or_else(|| jstr(&v, "callbackQueryId"))
                    .or_else(|| jstr(&v, "dedupKey"))
                    .unwrap_or_else(short_id),
                text: jstr(&v, "text").unwrap_or_default(),
                requested_runtime_mode: None,
                attachments,
                active_bot_ids: None,
            };
            process_telegram_inbound(
                deps,
                sink,
                lease_seq,
                ev,
                crate::telegram::InboundOrigin::Managed,
            )
            .await
        }
        BridgeInboundFrame::SlackEvent(v) => process_managed_slack_frame(deps, sink, &v).await,
    }
}

pub(super) fn resolve_managed_discord_cid(
    deps: &RuntimeDeps,
    hint: Option<String>,
    gid: Option<&str>,
    is_dm: bool,
    sender_id: &str,
    text: &str,
) -> Option<(String, bool)> {
    let managed_conns: Vec<_> = deps
        .discord
        .list_connections()
        .ok()?
        .into_iter()
        .filter(|c| c.mode == ChannelConnectionMode::OAuthManaged)
        .collect();

    // 1. Multi-server DM `/link <code>`: route directly to the enabled connection owning that code.
    if is_dm
        && let Some(code) = crate::discord::extract_discord_link_code(text)
        && let Ok(Some(cid)) = deps
            .discord
            .store()
            .find_managed_connection_for_link_code(code, now_ms())
    {
        return Some((cid, true));
    }

    // 2. Enabled exact hint match (OAuthManaged only; never matches BYOB).
    if let Some(ref cid) = hint
        && let Some(c) = managed_conns
            .iter()
            .find(|c| c.enabled && c.connection_id == *cid)
    {
        return Some((c.connection_id.clone(), true));
    }

    // 3. Enabled guild match.
    if let Some(g) = gid
        && let Some(c) = managed_conns
            .iter()
            .find(|c| c.enabled && c.external_scope_id.as_deref() == Some(g))
    {
        return Some((c.connection_id.clone(), true));
    }

    // 4. Bot DM routing: prefer enabled OAuthManaged connection where sender_id is linked,
    //    then fall back to first enabled OAuthManaged connection (admit_event strictly enforces
    //    AccountNotLinked on unlinked DMs even under Workspace auth_mode).
    if is_dm {
        if !sender_id.trim().is_empty()
            && let Some(c) = managed_conns.iter().find(|c| {
                c.enabled
                    && deps
                        .discord
                        .store()
                        .lookup_user_link(&c.connection_id, sender_id)
                        .ok()
                        .flatten()
                        .is_some()
            })
        {
            return Some((c.connection_id.clone(), true));
        }
        if let Some(c) = managed_conns.iter().find(|c| c.enabled) {
            return Some((c.connection_id.clone(), true));
        }
    }

    // 5. Disabled OAuthManaged fallback so interactions receive an immediate disabled notice
    //    instead of hanging on "GOAT is thinking...".
    if let Some(ref cid) = hint
        && let Some(c) = managed_conns.iter().find(|c| c.connection_id == *cid)
    {
        return Some((c.connection_id.clone(), c.enabled));
    }
    if let Some(g) = gid
        && let Some(c) = managed_conns
            .iter()
            .find(|c| c.external_scope_id.as_deref() == Some(g))
    {
        return Some((c.connection_id.clone(), c.enabled));
    }
    None
}
pub(super) fn resolve_managed_telegram_cid(
    deps: &RuntimeDeps,
    hint: Option<String>,
    chat_id: &str,
) -> Option<String> {
    // The Worker stores the one-click placeholder. Resolve it before *any*
    // local lookup, even if a BYOB connection happens to use that name.
    let hint = hint?;
    let cid = if hint == "telegram-managed" {
        format!("telegram-{chat_id}")
    } else {
        hint
    };
    let (c, _) = deps.telegram.get_connection(&cid).ok()??;
    (c.enabled
        && c.mode == ChannelConnectionMode::OAuthManaged
        && c.external_scope_id.as_deref() == Some(chat_id))
    .then_some(cid)
}
pub(super) fn resolve_managed_slack_cid(
    deps: &RuntimeDeps,
    hint: Option<String>,
    team_id: &str,
    revoked: bool,
) -> Option<String> {
    let matches_team = |id: &str| {
        if revoked {
            // Only select here. The credential read in revoke_oauth_grant is
            // fallible and locked. Its error must reach the bridge before ACK.
            deps.slack.tool_team(id).as_deref() == Some(team_id)
        } else {
            managed_slack::workspace(deps, id).is_some_and(|(_, bundle)| bundle.team_id == team_id)
        }
    };
    if let Some(cid) = hint {
        // Older bridges stored the initial authorization hint. Resolve that
        // reserved value only to the canonical, independently verified team.
        let cid = if cid == "slack-oauth" {
            format!("slack-{team_id}")
        } else {
            cid
        };
        return matches_team(&cid).then_some(cid);
    }
    let mut matches = deps
        .slack
        .list_connection_ids()
        .into_iter()
        .filter(|cid| matches_team(cid));
    let cid = matches.next()?;
    matches.next().is_none().then_some(cid)
}
