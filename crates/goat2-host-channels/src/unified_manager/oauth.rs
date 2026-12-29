//! Managed OAuth / Telegram deep-link onboarding, loopback callback reconciliation, callback URL
//! normalization, and Slack installer auto-linking.

use goat2_contracts::{
    BotChannelResult, BotId, ChannelConnectionConfig, ChannelLinkedUserView, ChannelPlatform,
    RuntimeMode,
};
use goat2_host_kit::http_guard::CHANNEL_OAUTH_CALLBACK_PATH;

use crate::bridge_client::{BridgeError, PendingChannelOAuth, PendingOAuthAck, RedeemedOAuthGrant};
use crate::discord::DiscordCompleteOAuthRequest;
use crate::slack::{SLACK_OWNER_ACCOUNT_ID, SlackChannelManager, SlackManagerError};
use crate::slack_native::validate::is_slack_id;
use crate::slack_oauth::SlackOAuthTokenBundle;
use crate::telegram::TelegramCompleteDeeplinkRequest;

use super::helpers::{
    map_bridge_err, map_discord_err, map_slack_err, map_telegram_err, non_empty,
    sidecar_connection_op_error,
};
use super::{
    ChannelOpContext, LoopbackOAuthCallback, UnifiedBotChannelsManager, UnifiedChannelError, now_ms,
};

/// Legacy GOAT 1 mobile deep-link callback scheme kept accepted only for channel OAuth returns.
const LEGACY_DEEP_LINK_CALLBACK_SCHEME: &str = "goat";

impl UnifiedBotChannelsManager {
    /// Completes a browser callback on the loopback route. The transaction is found first, by the host
    /// `state` or the bridge's `state_ref` (both must name the same entry when both are sent), so an unknown
    /// transaction fails as invalid state even when the callback carries a provider error (#5554). The
    /// handoff is always redeemed with the stored raw host state, never with the reference (#5583).
    pub async fn complete_loopback_callback(
        &self,
        cb: LoopbackOAuthCallback<'_>,
        ctx: ChannelOpContext,
    ) -> Result<String, UnifiedChannelError> {
        let pending = self.find_loopback_pending(&cb)?;
        if non_empty(cb.error).is_some() {
            return Err(UnifiedChannelError::OAuthDenied);
        }
        let handoff = non_empty(cb.handoff).ok_or_else(|| {
            UnifiedChannelError::InvalidRequest("Missing OAuth handoff code".into())
        })?;
        let (cfg, _) = self.complete_pending_oauth(pending, handoff, &ctx).await?;
        Ok(format_callback_label(&cfg))
    }

