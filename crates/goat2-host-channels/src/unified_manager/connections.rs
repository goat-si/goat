//! Connection CRUD, BYOB configuration, routing updates, lifecycle (reconnect/disconnect/remove),
//! link codes, scopes, and bridge auth resolution for `UnifiedBotChannelsManager`.

use async_trait::async_trait;
use goat2_contracts::{
    BotChannelOp, BotChannelResult, ChannelConnectionConfig, ChannelConnectionMode,
    ChannelLinkCodeView, ChannelLinkedUserView, ChannelPlatform, ChannelScopeOption,
    SlackConnectionConfig,
};
use goat2_host_kit::push::{credentials as push_creds, sign::PushSigner, sign::node_id};

use crate::bridge_client::BridgeHttpClient;
use crate::discord::{
    DiscordBridgeUnbinder, DiscordConfigureByobRequest, DiscordUpdateRoutingRequest,
};
use crate::slack::{
    SLACK_OWNER_ACCOUNT_ID, SlackConfigureRequest, SlackCredentialsUpdate, slack_to_unified_config,
    to_slack_auth_mode, to_slack_bindings, to_slack_scope,
};
use crate::slack_bridge::rfc3339;
use crate::slack_oauth::DEFAULT_SLACK_CONNECTION_ID;
use crate::telegram::{TelegramConfigureByobRequest, TelegramUpdateRoutingRequest};
use crate::util::short_id;

use super::helpers::{
    map_discord_err, map_slack_err, map_telegram_err, non_empty, sidecar_connection_op_error,
};
use super::{
    ChannelOpContext, SLACK_LINK_CODE_TTL_MS, UnifiedBotChannelsManager, UnifiedChannelError,
    now_ms,
};

impl UnifiedBotChannelsManager {
    pub(super) fn list_connections(
        &self,
        plat: Option<ChannelPlatform>,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let mut connections = Vec::new();
        if plat.is_none() || plat == Some(ChannelPlatform::Slack) {
            let rows = self
                .slack
                .list_connections(now_ms())
                .map_err(|e| map_slack_err(&self.slack, "", e))?;
            connections.extend(rows.into_iter().map(|c| self.slack_to_unified(c)));
        }
        if plat.is_none() || plat == Some(ChannelPlatform::Discord) {
            connections.extend(self.discord.list_connections().map_err(map_discord_err)?);
        }
        if plat.is_none() || plat == Some(ChannelPlatform::Telegram) {
            connections.extend(self.telegram.list_connections().map_err(map_telegram_err)?);
        }
        Ok(BotChannelResult::Connections { connections })
    }

    pub(super) fn get_connection(
        &self,
        plat: ChannelPlatform,
        cid: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let (connection, linked_users) = self.load_connection_with_links(plat, cid)?;
        Ok(BotChannelResult::Connection {
            connection,
            linked_users,
        })
    }

