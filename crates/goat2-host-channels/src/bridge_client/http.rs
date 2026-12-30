//! Channels bridge URL configuration and HTTPS REST client (OAuth init/redeem/ack, Telegram
//! deep-link start, scope unbind, managed tool calls, and managed outbound delivery).

use std::time::Duration;

use goat2_contracts::{ChannelOAuthStartResult, ChannelPlatform};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde_json::{Value, json};

use crate::util::{jstr, now_ms};

use super::oauth_store::BridgeOAuthInit;
use super::{
    BridgeError, CHANNELS_BRIDGE_URL_ENV, DEFAULT_CHANNELS_BRIDGE_URL, jexp_ms, jreq, plat_str,
    sanitize,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeClientConfig {
    pub http_base_url: String,
    pub ws_url: String,
}

impl BridgeClientConfig {
    pub fn from_env() -> Result<Self, BridgeError> {
        let raw = std::env::var(CHANNELS_BRIDGE_URL_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty());
        Self::from_base_url(raw.as_deref().unwrap_or(DEFAULT_CHANNELS_BRIDGE_URL))
    }

    pub fn from_base_url(raw: &str) -> Result<Self, BridgeError> {
        let p = url::Url::parse(raw.trim().trim_end_matches('/'))
            .map_err(|e| BridgeError::InvalidConfig(e.to_string()))?;
        let bad = !p.username().is_empty()
            || p.password().is_some()
            || p.query().is_some()
            || p.fragment().is_some();
        let ce = |m: &str| BridgeError::InvalidConfig(m.into());
        if bad {
            return Err(ce("URL cannot contain userinfo/query/fragment"));
        }
        let host = p.host_str().ok_or_else(|| ce("missing host"))?;
        let local = matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]");
        let ws = match (p.scheme(), local) {
            ("https", _) => "wss",
            ("http", true) => "ws",
            _ => return Err(ce("non-loopback URL must use https")),
        };
        let port = p.port().map(|n| format!(":{n}")).unwrap_or_default();
        let h = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.into()
        };
        let http_base_url = p.as_str().trim_end_matches('/').into();
        let ws_url = format!(
            "{ws}://{h}{port}{}/v1/host/connect",
            p.path().trim_end_matches('/')
        );
        Ok(Self {
            http_base_url,
            ws_url,
        })
    }
}

#[derive(Clone)]
pub enum RedeemedOAuthGrant {
    Slack {
        connection_id: String,
        team_id: String,
        team_name: Option<String>,
        bot_user_id: Option<String>,
        authed_user_id: Option<String>,
        bot_token: String,
        refresh_token: Option<String>,
        expires_at_ms: Option<u64>,
        scopes: Vec<String>,
        binding_version: Option<u64>,
    },
    Discord {
        connection_id: String,
        guild_id: String,
        guild_name: Option<String>,
        bot_handle: Option<String>,
        bot_user_id: Option<String>,
        authed_user_id: Option<String>,
        authed_username: Option<String>,
        binding_version: Option<u64>,
    },
    Telegram {
        connection_id: String,
        chat_id: String,
        telegram_user_id: Option<String>,
        chat_title: Option<String>,
        bot_id: Option<String>,
        bot_username: Option<String>,
        binding_version: Option<u64>,
    },
}

impl std::fmt::Debug for RedeemedOAuthGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Slack {
                connection_id,
                team_id,
                ..
            } => write!(f, "Slack({connection_id}, {team_id})"),
            Self::Discord {
                connection_id,
                guild_id,
                ..
            } => write!(f, "Discord({connection_id}, {guild_id})"),
            Self::Telegram {
                connection_id,
                chat_id,
                ..
            } => write!(f, "Telegram({connection_id}, {chat_id})"),
        }
    }
}

#[derive(Clone)]
pub struct BridgeHttpClient {
    config: BridgeClientConfig,
    http: reqwest::Client,
}