    fn find_loopback_pending(
        &self,
        cb: &LoopbackOAuthCallback<'_>,
    ) -> Result<PendingChannelOAuth, UnifiedChannelError> {
        let hint = match cb
            .platform
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("slack") => Some(ChannelPlatform::Slack),
            Some("discord") => Some(ChannelPlatform::Discord),
            Some("telegram") => Some(ChannelPlatform::Telegram),
            Some(_) => {
                return Err(UnifiedChannelError::InvalidRequest(
                    "Unsupported platform".into(),
                ));
            }
            None => None,
        };
        let (state, state_ref) = (non_empty(cb.state), non_empty(cb.state_ref));
        let store = &self.pending_oauth;
        let pending = match (state, state_ref) {
            (Some(s), _) => self.peek_pending(hint, |plat| match hint {
                Some(ChannelPlatform::Telegram) => store.peek_by_state_or_nonce(s, plat),
                _ => store.peek(s, plat),
            })?,
            (None, Some(r)) => {
                self.peek_pending(hint, |plat| store.peek_by_bridge_state_ref(r, plat))?
            }
            (None, None) => {
                return Err(UnifiedChannelError::InvalidRequest(
                    "Missing OAuth state".into(),
                ));
            }
        };
        if let (Some(_), Some(r)) = (state, state_ref)
            && pending.bridge_state_ref.as_deref() != Some(r)
        {
            return Err(UnifiedChannelError::InvalidState);
        }
        Ok(pending)
    }

    /// Looks a pending entry up on the hinted platform, or on each platform in turn without a hint.
    fn peek_pending(
        &self,
        hint: Option<ChannelPlatform>,
        peek: impl Fn(ChannelPlatform) -> Result<PendingChannelOAuth, BridgeError>,
    ) -> Result<PendingChannelOAuth, UnifiedChannelError> {
        if let Some(plat) = hint {
            return peek(plat).map_err(map_bridge_err);
        }
        for plat in [
            ChannelPlatform::Slack,
            ChannelPlatform::Discord,
            ChannelPlatform::Telegram,
        ] {
            match peek(plat) {
                Ok(p) => return Ok(p),
                Err(BridgeError::OAuthPlatformMismatch) => continue,
                Err(e) => return Err(map_bridge_err(e)),
            }
        }
        Err(UnifiedChannelError::InvalidState)
    }

    pub(super) async fn start_oauth(
        &self,
        plat: ChannelPlatform,
        connection_id: Option<String>,
        target_bot_id: Option<BotId>,
        callback_origin: Option<String>,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let req_id = non_empty(connection_id.as_deref()).unwrap_or("");
        let cb = resolve_callback_target(
            plat,
            callback_origin.as_deref(),
            ctx.local_host_base_url.as_deref(),
        );
        let (jwt, nid) = self.require_bridge_auth(ctx)?;
        let pkce = matches!(plat, ChannelPlatform::Slack | ChannelPlatform::Discord);
        let p = self
            .pending_oauth
            .issue(plat, req_id, target_bot_id.clone(), &cb, pkce)
            .map_err(map_bridge_err)?;
        let hint = if !req_id.is_empty() {
            req_id
        } else {
            default_oauth_hint(plat)
        };
        let oauth_start = match plat {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack | ChannelPlatform::Discord => {
                let init = self
                    .bridge_http
                    .init_oauth(
                        &jwt,
                        &nid,
                        plat,
                        hint,
                        &p.state,
                        &cb,
                        p.code_challenge.as_deref(),
                    )
                    .await
                    .map_err(map_bridge_err)?;
                // Stored before the authorize URL leaves the host: a browser callback names the
                // transaction only by this reference, so a start that cannot store it fails here.
                let attached = match init.state_ref.as_deref() {
                    Some(state_ref) => self
                        .pending_oauth
                        .attach_bridge_state_ref(&p.state, state_ref)
                        .map_err(map_bridge_err),
                    None if cb != "manual" => Err(UnifiedChannelError::Upstream(
                        "The channels bridge did not return a transaction reference (stateJti)"
                            .into(),
                    )),
                    None => Ok(()),
                };
                if let Err(e) = attached {
                    // Best effort: when storage itself failed, the entry simply expires.
                    let _ = self.pending_oauth.remove_by_state(&p.state);
                    return Err(e);
                }
                init.start
            }
            ChannelPlatform::Telegram => {
                let mut r = self
                    .bridge_http
                    .start_telegram_deeplink(
                        &jwt,
                        &nid,
                        hint,
                        target_bot_id.as_ref().map(|b| b.as_str()),
                    )
                    .await
                    .map_err(map_bridge_err)?;
                self.pending_oauth
                    .attach_bridge_nonce(&p.state, &r.state)
                    .map_err(map_bridge_err)?;
                r.state = p.state;
                self.supervisor.sync_bridge_runner();
                r
            }
        };
        Ok(BotChannelResult::OAuthStart { oauth_start })
    }

    pub(super) async fn complete_oauth(
        &self,
        plat: ChannelPlatform,
        state: &str,
        handoff: &str,
        ctx: &ChannelOpContext,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let (Some(s), Some(h)) = (non_empty(Some(state)), non_empty(Some(handoff))) else {
            return Err(UnifiedChannelError::InvalidRequest(
                "state and handoffCode required".into(),
            ));
        };
        let pending = match plat {
            ChannelPlatform::Telegram => self.pending_oauth.peek_by_state_or_nonce(s, plat),
            _ => self.pending_oauth.peek(s, plat),
        }
        .map_err(map_bridge_err)?;
        let (connection, linked_users) = self.complete_pending_oauth(pending, h, ctx).await?;
        Ok(BotChannelResult::Connection {
            connection,
            linked_users,
        })
    }

    async fn complete_pending_oauth(
        &self,
        p: PendingChannelOAuth,
        handoff: &str,
        ctx: &ChannelOpContext,
    ) -> Result<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>), UnifiedChannelError> {
        let (jwt, nid) = self.require_bridge_auth(ctx)?;
        // If local commit already succeeded earlier and only bridge /ack or local removal failed,
        // skip /redeem (which may already be 409) and reconcile directly via idempotent /ack!
        if let Some(ack) = p.committed_ack.clone() {
            self.bridge_http
                .ack_oauth(&jwt, &nid, p.platform, &ack.handoff_code, &ack.ack_state)
                .await
                .map_err(map_bridge_err)?;
            self.pending_oauth
                .remove_by_state(&p.state)
                .map_err(map_bridge_err)?;
            let res = self.load_connection_with_links(p.platform, &ack.connection_id)?;
            self.supervisor
                .sync_connection(p.platform, &res.0.connection_id);
            return Ok(res);
        }

        let ack_state = match p.platform {
            ChannelPlatform::Sidecar => return Err(sidecar_connection_op_error()),
            ChannelPlatform::Slack | ChannelPlatform::Discord => p.state.clone(),
            ChannelPlatform::Telegram => p
                .bridge_nonce
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(UnifiedChannelError::InvalidState)?
                .to_owned(),
        };
        // Two-phase host-bound commit: bridge /redeem is idempotent for this host until /ack,
        // so plaintext Slack tokens are NEVER written to pending_oauth.json (only AES-256-GCM sealed
        // in SlackOAuthTokenStore), and any interruption before local commit replays safely.
        let grant = self
            .bridge_http
            .redeem_oauth(
                &jwt,
                &nid,
                p.platform,
                handoff,
                &ack_state,
                matches!(
                    p.platform,
                    ChannelPlatform::Slack | ChannelPlatform::Discord
                )
                .then_some(p.code_verifier.as_deref())
                .flatten(),
            )
            .await
            .map_err(map_bridge_err)?;

        let res = match (p.platform, grant) {
            (
                ChannelPlatform::Slack,
                RedeemedOAuthGrant::Slack {
                    connection_id,
                    team_id,
                    team_name,
                    bot_user_id,
                    authed_user_id,
                    bot_token,
                    refresh_token,
                    expires_at_ms,
                    scopes,
                    ..
                },
            ) => {
                let cid = choose_oauth_conn_id(
                    &p.connection_id,
                    &connection_id,
                    "slack-oauth",
                    &format!("slack-{team_id}"),
                );
                let bundle = SlackOAuthTokenBundle {
                    connection_id: cid.clone(),
                    bot_token,
                    refresh_token,
                    expires_at_ms,
                    team_id: team_id.clone(),
                    team_name,
                    bot_user_id: bot_user_id.clone(),
                    scopes,
                };
                let tokens = self.slack_oauth.clone();
                let (slack, id, target) = (self.slack.clone(), cid.clone(), p.target_bot_id);
                tokio::task::spawn_blocking(move || {
                    let now = now_ms();
                    let cfg = slack.commit_oauth_connection(&bundle, Some(&tokens), target, now)?;
                    auto_link_slack_oauth_installer(
                        &slack,
                        &id,
                        &team_id,
                        cfg.bot_user_id.as_deref().or(bot_user_id.as_deref()),
                        authed_user_id.as_deref(),
                        now,
                    )?;
                    Ok::<_, SlackManagerError>(())
                })
                .await
                .map_err(|_| UnifiedChannelError::Internal("slack oauth task failed".into()))?
                .map_err(|e| map_slack_err(&self.slack, &cid, e))?;
                self.slack_connection_with_links(&cid)?
            }
            (
                ChannelPlatform::Discord,
                RedeemedOAuthGrant::Discord {
                    connection_id,
                    guild_id,
                    guild_name,
                    bot_handle,
                    bot_user_id,
                    authed_user_id,
                    authed_username,
                    ..
                },
            ) => {
                let cid = choose_oauth_conn_id(
                    &p.connection_id,
                    &connection_id,
                    "discord-oauth",
                    &format!("discord-{guild_id}"),
                );
                let linked_account = authed_user_id
                    .as_ref()
                    .map(|_| SLACK_OWNER_ACCOUNT_ID.to_owned());
                self.discord
                    .complete_oauth_managed(DiscordCompleteOAuthRequest {
                        connection_id: cid.clone(),
                        guild_id,
                        guild_name,
                        bot_user_id,
                        bot_handle,
                        target_bot_id: p.target_bot_id,
                        linked_external_user_id: authed_user_id,
                        linked_external_username: authed_username,
                        linked_goat_account_id: linked_account,
                        now_ms: now_ms(),
                    })
                    .map_err(map_discord_err)?;
                self.discord
                    .get_connection(&cid)
                    .map_err(map_discord_err)?
                    .ok_or(UnifiedChannelError::NotFound(cid))?
            }
            (
                ChannelPlatform::Telegram,
                RedeemedOAuthGrant::Telegram {
                    connection_id,
                    chat_id,
                    telegram_user_id,
                    chat_title,
                    bot_id,
                    bot_username,
                    ..
                },
            ) => {
                let cid = choose_oauth_conn_id(
                    &p.connection_id,
                    &connection_id,
                    "telegram-managed",
                    &format!("telegram-{chat_id}"),
                );
                let linked_account = telegram_user_id
                    .as_ref()
                    .map(|_| SLACK_OWNER_ACCOUNT_ID.to_owned());
                let cfg = self
                    .telegram
                    .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
                        connection_id: Some(cid),
                        chat_id,
                        chat_title,
                        bot_id,
                        bot_username,
                        target_bot_id: p.target_bot_id,
                        linked_external_user_id: telegram_user_id,
                        linked_goat_account_id: linked_account,
                        now_ms: now_ms(),
                    })
                    .map_err(map_telegram_err)?;
                self.telegram
                    .get_connection(&cfg.connection_id)
                    .map_err(map_telegram_err)?
                    .ok_or(UnifiedChannelError::NotFound(cfg.connection_id))?
            }
            _ => {
                return Err(UnifiedChannelError::Upstream(
                    "unexpected grant type".into(),
                ));
            }
        };
        // Persist credential-free ack-pending checkpoint BEFORE calling /ack so a failed/dropped /ack
        // or failed remove_by_state retries idempotently (both on caller retry and in background tick).
        self.pending_oauth
            .mark_committed_ack(
                &p.state,
                PendingOAuthAck {
                    connection_id: res.0.connection_id.clone(),
                    handoff_code: handoff.to_owned(),
                    ack_state: ack_state.clone(),
                },
            )
            .map_err(map_bridge_err)?;
        self.supervisor
            .sync_connection(p.platform, &res.0.connection_id);
        let acknowledged = self
            .bridge_http
            .ack_oauth(&jwt, &nid, p.platform, handoff, &ack_state)
            .await
            .and_then(|_| self.pending_oauth.remove_by_state(&p.state));
        // The managed worker takes the new connection's lease, or retries a failed acknowledgement.
        self.supervisor.notify_outbox();
        acknowledged.map_err(map_bridge_err)?;
        Ok(res)
    }
}