    pub(super) fn load_connection_with_links(
        &self,
        plat: ChannelPlatform,
        cid: &str,
    ) -> Result<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>), UnifiedChannelError> {
        let nf = || UnifiedChannelError::NotFound(cid.to_owned());
        match plat {
            ChannelPlatform::Sidecar => Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => self.slack_connection_with_links(cid),
            ChannelPlatform::Discord => self
                .discord
                .get_connection(cid)
                .map_err(map_discord_err)?
                .ok_or_else(nf),
            ChannelPlatform::Telegram => self
                .telegram
                .get_connection(cid)
                .map_err(map_telegram_err)?
                .ok_or_else(nf),
        }
    }

    pub(super) async fn configure_byob(
        &self,
        op: BotChannelOp,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let BotChannelOp::ConfigureByob {
            platform,
            connection_id,
            enabled,
            auth_mode,
            unlinked_runtime_mode_ceiling,
            channel_scope,
            allowed_scope_ids,
            bot_bindings,
            credentials,
        } = op
        else {
            return Err(UnifiedChannelError::Internal(
                "expected ConfigureByob".into(),
            ));
        };
        let cid = match platform {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let cid = non_empty(connection_id.as_deref())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        if self.slack.list_connection_ids().is_empty() {
                            DEFAULT_SLACK_CONNECTION_ID.to_owned()
                        } else {
                            format!("slack-{}", short_id())
                        }
                    });
                if let Some(b) = &ctx.slack_bridge {
                    b.stop_bridge(&cid, "settings changed").await;
                }
                let req = SlackConfigureRequest {
                    connection_id: cid.clone(),
                    enabled,
                    credentials: credentials.map(|c| SlackCredentialsUpdate {
                        app_token: c.app_token.map(|s| s.as_str().to_owned()),
                        bot_token: c.bot_token.map(|s| s.as_str().to_owned()),
                        signing_secret: c.signing_secret.map(|s| s.as_str().to_owned()),
                        user_token: c.user_token.map(|s| s.as_str().to_owned()),
                        clear_user_token: false,
                        clear_credentials: c.clear_credentials,
                    }),
                    auth_mode: auth_mode.map(to_slack_auth_mode),
                    unlinked_runtime_mode_ceiling,
                    channel_scope: channel_scope.map(to_slack_scope),
                    allowed_channel_ids: allowed_scope_ids,
                    bot_bindings: bot_bindings.map(to_slack_bindings),
                    ..SlackConfigureRequest::default()
                };
                let (slack, id) = (self.slack.clone(), cid.clone());
                tokio::task::spawn_blocking(move || slack.configure_connection(req, now_ms()))
                    .await
                    .map_err(|_| UnifiedChannelError::Internal("slack configure failed".into()))?
                    .map_err(|e| map_slack_err(&self.slack, &id, e))?;
                if enabled {
                    if let Some(b) = &ctx.slack_bridge {
                        let _ = b.start_bridge(&cid, false).await;
                    }
                } else {
                    let _ = self
                        .slack
                        .stop_connection(&cid, &self.holder(ctx), now_ms());
                }
                cid
            }
            ChannelPlatform::Discord => {
                let cid = non_empty(connection_id.as_deref())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("discord-{}", short_id()));
                let (bot_token, public_key, clear_credentials) =
                    credentials.map_or((None, None, false), |c| {
                        (
                            c.bot_token.map(|s| s.as_str().to_owned()),
                            c.public_key.map(|s| s.as_str().to_owned()),
                            c.clear_credentials,
                        )
                    });
                self.discord
                    .configure_byob(DiscordConfigureByobRequest {
                        connection_id: cid,
                        enabled,
                        bot_token,
                        public_key,
                        clear_credentials,
                        guild_id: None,
                        guild_name: None,
                        auth_mode,
                        unlinked_runtime_mode_ceiling,
                        channel_scope,
                        allowed_scope_ids,
                        bot_bindings,
                    })
                    .await
                    .map_err(map_discord_err)?
                    .connection_id
            }
            ChannelPlatform::Telegram => {
                self.telegram
                    .configure_byob(TelegramConfigureByobRequest {
                        connection_id,
                        enabled,
                        auth_mode,
                        unlinked_runtime_mode_ceiling,
                        channel_scope,
                        allowed_scope_ids,
                        bot_bindings,
                        credentials,
                    })
                    .await
                    .map_err(map_telegram_err)?
                    .connection_id
            }
        };
        if enabled {
            self.supervisor.sync_connection(platform, &cid);
        } else {
            self.supervisor.stop_connection(platform, &cid).await;
        }
        self.get_connection(platform, &cid)
    }

    pub(super) async fn update_routing(
        &self,
        op: BotChannelOp,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let BotChannelOp::UpdateRouting {
            platform,
            connection_id,
            enabled,
            auth_mode,
            unlinked_runtime_mode_ceiling,
            channel_scope,
            allowed_scope_ids,
            bot_bindings,
        } = op
        else {
            return Err(UnifiedChannelError::Internal(
                "expected UpdateRouting".into(),
            ));
        };
        match platform {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                if enabled == Some(false) {
                    self.supervisor.leave_live(platform, &connection_id).await;
                }
                let upd = self
                    .slack
                    .update_routing(
                        &connection_id,
                        enabled,
                        auth_mode.map(to_slack_auth_mode),
                        unlinked_runtime_mode_ceiling,
                        channel_scope.map(to_slack_scope),
                        allowed_scope_ids,
                        bot_bindings.map(to_slack_bindings),
                        now_ms(),
                    )
                    .map_err(|e| map_slack_err(&self.slack, &connection_id, e))?;
                if enabled == Some(false) {
                    if let Some(b) = &ctx.slack_bridge {
                        b.stop_bridge(&connection_id, "disabled").await;
                    }
                    let _ = self
                        .slack
                        .stop_connection(&connection_id, &self.holder(ctx), now_ms());
                } else if enabled == Some(true)
                    && upd.has_app_token
                    && let Some(b) = &ctx.slack_bridge
                {
                    let _ = b.start_bridge(&connection_id, false).await;
                }
            }
            ChannelPlatform::Discord => {
                self.discord
                    .update_routing(DiscordUpdateRoutingRequest {
                        connection_id: connection_id.clone(),
                        enabled,
                        auth_mode,
                        unlinked_runtime_mode_ceiling,
                        channel_scope,
                        allowed_scope_ids,
                        bot_bindings,
                    })
                    .map_err(map_discord_err)?;
            }
            ChannelPlatform::Telegram => {
                self.telegram
                    .update_routing(TelegramUpdateRoutingRequest {
                        connection_id: connection_id.clone(),
                        enabled,
                        auth_mode,
                        unlinked_runtime_mode_ceiling,
                        channel_scope,
                        allowed_scope_ids,
                        bot_bindings,
                    })
                    .map_err(map_telegram_err)?;
            }
        }
        if enabled == Some(false) {
            self.supervisor
                .stop_connection(platform, &connection_id)
                .await;
        } else if enabled == Some(true) {
            self.supervisor.sync_connection(platform, &connection_id);
        }
        self.get_connection(platform, &connection_id)
    }

    pub(super) async fn test_ping(
        &self,
        plat: ChannelPlatform,
        cid: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let (ping, connection) = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => self.ping_slack(cid).await?,
            ChannelPlatform::Discord => {
                self.discord.test_ping(cid).await.map_err(map_discord_err)?
            }
            ChannelPlatform::Telegram => self
                .telegram
                .test_ping(cid)
                .await
                .map_err(map_telegram_err)?,
        };
        Ok(BotChannelResult::Ping {
            ping,
            connection: Some(connection),
        })
    }

    pub(super) async fn reconnect(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let holder = self.holder(ctx);
        match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let cfg = self
                    .slack
                    .get_connection(cid, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?
                    .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
                if !cfg.has_app_token {
                    if self.slack_oauth.load(cid).ok().flatten().is_none_or(|g| {
                        cfg.team_id.as_ref() != Some(&g.team_id) || g.bot_token.trim().is_empty()
                    }) {
                        return Err(UnifiedChannelError::NotAvailable(
                            "Re-authorize this Slack workspace in Settings > Channels > Slack."
                                .into(),
                        ));
                    }
                    self.slack
                        .update_routing(cid, Some(true), None, None, None, None, None, now_ms())
                        .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                } else if let Some(b) = &ctx.slack_bridge {
                    b.start_bridge(cid, true)
                        .await
                        .map_err(UnifiedChannelError::NotAvailable)?;
                } else {
                    self.slack
                        .reconnect_connection(cid, &holder, now_ms())
                        .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                }
            }
            ChannelPlatform::Discord => {
                self.supervisor.stop_connection(plat, cid).await;
                self.discord
                    .reconnect(cid, &self.holder_id, now_ms())
                    .map_err(map_discord_err)?;
            }
            ChannelPlatform::Telegram => {
                self.supervisor.stop_connection(plat, cid).await;
                self.telegram
                    .reconnect(cid, &self.holder_id, now_ms())
                    .map_err(map_telegram_err)?;
            }
        }
        self.supervisor.sync_connection(plat, cid);
        self.get_connection(plat, cid)
    }

    pub(super) async fn disconnect(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let (holder, active_seq) = (self.holder(ctx), self.supervisor.active_lease(plat, cid));
        self.supervisor.stop_connection(plat, cid).await;
        match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                if let Some(b) = &ctx.slack_bridge {
                    b.stop_bridge(cid, "disconnected").await;
                }
                self.slack
                    .update_routing(cid, Some(false), None, None, None, None, None, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                let _ = self.slack.stop_connection(cid, &holder, now_ms());
            }
            ChannelPlatform::Discord => {
                self.discord
                    .disconnect(cid, &self.holder_id, active_seq, now_ms())
                    .map_err(map_discord_err)?;
            }
            ChannelPlatform::Telegram => {
                self.telegram
                    .disconnect(cid, Some(&self.holder_id), active_seq, now_ms())
                    .map_err(map_telegram_err)?;
            }
        }
        self.supervisor.sync_bridge_runner();
        self.get_connection(plat, cid)
    }

    pub(super) async fn remove_connection(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let (holder, active_seq) = (self.holder(ctx), self.supervisor.active_lease(plat, cid));
        self.supervisor.stop_connection(plat, cid).await;
        let res = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let oauth = self.slack_oauth.load(cid).ok().flatten();
                if let Some(b) = &ctx.slack_bridge {
                    b.stop_bridge(cid, "connection removed").await;
                }
                let team = self
                    .slack
                    .remove_connection(cid, &holder, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                let _ = self.slack_oauth.remove(cid);
                let scope = team.or_else(|| oauth.as_ref().map(|b| b.team_id.clone()));
                let warn = match (oauth.is_some(), scope.as_deref()) {
                    (true, Some(s)) => self.try_unbind_scope(ctx, ChannelPlatform::Slack, s).await,
                    _ => None,
                };
                Ok(BotChannelResult::Removed {
                    connection_id: cid.to_owned(),
                    remote_revoke_warning: warn,
                })
            }
            ChannelPlatform::Discord => {
                let managed = self
                    .discord
                    .get_connection(cid)
                    .map_err(map_discord_err)?
                    .is_some_and(|(c, _)| c.mode == ChannelConnectionMode::OAuthManaged);
                let unbinder = BridgeUnbindAdapter {
                    bridge_http: self.bridge_http.clone(),
                    auth: self.resolve_bridge_auth(ctx),
                    managed,
                };
                let rem = self
                    .discord
                    .remove_connection_with_unbinder(cid, Some(&unbinder))
                    .await
                    .map_err(map_discord_err)?;
                Ok(BotChannelResult::Removed {
                    connection_id: rem.connection_id,
                    remote_revoke_warning: rem.remote_revoke_warning,
                })
            }
            ChannelPlatform::Telegram => {
                let managed = self
                    .telegram
                    .get_connection(cid)
                    .map_err(map_telegram_err)?
                    .is_some_and(|(c, _)| c.mode == ChannelConnectionMode::OAuthManaged);
                let (bridge, auth) = (self.bridge_http.clone(), self.resolve_bridge_auth(ctx));
                let rem = self
                    .telegram
                    .remove_connection(
                        cid,
                        Some(&self.holder_id),
                        active_seq,
                        now_ms(),
                        |_, chat_id| {
                            let scope = chat_id.map(str::to_owned);
                            async move {
                                if !managed {
                                    return Ok(());
                                }
                                let Some(scope) = scope else {
                                    return Ok(());
                                };
                                let Some((jwt, nid)) = auth else {
                                    return Err(
                                        "host entitlement unavailable for remote unbind".into()
                                    );
                                };
                                bridge
                                    .unbind_scope(&jwt, &nid, ChannelPlatform::Telegram, &scope)
                                    .await
                                    .map_err(|e| e.to_string())
                            }
                        },
                    )
                    .await
                    .map_err(map_telegram_err)?;
                Ok(BotChannelResult::Removed {
                    connection_id: rem.connection_id,
                    remote_revoke_warning: rem.remote_revoke_warning,
                })
            }
        };
        self.supervisor.sync_bridge_runner();
        res
    }

    pub(super) fn issue_link_code(
        &self,
        plat: ChannelPlatform,
        cid: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let now = now_ms();
        let link_code = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let i = self
                    .slack
                    .issue_link_code(cid, SLACK_OWNER_ACCOUNT_ID, now, SLACK_LINK_CODE_TTL_MS)
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
                ChannelLinkCodeView {
                    code: i.code,
                    expires_at: rfc3339(i.expires_at_ms),
                    deep_link_url: None,
                }
            }
            ChannelPlatform::Discord => self
                .discord
                .issue_link_code(cid, SLACK_OWNER_ACCOUNT_ID, now)
                .map_err(map_discord_err)?,
            ChannelPlatform::Telegram => self
                .telegram
                .issue_link_code(cid, SLACK_OWNER_ACCOUNT_ID, now)
                .map_err(map_telegram_err)?,
        };
        Ok(BotChannelResult::LinkCode { link_code })
    }

    pub(super) fn unlink_user(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        uid: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                let team = self
                    .slack
                    .get_connection(cid, now_ms())
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?
                    .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?
                    .team_id
                    .unwrap_or_default();
                self.slack
                    .unlink_user(cid, &team, uid)
                    .map_err(|e| map_slack_err(&self.slack, cid, e))?;
            }
            ChannelPlatform::Discord => {
                self.discord
                    .unlink_user(cid, uid)
                    .map_err(map_discord_err)?;
            }
            ChannelPlatform::Telegram => {
                self.telegram
                    .unlink_user(cid, uid)
                    .map_err(map_telegram_err)?;
            }
        }
        self.get_connection(plat, cid)
    }

    pub(super) async fn list_scopes(
        &self,
        plat: ChannelPlatform,
        cid: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let scopes = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack => {
                if let Some(b) = &ctx.slack_bridge {
                    b.list_channels(cid).await?
                } else {
                    let cfg = self
                        .slack
                        .get_connection(cid, now_ms())
                        .map_err(|e| map_slack_err(&self.slack, cid, e))?
                        .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
                    cfg.allowed_channel_ids
                        .into_iter()
                        .map(|id| ChannelScopeOption {
                            name: id.clone(),
                            id,
                            is_private: false,
                            is_member: true,
                            kind: Some("channel".into()),
                        })
                        .collect()
                }
            }
            ChannelPlatform::Discord => self
                .discord
                .list_scopes(cid)
                .await
                .map_err(map_discord_err)?,
            ChannelPlatform::Telegram => {
                self.telegram.list_scopes(cid).map_err(map_telegram_err)?
            }
        };
        Ok(BotChannelResult::Scopes { scopes })
    }

    pub(super) fn slack_connection_with_links(
        &self,
        cid: &str,
    ) -> Result<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>), UnifiedChannelError> {
        let cfg = self
            .slack
            .get_connection(cid, now_ms())
            .map_err(|e| map_slack_err(&self.slack, cid, e))?
            .ok_or_else(|| UnifiedChannelError::NotFound(cid.to_owned()))?;
        let links = self
            .slack
            .list_linked_users(cid)
            .map_err(|e| map_slack_err(&self.slack, cid, e))?
            .into_iter()
            .map(|u| ChannelLinkedUserView {
                external_user_id: u.slack_user_id,
                external_scope_id: Some(u.team_id),
                goat_account_id: u.goat_account_id,
                linked_at: rfc3339(u.linked_at_ms),
                display_name: None,
            })
            .collect();
        Ok((self.slack_to_unified(cfg), links))
    }

    pub(crate) fn slack_to_unified(&self, cfg: SlackConnectionConfig) -> ChannelConnectionConfig {
        let oauth = self
            .slack_oauth
            .load(&cfg.connection_id)
            .ok()
            .flatten()
            .filter(|bundle| {
                !cfg.has_app_token
                    && bundle.connection_id == cfg.connection_id
                    && cfg.team_id.as_ref() == Some(&bundle.team_id)
            });
        let mut view = slack_to_unified_config(cfg, oauth.as_ref());
        if let Some(grant) = oauth.filter(|bundle| !bundle.scopes.is_empty()) {
            let mut report =
                goat2_contracts::SlackScopeReport::from_header(Some(&grant.scopes.join(",")));
            // Reauthorization can only add scopes requested by the managed app.
            report.missing_feature.retain(|scope| {
                !matches!(
                    scope.as_str(),
                    "assistant:write"
                        | "chat:write.customize"
                        | "chat:write.public"
                        | "mpim:write"
                        | "team:read"
                )
            });
            view.scope_report = Some(report);
        }
        if view.has_app_token
            && let Some(name) = self.slack.tool_team_name(&view.connection_id)
        {
            view.display_name = Some(name);
        }
        view
    }

    async fn try_unbind_scope(
        &self,
        ctx: &ChannelOpContext,
        plat: ChannelPlatform,
        scope: &str,
    ) -> Option<String> {
        let Some((jwt, nid)) = self.resolve_bridge_auth(ctx) else {
            return Some("Local connection removed, but host entitlement was unavailable to unbind remote bridge.".into());
        };
        self.bridge_http
            .unbind_scope(&jwt, &nid, plat, scope)
            .await
            .err()
            .map(|e| goat2_secret_redaction::redact_text(&e.to_string()))
    }

    pub(super) fn resolve_bridge_auth(&self, ctx: &ChannelOpContext) -> Option<(String, String)> {
        if let (Some(jwt), Some(nid)) = (
            non_empty(ctx.entitlement_jwt.as_deref()),
            non_empty(ctx.node_id.as_deref()),
        ) {
            return Some((jwt.to_owned(), nid.to_owned()));
        }
        let creds = push_creds::load(&self.data_dir.join("pen"), None).ok()?;
        Some((creds.token, node_id(&creds.signer.public_key())))
    }

    pub(super) fn require_bridge_auth(
        &self,
        ctx: &ChannelOpContext,
    ) -> Result<(String, String), UnifiedChannelError> {
        self.resolve_bridge_auth(ctx).ok_or_else(|| {
            UnifiedChannelError::NotAllowed(
                "Sign in to your GOAT account for 1-Click channel onboarding, or use BYOB mode."
                    .into(),
            )
        })
    }

    fn holder(&self, ctx: &ChannelOpContext) -> String {
        non_empty(ctx.holder_machine_id.as_deref())
            .map(str::to_owned)
            .unwrap_or_else(|| self.holder_id.clone())
    }
}

struct BridgeUnbindAdapter {
    bridge_http: BridgeHttpClient,
    auth: Option<(String, String)>,
    managed: bool,
}

#[async_trait]
impl DiscordBridgeUnbinder for BridgeUnbindAdapter {
    async fn unbind_guild(&self, _: &str, guild_id: &str) -> Result<(), String> {
        if !self.managed {
            return Ok(());
        }
        let Some((jwt, nid)) = self.auth.as_ref() else {
            return Err("host entitlement unavailable for remote unbind".into());
        };
        self.bridge_http
            .unbind_scope(jwt, nid, ChannelPlatform::Discord, guild_id)
            .await
            .map_err(|e| e.to_string())
    }
}