impl BridgeHttpClient {
    pub fn new(config: BridgeClientConfig) -> Result<Self, BridgeError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| BridgeError::Transport(e.to_string()))?;
        Ok(Self { config, http })
    }

    pub fn config(&self) -> &BridgeClientConfig {
        &self.config
    }

    async fn post(
        &self,
        path: &str,
        jwt: &str,
        node: &str,
        body: Value,
    ) -> Result<Value, BridgeError> {
        self.post_with_secrets(path, jwt, node, body, &[]).await
    }

    async fn post_with_secrets(
        &self,
        path: &str,
        jwt: &str,
        node: &str,
        body: Value,
        extra_secrets: &[&str],
    ) -> Result<Value, BridgeError> {
        if jwt.trim().is_empty() || node.trim().is_empty() {
            return Err(BridgeError::InvalidRequest(
                "jwt and node_id required".into(),
            ));
        }
        let mut secrets = Vec::with_capacity(extra_secrets.len() + 1);
        secrets.push(jwt);
        for s in extra_secrets {
            if !s.is_empty() {
                secrets.push(*s);
            }
        }
        let xerr = |e: reqwest::Error| {
            // reqwest names the cause only in its source, and [never_sent] reads the text.
            let kind = if e.is_connect() {
                "connect error: "
            } else {
                ""
            };
            BridgeError::Transport(sanitize(&format!("{kind}{e}"), &secrets))
        };
        let url = format!("{}{path}", self.config.http_base_url);
        let resp = self
            .http
            .post(url)
            .header(AUTHORIZATION, format!("Bearer {jwt}"))
            .header("x-goat-node-id", node)
            .header(CONTENT_TYPE, "application/json")
            .json(&body)
            .send()
            .await
            .map_err(xerr)?;
        let status = resp.status();
        let header_retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&s| s > 0);
        let text = resp.text().await.map_err(xerr)?;
        let p: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(p);
        }
        let mut code = jstr(&p, "error").unwrap_or_else(|| "bridge_http_error".into());
        if code == "discord_upstream_error"
            && let Some(uc) = p.get("upstreamCode").and_then(Value::as_u64)
        {
            code = format!("discord_upstream_{uc}");
        }
        let msg = jstr(&p, "message")
            .or_else(|| jstr(&p, "detail"))
            .unwrap_or(text);
        let retry_after_secs = p
            .get("retryAfterSecs")
            .and_then(Value::as_u64)
            .filter(|&s| s > 0)
            .or(header_retry_after);
        Err(BridgeError::HttpStatus {
            status: status.as_u16(),
            code: sanitize(&code, &secrets),
            message: sanitize(&msg, &secrets),
            retry_after_secs,
        })
    }

    #[allow(clippy::too_many_arguments)] // -- OAuth init requires explicit auth, node, platform, connection, state, callback and PKCE fields
    pub async fn init_oauth(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        conn: &str,
        state: &str,
        cb: &str,
        ch: Option<&str>,
    ) -> Result<BridgeOAuthInit, BridgeError> {
        let path = match plat {
            ChannelPlatform::Sidecar => {
                return Err(BridgeError::InvalidRequest(
                    "Sidecar slots never use the channels bridge".into(),
                ));
            }
            ChannelPlatform::Slack => "/v1/channels/slack/oauth/init",
            ChannelPlatform::Discord => "/v1/channels/discord/oauth/init",
            ChannelPlatform::Telegram => {
                return Err(BridgeError::InvalidRequest("Telegram uses deeplink".into()));
            }
        };
        let mut body = json!({ "connectionId": conn, "hostState": state, "callbackTarget": cb });
        if let Some(c) = ch {
            body["codeChallenge"] = json!(c);
            body["codeChallengeMethod"] = json!("S256");
        }
        let r = self.post(path, jwt, node, body).await?;
        let authorize_url = jreq(&r, "authorizeUrl")?;
        Ok(BridgeOAuthInit {
            start: ChannelOAuthStartResult {
                authorize_url,
                state: state.into(),
                expires_at_ms: jexp_ms(&r)?,
                deep_link_bot_handle: None,
                manual_handoff_supported: true,
            },
            state_ref: jstr(&r, "stateJti"),
        })
    }

    pub async fn redeem_oauth(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        code: &str,
        state: &str,
        verifier: Option<&str>,
    ) -> Result<RedeemedOAuthGrant, BridgeError> {
        let mut body =
            json!({ "platform": plat_str(plat), "handoffCode": code, "hostState": state });
        if let Some(v) = verifier {
            body["codeVerifier"] = json!(v);
        }
        let resp = self
            .post("/v1/channels/oauth/redeem", jwt, node, body)
            .await?;
        let h = resp.get("handoff").unwrap_or(&resp);
        if jstr(h, "platform").as_deref() != Some(plat_str(plat)) {
            return Err(BridgeError::InvalidResponse(
                "redeem platform mismatch".into(),
            ));
        }
        let (conn, bv) = (
            jstr(h, "connectionId").unwrap_or_default(),
            h.get("bindingVersion").and_then(Value::as_u64),
        );
        match plat {
            ChannelPlatform::Sidecar => Err(BridgeError::InvalidRequest(
                "Sidecar slots never use the channels bridge".into(),
            )),
            ChannelPlatform::Slack => {
                let exp_in = h
                    .get("expiresIn")
                    .and_then(Value::as_u64)
                    .map(|s| now_ms().saturating_add(s * 1000));
                let expires_at_ms = h.get("expiresAtMs").and_then(Value::as_u64).or(exp_in);
                let scopes = jstr(h, "scope")
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                let authed_user_id = jstr(h, "authedUserId")
                    .or_else(|| jstr(h, "authed_user_id"))
                    .or_else(|| jstr(h, "slackUserId"))
                    .or_else(|| jstr(h, "installerUserId"))
                    .or_else(|| jstr(h, "linkedExternalUserId"))
                    .or_else(|| jstr(h, "externalUserId"))
                    .or_else(|| h.get("authedUser").and_then(|u| jstr(u, "id")))
                    .or_else(|| h.get("authed_user").and_then(|u| jstr(u, "id")));
                Ok(RedeemedOAuthGrant::Slack {
                    connection_id: conn,
                    team_id: jreq(h, "teamId")?,
                    team_name: jstr(h, "teamName"),
                    bot_user_id: jstr(h, "botUserId").or_else(|| jstr(h, "bot_user_id")),
                    authed_user_id,
                    bot_token: jreq(h, "botToken")?,
                    refresh_token: jstr(h, "refreshToken"),
                    expires_at_ms,
                    scopes,
                    binding_version: bv,
                })
            }
            ChannelPlatform::Discord => Ok(RedeemedOAuthGrant::Discord {
                connection_id: conn,
                guild_id: jreq(h, "guildId")?,
                guild_name: jstr(h, "guildName"),
                bot_handle: jstr(h, "botHandle"),
                bot_user_id: jstr(h, "botUserId"),
                authed_user_id: jstr(h, "authedUserId"),
                authed_username: jstr(h, "authedUsername"),
                binding_version: bv,
            }),
            ChannelPlatform::Telegram => {
                let id_str = |k: &str| {
                    jstr(h, k).or_else(|| h.get(k).and_then(Value::as_i64).map(|n| n.to_string()))
                };
                let chat_id = id_str("chatId")
                    .or_else(|| id_str("externalScopeId"))
                    .ok_or_else(|| BridgeError::InvalidResponse("missing chatId".into()))?;
                let telegram_user_id = id_str("telegramUserId")
                    .or_else(|| id_str("externalUserId"))
                    .or_else(|| id_str("userId"));
                Ok(RedeemedOAuthGrant::Telegram {
                    connection_id: conn,
                    chat_id,
                    telegram_user_id,
                    chat_title: jstr(h, "chatTitle"),
                    bot_id: id_str("botId"),
                    bot_username: jstr(h, "botUsername"),
                    binding_version: bv,
                })
            }
        }
    }

    pub async fn ack_oauth(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        code: &str,
        state: &str,
    ) -> Result<(), BridgeError> {
        let body = json!({ "platform": plat_str(plat), "handoffCode": code, "hostState": state });
        self.post("/v1/channels/oauth/ack", jwt, node, body)
            .await
            .map(|_| ())
    }

    pub async fn start_telegram_deeplink(
        &self,
        jwt: &str,
        node: &str,
        conn: &str,
        bot: Option<&str>,
    ) -> Result<ChannelOAuthStartResult, BridgeError> {
        let mut body = json!({ "connectionId": conn });
        if let Some(b) = bot.map(str::trim).filter(|s| !s.is_empty()) {
            body["botId"] = json!(b);
        }
        let r = self
            .post("/v1/channels/telegram/deeplink/start", jwt, node, body)
            .await?;
        let url = jreq(&r, "deepLinkUrl")?;
        let handle = url::Url::parse(&url)
            .ok()
            .and_then(|u| u.path_segments()?.next().map(str::to_owned))
            .map(|s| s.trim().trim_start_matches('@').to_owned())
            .filter(|s| !s.is_empty())
            .map(|s| format!("@{s}"));
        Ok(ChannelOAuthStartResult {
            authorize_url: url,
            state: jreq(&r, "nonce")?,
            expires_at_ms: jexp_ms(&r)?,
            deep_link_bot_handle: handle,
            manual_handoff_supported: false,
        })
    }

    pub async fn unbind_scope(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        scope: &str,
    ) -> Result<(), BridgeError> {
        self.post(
            "/v1/channels/bindings/unbind",
            jwt,
            node,
            json!({ "platform": plat_str(plat), "externalScopeId": scope }),
        )
        .await
        .map(|_| ())
    }

    pub(crate) async fn managed_tool(
        &self,
        jwt: &str,
        node: &str,
        connection: &goat2_contracts::ChannelConnectionConfig,
        operation: &str,
        args: Value,
    ) -> Result<Value, BridgeError> {
        let path = match connection.platform {
            ChannelPlatform::Sidecar => {
                return Err(BridgeError::InvalidRequest(
                    "Sidecar slots never use the channels bridge".into(),
                ));
            }
            ChannelPlatform::Discord => "/v1/channels/discord/tools",
            ChannelPlatform::Telegram => "/v1/channels/telegram/tools",
            ChannelPlatform::Slack => {
                return Err(BridgeError::InvalidRequest("Wrong platform".into()));
            }
        };
        let scope = connection
            .external_scope_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BridgeError::InvalidRequest("Missing managed scope".into()))?;
        if !connection.enabled
            || connection.mode != goat2_contracts::ChannelConnectionMode::OAuthManaged
        {
            return Err(BridgeError::InvalidRequest(
                "Inactive managed connection".into(),
            ));
        }
        let body = json!({"connectionId":connection.connection_id,"externalScopeId":scope,"operation":operation,"args":args});
        let mut response = self.post(path, jwt, node, body).await?;
        let result = response
            .get_mut("result")
            .map(Value::take)
            .unwrap_or(Value::Null);
        if result.is_null() || (operation == "verify" && result != true) {
            return Err(BridgeError::InvalidResponse(
                "Missing channel tool result".into(),
            ));
        }
        Ok(result)
    }

    pub async fn send_managed_outbound(
        &self,
        jwt: &str,
        node: &str,
        plat: ChannelPlatform,
        payload: Value,
    ) -> Result<Value, BridgeError> {
        let path = match plat {
            ChannelPlatform::Sidecar => {
                return Err(BridgeError::InvalidRequest(
                    "Sidecar slots never use the channels bridge".into(),
                ));
            }
            ChannelPlatform::Discord => "/v1/channels/discord/send",
            ChannelPlatform::Telegram => "/v1/channels/telegram/send",
            ChannelPlatform::Slack => {
                return Err(BridgeError::InvalidRequest("Slack posts directly".into()));
            }
        };
        let inter_tok = jstr(&payload, "interactionToken");
        let extra: Vec<&str> = inter_tok.as_deref().into_iter().collect();
        self.post_with_secrets(path, jwt, node, payload, &extra)
            .await
    }
}

/// Whether a transport error says that no connection was made, so nothing reached the bridge.
pub(crate) fn never_sent(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        return false;
    }
    lower.contains("connect error")
        || lower.contains("error trying to connect")
        || lower.contains("client error (connect)")
        || lower.contains("connection refused")
        || lower.contains("dns error")
        || lower.contains("failed to lookup address")
}