fn normalize_deep_link_callback(url: &url::Url) -> Option<String> {
    let scheme = url.scheme();
    if scheme != LEGACY_DEEP_LINK_CALLBACK_SCHEME
        && !goat2_contracts::is_valid_mobile_oauth_scheme(scheme)
    {
        return None;
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let valid_path = match url.host_str() {
        Some("oauth") => matches!(url.path(), "/callback" | "/callback/"),
        None => matches!(url.path(), "" | "/"),
        _ => false,
    };
    valid_path.then(|| format!("{scheme}://oauth/callback"))
}

fn normalize_loopback_callback(url: &url::Url, base: Option<&str>) -> Option<String> {
    if url.scheme() != "http"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let port = url.port().filter(|&p| p >= 1024)?;
    if !matches!(url.path(), "" | "/" | CHANNEL_OAUTH_CALLBACK_PATH) {
        return None;
    }
    let host = match url.host()? {
        url::Host::Ipv4(ip) if ip == std::net::Ipv4Addr::LOCALHOST => "127.0.0.1",
        url::Host::Ipv6(ip) if ip == std::net::Ipv6Addr::LOCALHOST => "[::1]",
        url::Host::Domain(d) if d.eq_ignore_ascii_case("localhost") => {
            let base_is_v6 = base
                .and_then(|b| url::Url::parse(b.trim()).ok())
                .is_some_and(|b| {
                    b.port() == Some(port)
                        && matches!(b.host(), Some(url::Host::Ipv6(ip)) if ip == std::net::Ipv6Addr::LOCALHOST)
                });
            if base_is_v6 { "[::1]" } else { "127.0.0.1" }
        }
        _ => return None,
    };
    Some(format!("http://{host}:{port}{CHANNEL_OAUTH_CALLBACK_PATH}"))
}

fn normalize_callback_candidate(raw: &str, base: Option<&str>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "manual" {
        return Some("manual".to_owned());
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    normalize_deep_link_callback(&parsed).or_else(|| normalize_loopback_callback(&parsed, base))
}

pub(super) fn resolve_callback_target(
    platform: ChannelPlatform,
    cb: Option<&str>,
    base: Option<&str>,
) -> String {
    if platform == ChannelPlatform::Telegram {
        return "manual".into();
    }
    if let Some(raw) = non_empty(cb) {
        if let Some(target) = normalize_callback_candidate(raw, base) {
            return target;
        }
        if is_remote_web_origin(raw) {
            return "manual".into();
        }
    }
    if let Some(target) = non_empty(base)
        .and_then(|raw| url::Url::parse(raw).ok())
        .and_then(|parsed| normalize_loopback_callback(&parsed, None))
    {
        return target;
    }
    "manual".into()
}

/// A page on a non-loopback http(s) origin (hosted web, a LAN or tailnet address) may run on another device,
/// where this host's loopback callback is unreachable (#5552): such a client gets the bridge's manual page.
fn is_remote_web_origin(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) => !ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            !(ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()))
        }
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            !(d == "localhost" || d.ends_with(".localhost"))
        }
        None => false,
    }
}

fn default_oauth_hint(p: ChannelPlatform) -> &'static str {
    match p {
        ChannelPlatform::Sidecar => "sidecar",
        ChannelPlatform::Slack => "slack-oauth",
        ChannelPlatform::Discord => "discord-oauth",
        ChannelPlatform::Telegram => "telegram-managed",
    }
}

fn format_callback_label(c: &ChannelConnectionConfig) -> String {
    let p = match c.platform {
        ChannelPlatform::Sidecar => "Sidecar",
        ChannelPlatform::Slack => "Slack",
        ChannelPlatform::Discord => "Discord",
        ChannelPlatform::Telegram => "Telegram",
    };
    let t = c
        .display_name
        .as_deref()
        .or(c.external_scope_id.as_deref())
        .unwrap_or(&c.connection_id);
    format!("{p} ({t})")
}

fn choose_oauth_conn_id(pending: &str, remote: &str, hint: &str, fallback: &str) -> String {
    if !pending.is_empty() {
        pending.to_owned()
    } else if !remote.is_empty() && remote != hint {
        remote.to_owned()
    } else {
        fallback.to_owned()
    }
}

fn auto_link_slack_oauth_installer(
    slack: &SlackChannelManager,
    connection_id: &str,
    team_id: &str,
    bot_user_id: Option<&str>,
    authed_user_id: Option<&str>,
    now_ms: u64,
) -> Result<(), SlackManagerError> {
    let Some(raw_uid) = authed_user_id else {
        return Ok(());
    };
    let uid = raw_uid.trim();
    let bot_match = bot_user_id.map(str::trim) == Some(uid);
    let valid_user = is_slack_id(uid) && uid.starts_with(['U', 'W']);
    if !valid_user || bot_match {
        tracing::warn!(
            connection_id = %connection_id,
            team_id = %team_id,
            valid_user,
            bot_match,
            "skipping Slack OAuth installer auto-link: invalid or bot user ID"
        );
        return Ok(());
    }
    if slack
        .auth()
        .lookup_linked_account(connection_id, team_id, uid)?
        .is_none()
    {
        if !slack.auth().link_user_with_ceiling(
            connection_id,
            team_id,
            uid,
            SLACK_OWNER_ACCOUNT_ID,
            RuntimeMode::FullAccess,
            now_ms,
        )? {
            return Ok(());
        }
        tracing::info!(
            connection_id = %connection_id,
            team_id = %team_id,
            slack_user_id = %uid,
            "auto-linked installing Slack user on OAuth completion"
        );
    }
    Ok(())
}
